//! Knowing where the user is: which app each agent runs in, which app is in
//! front, whether anyone is at the keyboard, and when the first two change.
//! A finished session's checkmark stays in the notch until its app is in
//! front with the user there to see it.
//!
//! Nothing here polls. The system says when the front app changes.

use crate::ffi::*;
use notch_island::process::Process;
use notch_island::store::Front;
use std::ffi::{c_char, CStr};
use std::sync::OnceLock;

/// Apps an agent is likely to be running in. Only consulted for a session
/// whose own app couldn't be found (one started by a background service, or
/// inside tmux): its checkmark clears when any of these comes to the front.
const TERMINALS: [&str; 19] = [
    "com.apple.Terminal",
    "com.mitchellh.ghostty",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
    "org.tabby",
    "com.raphaelamorim.rio",
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.todesktop.230313mzl4w4u92", // Cursor
    "com.exafunction.windsurf",
    "dev.zed.Zed",
    "com.apple.dt.Xcode",
    CLAUDE_APP,
    "com.openai.codex",
    "com.t3tools.t3code",
];
/// The Claude app.
const CLAUDE_APP: &str = "com.anthropic.claudefordesktop";
const TERMINAL_FAMILIES: [&str; 1] = ["com.jetbrains."];

/// In front while the screen is locked or showing the screen saver.
const LOCK_SCREENS: [&str; 2] = ["com.apple.loginwindow", "com.apple.ScreenSaver.Engine"];

/// How many ancestors to look through for an agent's app. A terminal is
/// usually three or four up: agent, shell, login, terminal.
const MAX_ANCESTORS: usize = 16;

/// The user counts as at the computer if they touched it this recently.
/// Short, so that a checkmark is never spent on an empty chair; someone
/// watching hands-off just keeps the checkmark until they next move.
const PRESENT_WITHIN: f64 = 15.0;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(source: i32, event: u32) -> f64;
}

/// Seconds since the keyboard, mouse or trackpad was last touched.
fn idle_seconds() -> f64 {
    const HARDWARE: i32 = 1; // real input only, not events other apps post
    const ANY_INPUT: u32 = !0;
    unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, ANY_INPUT) }
}

/// The app in front of everything else.
pub unsafe fn frontmost() -> Front {
    if let Some(front) = pretend_front() {
        return front;
    }
    let workspace = msg!(class!("NSWorkspace"), "sharedWorkspace" => Id);
    front(msg!(workspace, "frontmostApplication" => Id))
}

/// The end-to-end test can't move the user's focus or sit them at the
/// keyboard, so it names a file for the app to read the answer from instead:
/// `<pid> <terminal|other> <present|away>`.
fn pretend_front() -> Option<Front> {
    static FILE: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
    let file = FILE.get_or_init(|| std::env::var_os("NOTCH_ISLAND_PRETEND_FRONT")).as_ref()?;
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut fields = text.split_whitespace();
    let pid = fields.next().and_then(|pid| pid.parse().ok()).unwrap_or(0);
    Some(Front { pid, terminal: fields.next() == Some("terminal"), present: fields.next() == Some("present") })
}

/// Describes `application`, an `NSRunningApplication` (or nil).
unsafe fn front(application: Id) -> Front {
    if application.is_null() {
        return Front::default();
    }
    let identifier = msg!(application, "bundleIdentifier" => Id);
    let identifier = if identifier.is_null() {
        ""
    } else {
        CStr::from_ptr(msg!(identifier, "UTF8String" => *const c_char)).to_str().unwrap_or("")
    };
    Front {
        pid: msg!(application, "processIdentifier" => i32),
        terminal: TERMINALS.contains(&identifier) || TERMINAL_FAMILIES.iter().any(|family| identifier.starts_with(family)),
        present: !LOCK_SCREENS.contains(&identifier) && idle_seconds() < PRESENT_WITHIN,
    }
}

/// The app the process `pid` is running in: its nearest ancestor that is an
/// ordinary app, with windows and a Dock icon. 0 if there isn't one.
pub unsafe fn host_app(pid: i32) -> i32 {
    let mut pid = pid;
    for _ in 0..MAX_ANCESTORS {
        if pid <= 1 {
            break;
        }
        let application = msg!(class!("NSRunningApplication"), "runningApplicationWithProcessIdentifier:", i32 = pid => Id);
        let regular: isize = 0; // as opposed to a helper or a background agent
        if !application.is_null() && msg!(application, "activationPolicy" => isize) == regular {
            return pid;
        }
        let Some(process) = Process::lookup(pid) else { break };
        pid = process.parent;
    }
    0
}

/// The Claude app's process, or 0 if it isn't running.
pub unsafe fn claude_app() -> i32 {
    let identifier = nsstring(CLAUDE_APP);
    let running = msg!(class!("NSRunningApplication"), "runningApplicationsWithBundleIdentifier:", Id = identifier => Id);
    let first = msg!(running, "firstObject" => Id);
    if first.is_null() { 0 } else { msg!(first, "processIdentifier" => i32) }
}

pub struct Handlers {
    /// A different app came to the front.
    pub front_changed: fn(Front),
    /// An app was opened.
    pub app_opened: fn(),
    /// The app with this pid quit.
    pub app_quit: fn(i32),
    /// A display was added, removed or rearranged.
    pub screens_changed: fn(),
}

static HANDLERS: OnceLock<Handlers> = OnceLock::new();

/// Starts calling `handlers`, on the main thread, as things change.
pub unsafe fn observe(handlers: Handlers) {
    if HANDLERS.set(handlers).is_err() {
        return;
    }

    // Notifications go to an object's methods, so make a class to hold them.
    let class = objc_allocateClassPair(class!("NSObject"), c"NotchIslandObserver".as_ptr(), 0);
    type Method = unsafe extern "C" fn(Id, Selector, Id);
    let methods: [(&CStr, Method); 4] = [
        (c"frontChanged:", front_changed),
        (c"appOpened:", app_opened),
        (c"appQuit:", app_quit),
        (c"screensChanged:", screens_changed),
    ];
    for (name, method) in methods {
        let method = std::mem::transmute::<Method, unsafe extern "C" fn()>(method);
        // "v@:@": returns nothing; takes self, the selector and the notification.
        class_addMethod(class, sel_registerName(name.as_ptr()), method, c"v@:@".as_ptr());
    }
    objc_registerClassPair(class);
    let observer = new(class);

    let workspace = msg!(class!("NSWorkspace"), "sharedWorkspace" => Id);
    let centre = msg!(workspace, "notificationCenter" => Id);
    let add = |centre: Id, selector: &CStr, name: Id| {
        msg!(centre, "addObserver:selector:name:object:",
            Id = observer, Selector = sel_registerName(selector.as_ptr()), Id = name, Id = std::ptr::null_mut());
    };
    add(centre, c"frontChanged:", NSWorkspaceDidActivateApplicationNotification);
    add(centre, c"appOpened:", NSWorkspaceDidLaunchApplicationNotification);
    add(centre, c"appQuit:", NSWorkspaceDidTerminateApplicationNotification);
    let centre = msg!(class!("NSNotificationCenter"), "defaultCenter" => Id);
    add(centre, c"screensChanged:", NSApplicationDidChangeScreenParametersNotification);
}

/// The app a workspace notification is about.
unsafe fn subject(notification: Id) -> Id {
    let details = msg!(notification, "userInfo" => Id);
    if details.is_null() {
        return std::ptr::null_mut();
    }
    msg!(details, "objectForKey:", Id = NSWorkspaceApplicationKey => Id)
}

unsafe extern "C" fn front_changed(_: Id, _: Selector, notification: Id) {
    if let Some(handlers) = HANDLERS.get() {
        let application = subject(notification);
        let pretend = pretend_front();
        (handlers.front_changed)(if application.is_null() || pretend.is_some() { frontmost() } else { front(application) });
    }
}

unsafe extern "C" fn app_opened(_: Id, _: Selector, _: Id) {
    if let Some(handlers) = HANDLERS.get() {
        (handlers.app_opened)();
    }
}

unsafe extern "C" fn app_quit(_: Id, _: Selector, notification: Id) {
    let application = subject(notification);
    if let (Some(handlers), false) = (HANDLERS.get(), application.is_null()) {
        (handlers.app_quit)(msg!(application, "processIdentifier" => i32));
    }
}

unsafe extern "C" fn screens_changed(_: Id, _: Selector, _: Id) {
    if let Some(handlers) = HANDLERS.get() {
        (handlers.screens_changed)();
    }
}
