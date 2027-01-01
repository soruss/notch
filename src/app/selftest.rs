//! `NotchIsland --selftest <dir>` opens the real window over the notch, walks
//! it through every state and saves what it actually drew at each step, on a
//! stand-in menu bar with the hardware notch drawn in grey. It also samples
//! the animations as they run, since a still can't show movement, and checks
//! that it can tell which app is in front.

use crate::ffi::*;
use crate::geometry::PRETEND_NO_NOTCH;
use crate::island::{Island, Probe};
use crate::watch;
use notch_island::store::{IslandState, Status, MAX_NUMBERS};
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// A measurement to sample while a step animates.
type Trace = (&'static str, fn(&Probe) -> f64);

struct Step {
    name: &'static str,
    state: IslandState,
    traces: &'static [Trace],
    /// Also capture this many seconds in, to catch the step mid-change.
    early: Option<f64>,
    /// Show it as on a display with no notch.
    tab: bool,
}

type Numbers = [Option<Status>; MAX_NUMBERS];
const NO_NUMBERS: Numbers = [None; MAX_NUMBERS];

const fn numbers<const N: usize>(given: [Option<Status>; N]) -> Numbers {
    let mut numbers = NO_NUMBERS;
    let mut index = 0;
    while index < N {
        numbers[index] = given[index];
        index += 1;
    }
    numbers
}

const fn step(name: &'static str, agents: [Option<Status>; 2], numbers: Numbers, traces: &'static [Trace]) -> Step {
    Step { name, state: IslandState { agents, numbers }, traces, early: None, tab: false }
}

impl Step {
    const fn early(mut self, seconds: f64) -> Step {
        self.early = Some(seconds);
        self
    }

    const fn tab(mut self) -> Step {
        self.tab = true;
        self
    }
}

const LEFT: Trace = ("how far the island reaches left of the notch, in points", |probe| probe.left_reach);
const RIGHT: Trace = ("how far it reaches right of the notch", |probe| probe.right_reach);
const BADGE_SCALE: Trace = ("badge scale", |probe| probe.badge_scale);
const BADGE_OPACITY: Trace = ("badge opacity", |probe| probe.badge_opacity);

const WORKING: Option<Status> = Some(Status::Working);
const WAITING: Option<Status> = Some(Status::Waiting);
const DONE: Option<Status> = Some(Status::Done);
const FAILED: Option<Status> = Some(Status::Failed);

const STEPS: [Step; 21] = [
    // One session: the logo carries the status.
    step("01-claude-working", [WORKING, None], NO_NUMBERS, &[LEFT]),
    step("02-claude-done", [DONE, None], NO_NUMBERS, &[BADGE_SCALE, BADGE_OPACITY]),
    step("03-claude-waiting", [WAITING, None], NO_NUMBERS, &[]),
    step("04-claude-failed", [FAILED, None], NO_NUMBERS, &[]),
    // Several: numbers beside the notch.
    step("05-two-sessions", [WORKING, None], numbers([WORKING, WORKING]), &[RIGHT]),
    step("06-a-third-joins-as-the-second-finishes", [WORKING, None], numbers([WORKING, DONE, WORKING]), &[RIGHT]).early(0.25),
    step("07-five-mixed", [WORKING, None], numbers([WORKING, DONE, WAITING, FAILED, WORKING]), &[]),
    step("08-nine-with-codex", [WORKING, WORKING], numbers([WORKING, DONE, WORKING, WORKING, DONE, WORKING, WAITING, WORKING, WORKING]), &[LEFT, RIGHT]),
    step("09-some-leave", [WORKING, None], numbers([WORKING, None, DONE, None, WORKING]), &[RIGHT]),
    step("10-one-resumes", [WORKING, None], numbers([DONE, None, WORKING, None, DONE]), &[]),
    step("11-all-done", [DONE, None], NO_NUMBERS, &[RIGHT, BADGE_SCALE]).early(0.4),
    step("12-hidden", [None, None], NO_NUMBERS, &[LEFT]),
    step("13-straight-to-done", [DONE, None], NO_NUMBERS, &[]),
    step("14-hidden", [None, None], NO_NUMBERS, &[]),
    step("15-straight-to-numbers", [WORKING, WORKING], numbers([WORKING, DONE, FAILED]), &[LEFT, RIGHT]).early(0.12),
    step("16-hidden", [None, None], NO_NUMBERS, &[LEFT, RIGHT]).early(0.1),
    // No notch (the lid is closed): one tab at the top of the screen.
    step("17-tab-working", [WORKING, None], NO_NUMBERS, &[]).tab(),
    step("18-tab-numbers", [WORKING, WORKING], numbers([WORKING, DONE, WAITING]), &[]).tab(),
    step("19-tab-all-done", [DONE, FAILED], NO_NUMBERS, &[]).tab().early(0.4),
    step("20-tab-hidden", [None, None], NO_NUMBERS, &[]).tab().early(0.15),
    step("21-tab-straight-to-done", [DONE, None], NO_NUMBERS, &[]).tab(),
];

/// Seconds a step is left to settle before it is captured: long enough for
/// the animations to finish and for a hidden window to leave the screen.
const SETTLE: f64 = 1.6;

pub fn run(directory: String) -> ! {
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let application = msg!(class!("NSApplication"), "sharedApplication" => Id);
        msg!(application, "setActivationPolicy:", isize = 1 => bool);
        let _ = std::fs::create_dir_all(&directory);
        check_watching();

        let island: *mut Island = Box::leak(Island::new(true));
        let directory: Rc<str> = directory.into();
        after(0.3, move || play(island, directory, 0));

        objc_autoreleasePoolPop(pool);
        msg!(application, "run");
    }
    std::process::exit(0)
}

/// Reports what the app can see of the apps around it, and checks that the
/// notifications it relies on reach it, by posting stand-ins for them.
unsafe fn check_watching() {
    let front = watch::frontmost();
    let host = watch::host_app(std::process::id() as i32);
    println!("app in front: pid {}, a terminal or editor: {}, user present: {}", front.pid, front.terminal, front.present);
    println!("this process is running in the app with pid {host}");

    watch::observe(watch::Handlers {
        app_opened: || {},
        front_changed: |front| {
            println!("  heard: pid {} came to the front (terminal or editor: {}, user present: {})", front.pid, front.terminal, front.present)
        },
        app_quit: |pid| println!("  heard: pid {pid} quit"),
        screens_changed: || println!("  heard: the displays changed"),
    });
    let workspace = msg!(class!("NSWorkspace"), "sharedWorkspace" => Id);
    let centre = msg!(workspace, "notificationCenter" => Id);
    let application = msg!(class!("NSRunningApplication"), "runningApplicationWithProcessIdentifier:", i32 = host => Id);
    if !application.is_null() {
        let about = msg!(class!("NSDictionary"), "dictionaryWithObject:forKey:", Id = application, Id = NSWorkspaceApplicationKey => Id);
        for name in [NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidTerminateApplicationNotification] {
            msg!(centre, "postNotificationName:object:userInfo:", Id = name, Id = workspace, Id = about);
        }
    }
    let centre = msg!(class!("NSNotificationCenter"), "defaultCenter" => Id);
    msg!(centre, "postNotificationName:object:", Id = NSApplicationDidChangeScreenParametersNotification, Id = std::ptr::null_mut());
}

/// Shows step `index`, captures it once it has settled, and moves on.
fn play(island: *mut Island, directory: Rc<str>, index: usize) {
    let Some(step) = STEPS.get(index) else { std::process::exit(0) };
    unsafe {
        if step.tab != PRETEND_NO_NOTCH.swap(step.tab, Ordering::Relaxed) {
            (*island).follow_notch();
        }
        (*island).apply(step.state);
    }
    for &(label, read) in step.traces {
        sample(step.name, label, island, read, Vec::new());
    }
    if let Some(seconds) = step.early {
        let directory = directory.clone();
        after(seconds, move || capture(island, &format!("{directory}/{}-after-{seconds}s.png", step.name)));
    }

    after(SETTLE, move || {
        capture(island, &format!("{directory}/{}.png", step.name));
        after(0.2, move || play(island, directory, index + 1));
    });
}

fn capture(island: *mut Island, path: &str) {
    let (saved, (frame, on_screen)) = unsafe { ((*island).capture(path), (*island).window()) };
    println!(
        "{path}{}  window x={} y={} {}x{} on screen: {on_screen}",
        if saved { "" } else { "  NOT SAVED" },
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    );
}

/// Prints `read` sampled every 50 ms for 0.9 s.
fn sample(step: &'static str, label: &'static str, island: *mut Island, read: fn(&Probe) -> f64, mut samples: Vec<String>) {
    samples.push(format!("{:.2}", read(&unsafe { (*island).probe() })));
    if samples.len() == 19 {
        println!("  {step}, {label}: {}", samples.join(" "));
    } else {
        after(0.05, move || sample(step, label, island, read, samples));
    }
}
