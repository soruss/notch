//! Notch Island — a Dynamic Island for the MacBook Pro notch that shows when a
//! Claude Code or Codex agent is working.
//!
//! The agents' hooks run `notch-hook`, which sends each event to this app over
//! a Unix socket. `Store` (shared with the tests, in `src/store.rs`) turns the
//! events into a state; `Island` draws it.
//!
//! Project chats in the Claude app run in the cloud and have no hooks. For
//! those, `ClaudeApp` follows what the Claude app saves about them.
//!
//! The app only runs while there is something to show or the Claude app is
//! open. launchd holds the socket and starts the app when the first event
//! arrives, or when the Claude app opens its database; once every agent has
//! finished, its checkmark has been seen and the island has been hidden for a
//! while, the app quits.

#[macro_use]
mod ffi;
mod claude_app;
mod geometry;
mod island;
mod log;
mod logos;
mod selftest;
mod server;
mod watch;

use claude_app::ClaudeApp;
use ffi::*;
use island::Island;
use notch_island::store::{Event, Front, IslandState, Store};
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long the app stays around with nothing to show before it quits. Long
/// enough that back-and-forth with an agent doesn't restart it every turn.
const IDLE_EXIT: f64 = 30.0;
/// How often to look for the user coming back to a checkmark they missed.
const RETURN_CHECK: f64 = 2.0;

struct App {
    store: Store,
    island: Box<Island>,
    shown: IslandState,
    /// Whether the once-a-second session check is running.
    monitoring: bool,
    /// Whether launchd will start the app again when it's next needed.
    on_demand: bool,
    /// Counts events, so the idle countdown can tell if anything happened
    /// since it started.
    activity: u64,
    /// When the pending wake-up to clear a seen checkmark is due.
    clearing_at: Option<f64>,
    /// Whether the app is looking out for the user coming back.
    awaiting_return: bool,
    /// The app each agent process runs in, so it is only worked out once.
    hosts: HashMap<i32, i32>,
    /// The Claude app, while it is open and its project chats can be followed.
    claude: Option<ClaudeApp>,
    /// The Claude app's process, if what it saves turned out not to be
    /// readable. It is given another chance once it has been reopened.
    unreadable: i32,
}

/// The app's state. Set once at launch and only ever touched on the main thread.
static APP: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());

fn app() -> &'static mut App {
    unsafe { &mut *APP.load(Ordering::Relaxed) }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64())
}

fn process_alive(pid: i32) -> bool {
    extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    const EPERM: i32 = 1; // it exists, it just isn't ours to signal
    unsafe { kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(EPERM) }
}

impl App {
    fn handle(&mut self, message: &[u8]) {
        self.activity += 1;
        if let Some(mut event) = Event::parse(message) {
            if event.pid > 1 {
                event.host = *self.hosts.entry(event.pid).or_insert_with(|| unsafe { watch::host_app(event.pid) });
            }
            self.store.handle(&event, now());
            // If the user is looking at the session's app as it finishes,
            // its checkmark needn't wait for them.
            self.look(unsafe { watch::frontmost() });
        }
        self.refresh();
    }

    /// Starts following the Claude app's project chats, if it is open.
    fn find_claude_app(&mut self) {
        if self.claude.is_some() {
            return;
        }
        let pid = unsafe { watch::claude_app() };
        if pid > 0 && pid != self.unreadable {
            self.claude = ClaudeApp::follow(pid, now(), || app().projects_changed());
            if self.claude.is_some() {
                log::write("following the Claude app's project chats");
                self.projects_changed();
            }
        }
    }

    /// The Claude app saved something.
    fn projects_changed(&mut self) {
        let Some(claude) = &mut self.claude else { return };
        let (host, projects) = (claude.pid, claude.read());
        let Ok(projects) = projects else {
            log::write("can't read the Claude app's data, so its project chats won't show");
            self.unreadable = host;
            // What is showing stays until it is seen or has gone stale.
            self.claude = None;
            return self.refresh();
        };
        let mut changed = false;
        for (project, changes) in &projects {
            changed |= self.store.link(&project.id, &project.on_computers, host, now());
            for change in changes {
                self.store.handle_project(change, host, now());
            }
            changed |= !changes.is_empty();
        }
        if changed {
            self.activity += 1;
            self.look(unsafe { watch::frontmost() });
            self.refresh();
        }
    }

    /// The user switched to another app. Checkmarks for sessions in it have
    /// now been seen.
    fn front_changed(&mut self, front: Front) {
        if !self.store.is_empty() {
            self.look(front);
            self.refresh();
        }
    }

    fn look(&mut self, front: Front) {
        self.store.look(front, now());
        // A session finished with its app in front and nobody at the
        // keyboard. Nothing announces their return, so look again shortly.
        // This is the one time the app polls while a checkmark waits.
        if self.store.awaits_return(front) && !self.awaiting_return {
            self.awaiting_return = true;
            after(RETURN_CHECK, || {
                let app = app();
                app.awaiting_return = false;
                app.look(unsafe { watch::frontmost() });
                app.refresh();
            });
        }
    }

    fn app_quit(&mut self, pid: i32) {
        if self.claude.as_ref().is_some_and(|claude| claude.pid == pid) {
            log::write("the Claude app quit");
            self.claude = None;
            self.store.forget_projects(now());
            self.refresh();
        }
        if !self.store.is_empty() {
            self.store.host_quit(pid, now());
            self.refresh();
        }
    }

    /// Brings the island in line with the store.
    fn refresh(&mut self) {
        let state = self.store.state();
        if state != self.shown {
            self.shown = state;
            log::write(&self.store.describe());
            unsafe { self.island.apply(state) };
        }
        if self.store.has_running() && !self.monitoring {
            self.monitoring = true;
            after(1.0, || app().check());
        }
        self.clear_when_due();
        if self.store.is_empty() {
            self.hosts.clear();
        }
        self.quit_if_left_idle();
    }

    /// Runs once a second, and only while an agent is working: notices
    /// sessions that ended without a hook.
    fn check(&mut self) {
        self.store.check_sessions(now(), process_alive);
        self.refresh();
        if self.store.has_running() {
            after(1.0, || app().check());
        } else {
            self.monitoring = false;
        }
    }

    /// A checkmark the user has seen comes off after a moment. Ones they
    /// haven't seen need no timer: they wait for the front app to change.
    fn clear_when_due(&mut self) {
        let Some(due) = self.store.deadline() else { return };
        if self.clearing_at == Some(due) {
            return;
        }
        self.clearing_at = Some(due);
        after((due - now()).max(0.0), move || {
            let app = app();
            if app.clearing_at == Some(due) {
                app.clearing_at = None;
                app.store.tick(now());
                // A project that has just been found finished may be in front.
                app.look(unsafe { watch::frontmost() });
                app.refresh();
            }
        });
    }

    fn idle(&self) -> bool {
        !self.shown.visible() && self.store.is_empty() && self.claude.is_none()
    }

    /// Starts the countdown to quitting, if there is nothing to show.
    fn quit_if_left_idle(&mut self) {
        if !self.on_demand || !self.idle() {
            return;
        }
        let activity = self.activity;
        after(IDLE_EXIT, move || {
            if app().idle() && app().activity == activity {
                log::write("idle, quitting until the next agent starts");
                std::process::exit(0);
            }
        });
    }
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("--selftest") {
        if let Some(directory) = arguments.next() {
            selftest::run(directory);
        }
    }

    log::rotate_if_needed();
    let listener = match server::listen() {
        Ok(listener) => listener,
        // Another copy already owns the notch.
        Err(server::ListenError::AlreadyRunning) => return,
        Err(server::ListenError::Failed(error)) => {
            log::write(&format!("could not start: {error}"));
            std::process::exit(1);
        }
    };

    unsafe {
        let pool = objc_autoreleasePoolPush();
        let application = msg!(class!("NSApplication"), "sharedApplication" => Id);
        // An accessory app: no Dock icon, no menu bar of its own.
        msg!(application, "setActivationPolicy:", isize = 1 => bool);

        let state = App {
            store: Store::new(log::write),
            island: Island::new(false),
            shown: IslandState::default(),
            monitoring: false,
            on_demand: listener.on_demand,
            activity: 0,
            clearing_at: None,
            awaiting_return: false,
            hosts: HashMap::new(),
            claude: None,
            unreadable: 0,
        };
        APP.store(Box::into_raw(Box::new(state)), Ordering::Relaxed);
        log::write(if listener.on_demand { "launched on demand" } else { "launched" });

        watch::observe(watch::Handlers {
            front_changed: |front| app().front_changed(front),
            app_opened: || app().find_claude_app(),
            app_quit: |pid| app().app_quit(pid),
            screens_changed: || app().island.follow_notch(),
        });
        let socket = listener.socket;
        when_readable(socket.as_raw_fd(), move || server::receive(&socket, |message| app().handle(&message)));
        app().find_claude_app();
        app().quit_if_left_idle();

        objc_autoreleasePoolPop(pool);
        msg!(application, "run");
    }
}
