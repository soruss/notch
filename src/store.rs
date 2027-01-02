//! Turns the stream of hook events into what the island should show.
//!
//! A session is listed from its first prompt or tool event. When its turn
//! ends it stays listed, as finished, until the user has seen it: that is,
//! until the app it runs in comes to the front. With one session the logo
//! carries the status; with several, each gets a number beside the notch that
//! turns into a checkmark as it finishes.
//!
//! A project in the Claude app counts as one session, however many threads it
//! has going: see `Store::entries`.
//!
//! Only turns somebody asked for are shown. One that Claude Code begins by
//! itself on a timer (a scheduled job, a check-in on background work) never
//! reaches the island.

use crate::json::Json;
use crate::projects::{bare, Change, Phase};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
}

impl Kind {
    /// In the order the logos are laid out, left to right.
    pub const ALL: [Kind; 2] = [Kind::Claude, Kind::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
        }
    }

    fn named(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The agent is busy.
    Working,
    /// The agent is blocked on the user (a permission prompt, a question).
    Waiting,
    /// The turn finished.
    Done,
    /// The turn ended on an error.
    Failed,
}

impl Status {
    pub fn finished(self) -> bool {
        matches!(self, Status::Done | Status::Failed)
    }

    fn name(self) -> &'static str {
        match self {
            Status::Working => "working",
            Status::Waiting => "waiting",
            Status::Done => "done",
            Status::Failed => "failed",
        }
    }

    /// One status for several sessions sharing a logo: the most pressing wins.
    fn urgency(self) -> u8 {
        match self {
            Status::Waiting => 3,
            Status::Working => 2,
            Status::Failed => 1,
            Status::Done => 0,
        }
    }
}

/// The most sessions that get a number of their own beside the notch.
pub const MAX_NUMBERS: usize = 9;

/// Everything the island draws. It is hidden when there are no logos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IslandState {
    /// One entry per agent, `None` where that agent's logo is absent. The
    /// status is drawn as a mark on the logo's corner.
    pub agents: [Option<Status>; 2],
    /// While several sessions are going, the status of each numbered one
    /// (session 1 first). The logos then carry no marks of their own.
    pub numbers: [Option<Status>; MAX_NUMBERS],
}

impl IslandState {
    pub fn of(self, kind: Kind) -> Option<Status> {
        self.agents[kind as usize]
    }

    pub fn logo_count(self) -> usize {
        self.agents.iter().flatten().count()
    }

    pub fn number_count(self) -> usize {
        self.numbers.iter().flatten().count()
    }

    pub fn visible(self) -> bool {
        self.logo_count() > 0
    }
}

/// The app that is in front of everything else on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Front {
    pub pid: i32,
    /// Whether it is a terminal or editor: somewhere an agent could be running.
    pub terminal: bool,
    /// Whether the user is there to see it: the screen isn't locked and they
    /// have touched the keyboard or mouse in the last few seconds.
    pub present: bool,
}

/// One message from the hook helper.
#[derive(Clone, Debug, Default)]
pub struct Event {
    pub kind: Option<Kind>,
    pub name: String,
    pub session: String,
    /// When the hook fired, if it said.
    pub timestamp: Option<f64>,
    /// The agent's process, or 0 if unknown.
    pub pid: i32,
    /// The app the agent is running in (a terminal, say), or 0 if unknown.
    /// Filled in by the app, not sent by the hook.
    pub host: i32,
    pub transcript_path: Option<String>,
    pub tool_name: Option<String>,
    pub notification_type: Option<String>,
    pub from_subagent: bool,
    /// Claude Code's id for the prompt that began the turn. Every event of
    /// the turn carries the same one.
    pub prompt_id: Option<String>,
    /// How long the transcript was when the hook for a prompt ran.
    pub transcript_size: Option<u64>,
    /// Whether agents it started were still at work when the turn ended. A
    /// server or a monitor left running doesn't count.
    pub background: bool,
}

impl Event {
    pub fn parse(message: &[u8]) -> Option<Event> {
        let mut event = Event { session: "default".into(), ..Event::default() };
        for (key, value) in Json::new(message).members() {
            match key.as_str() {
                "source" => event.kind = value.as_string().as_deref().and_then(Kind::named),
                "event" => event.name = value.as_string()?,
                "session_id" => event.session = value.as_string()?,
                "ts" => event.timestamp = value.as_f64(),
                "pid" => event.pid = value.as_f64().map_or(0, |pid| pid as i32),
                "transcript_path" => event.transcript_path = value.as_string(),
                "tool_name" => event.tool_name = value.as_string(),
                "notification_type" => event.notification_type = value.as_string(),
                "agent_id" => event.from_subagent = true,
                "prompt_id" => event.prompt_id = value.as_string(),
                "transcript_size" => event.transcript_size = value.as_f64().map(|size| size as u64),
                "background" => event.background = value.as_bool() == Some(true),
                _ => {}
            }
        }
        (event.kind.is_some() && !event.name.is_empty()).then_some(event)
    }

    /// The prompt that began this event's turn and the transcript that says
    /// who sent it, for a Claude event whose turn can be looked up at all.
    fn turn(&self) -> Option<(&str, &str)> {
        fn known(text: &Option<String>) -> Option<&str> {
            text.as_deref().filter(|text| !text.is_empty())
        }
        // Subagents can outlast the turn that began them, and the rest
        // neither begin a turn nor end one.
        let counts = !self.from_subagent && !matches!(self.name.as_str(), "Notification" | "SessionEnd" | "Interrupt");
        if self.kind != Some(Kind::Claude) || !counts {
            return None;
        }
        Some((known(&self.prompt_id)?, known(&self.transcript_path)?))
    }

    /// Whether the agent has stopped to ask the user something.
    fn needs_user(&self) -> bool {
        match self.name.as_str() {
            "PermissionRequest" => true,
            "PreToolUse" => self.tool_name.as_deref().is_some_and(|tool| BLOCKING_TOOLS.contains(&tool)),
            _ => false,
        }
    }
}

/// What is known of the turn a session is on.
struct Turn {
    prompt: String,
    /// Whether Claude Code began it by itself. Unknown until its transcript
    /// says, a moment after the prompt.
    automatic: Option<bool>,
    /// How many later events have gone looking for that.
    lookups: u8,
}

/// A prompt kept back until it is known who sent it.
struct Held {
    event: Event,
    /// How long the transcript was when the prompt's hook ran: the note of
    /// who sent it is written after that.
    from: u64,
    /// When to look for the note next, and when to stop waiting for it.
    check_at: f64,
    until: f64,
}

struct Session {
    kind: Kind,
    status: Status,
    /// Its number beside the notch, from 1.
    number: usize,
    /// When the hook behind the latest applied event fired.
    last_event: f64,
    /// When the turn it is working on began.
    turn_began: f64,
    transcript_path: Option<String>,
    transcript_offset: u64,
    pid: i32,
    pid_first_seen: f64,
    pid_confirmed: bool,
    host: i32,
    /// When it finished, by the app's clock.
    finished_at: f64,
    /// When it really did, which the app may have learned only later.
    ended: f64,
    /// Whether the user has been in the session's app since it finished.
    seen: bool,
    /// Its mark shows until at least this time, even once seen.
    keep_until: f64,
    /// Whether the session itself has gone since it finished: it was quit, or
    /// its process exited. There is no longer anything to go back to in it.
    closed: bool,
    /// Whether its turn is over although its status says it is waiting: a
    /// project chat whose reply asks the user something.
    parked: bool,
    /// For a project chat, which the Claude app reports on: how long what it
    /// said can be relied on.
    good_until: Option<f64>,
    /// The project it is part of: its main chat, a thread, or a session that
    /// a thread started on this Mac.
    project: Option<String>,
    /// Whether that is only the likeliest project: claude.ai can follow the
    /// session, but the Claude app hasn't saved whose it is.
    guessed: bool,
    /// Its turn is over but background work it started isn't: until when to
    /// go by that without news. Claude takes a new turn once the work is done.
    background_until: Option<f64>,
}

/// What gets a mark or a number of its own: a session, or a whole project.
struct Entry {
    kind: Kind,
    number: usize,
    status: Status,
    /// Whether its turn is over, leaving only a mark to be seen.
    over: bool,
}

impl Session {
    fn new(kind: Kind, number: usize) -> Session {
        Session {
            kind,
            status: Status::Working,
            number,
            last_event: 0.0,
            turn_began: 0.0,
            transcript_path: None,
            transcript_offset: 0,
            pid: 0,
            pid_first_seen: 0.0,
            pid_confirmed: false,
            host: 0,
            finished_at: 0.0,
            ended: 0.0,
            seen: false,
            keep_until: 0.0,
            closed: false,
            parked: false,
            good_until: None,
            project: None,
            guessed: false,
            background_until: None,
        }
    }

    /// Whether its turn is over, leaving only a mark to be seen.
    fn over(&self) -> bool {
        self.status.finished() || self.parked
    }

    /// Whether it has nothing more to do for its project: its turn is over and
    /// so is the background work it started.
    fn at_rest(&self) -> bool {
        self.over() && self.background_until.is_none()
    }

    /// Whether the session is in the app at the front. One whose app isn't
    /// known could be in any terminal. A project is in the Claude app.
    fn in_front(&self, front: Front, claude_app: i32) -> bool {
        if self.project.is_some() && claude_app > 0 {
            return front.pid == claude_app;
        }
        if self.host > 0 { self.host == front.pid } else { front.terminal }
    }

    /// How long its project may still turn out to go on once it has finished.
    fn handover(&self) -> f64 {
        if self.good_until.is_some() { HANDOVER } else { REPORT_HANDOVER }
    }

    /// How long its mark shows at the least.
    fn hold(&self) -> f64 {
        if self.status == Status::Failed { FAILED_HOLD } else { DONE_HOLD }
    }

    fn note_process(&mut self, event: &Event, now: f64) {
        if event.pid > 1 && event.pid != self.pid {
            self.pid = event.pid;
            self.pid_first_seen = now;
            self.pid_confirmed = false;
        }
        if event.host > 0 {
            self.host = event.host;
        }
    }
}

/// Tools that hand control back to the user while the turn is still open.
const BLOCKING_TOOLS: [&str; 2] = ["AskUserQuestion", "ExitPlanMode"];
const ATTENTION_NOTIFICATIONS: [&str; 4] =
    ["permission_prompt", "elicitation_dialog", "elicitation_url_dialog", "agent_needs_input"];
/// How long a checkmark shows at the least, even when the user is already
/// looking at the session's app.
pub const DONE_HOLD: f64 = 2.6;
pub const FAILED_HOLD: f64 = 4.0;
/// A reported pid is trusted once it has stayed alive this long, in case it
/// was a short-lived wrapper rather than the agent itself.
const PID_TRUST_AFTER: f64 = 3.0;
/// How long Claude Code must have been idle before a turn with no "finished"
/// event is taken to have been stopped. Covers the event arriving late.
const IDLE_GRACE: f64 = 1.0;
/// A working project chat the Claude app has had no news of for this long is no
/// longer taken to be working: the app may have stopped following it part-way
/// through a turn. A long quiet step needs some room.
const REPORT_EXPIRES: f64 = 900.0;
/// The same for a turn whose end the Claude app isn't going to hear of. Most
/// such turns are short: the main chat dealing with a thread's report.
const UNFOLLOWED_EXPIRES: f64 = 90.0;
/// Work in a project passes from one part to another: the main chat starts a
/// thread, a thread reports back. The next part starts a second or two after
/// the last one ends, and the project counts as working across that gap.
pub const HANDOVER: f64 = 5.0;
/// A session on this Mac reports to its thread, which then has more to do. The
/// Claude app takes 15 to 45 seconds to save that the thread is working.
pub const REPORT_HANDOVER: f64 = 45.0;
const INTERRUPT_MARKER: &str = "[Request interrupted by user";
/// Claude Code notes who sent a prompt in its transcript about a tenth of a
/// second after the prompt's hook has run. Until that note turns up, or this
/// long has passed, a prompt isn't shown, so that a turn nobody asked for
/// never flashes up. The transcript is looked at this often meanwhile.
const ORIGIN_WAIT: f64 = 1.0;
const ORIGIN_CHECK: f64 = 0.05;
/// How many later events of a turn may look for a note that wasn't found.
const ORIGIN_LOOKUPS: u8 = 3;
/// Turns that begin with one of these did so on a timer, not at anyone's
/// request: `turnOrigin` for a scheduled job or a `/loop` wake-up, and the
/// ending of the `source` of a check-in on a goal or on background work.
const SCHEDULED: &str = "scheduled";
const CHECK_IN: &str = "-checkin";

pub struct Store {
    sessions: BTreeMap<String, Session>,
    /// When each session was last dropped, so a late-arriving event from the
    /// turn that just finished can't bring it back to life.
    ended_at: HashMap<String, f64>,
    /// When the last running session finished, leaving only checkmarks.
    all_finished_since: Option<f64>,
    /// Whether the user was away from the computer when last looked for.
    away: bool,
    /// The turn each Claude session is on.
    turns: HashMap<String, Turn>,
    /// Prompts waiting to hear who sent them.
    held: HashMap<String, Held>,
    /// The project each session on somebody's computer belongs to.
    links: HashMap<String, String>,
    /// Projects with nothing going on that may be between two parts, and
    /// until when.
    between: HashMap<String, f64>,
    /// The Claude app's process, while it reports on projects.
    claude_app: i32,
    log: fn(&str),
}

impl Store {
    pub fn new(log: fn(&str)) -> Store {
        Store {
            sessions: BTreeMap::new(),
            ended_at: HashMap::new(),
            all_finished_since: None,
            away: false,
            turns: HashMap::new(),
            held: HashMap::new(),
            links: HashMap::new(),
            between: HashMap::new(),
            claude_app: 0,
            log,
        }
    }

    // Events

    /// Takes one event. `now` is the current time in seconds since 1970.
    pub fn handle(&mut self, event: &Event, now: f64) {
        let Some(kind) = event.kind else { return };
        let key = format!("{}:{}", kind.name(), event.session);
        // The next thing a session's turn does settles a prompt still held
        // for it. If the session ends instead, the prompt came to nothing.
        if event.turn().is_some() {
            self.review(&key, now, true);
        } else if matches!(event.name.as_str(), "SessionEnd" | "Interrupt") {
            self.held.remove(&key);
        }

        if let ("UserPromptSubmit", Some((prompt, path))) = (event.name.as_str(), event.turn()) {
            // Who sent it isn't in the transcript yet: see `ORIGIN_WAIT`.
            self.turns.insert(key.clone(), Turn { prompt: prompt.to_string(), automatic: None, lookups: 0 });
            let from = event.transcript_size.unwrap_or_else(|| std::fs::metadata(path).map_or(0, |file| file.len()));
            let held = Held { event: event.clone(), from, check_at: now + ORIGIN_CHECK, until: now + ORIGIN_WAIT };
            self.held.insert(key, held);
        } else {
            self.admit(&key, kind, event, now);
        }
        self.settle(now);
    }

    /// Looks for who sent a held prompt, and shows it unless Claude Code did.
    /// On its last chance it is shown if that still isn't known.
    fn review(&mut self, key: &str, now: f64, last_chance: bool) {
        let Some(mut held) = self.held.remove(key) else { return };
        let last_chance = last_chance || now + 0.01 >= held.until;
        let (Some((prompt, path)), Some(kind)) = (held.event.turn(), held.event.kind) else { return };
        // Only what has been written since the prompt, until the last look.
        let origin = turn_origin(path, prompt, (!last_chance).then_some(held.from));
        if origin.is_none() && !last_chance {
            held.check_at = now + ORIGIN_CHECK;
            self.held.insert(key.to_string(), held);
            return;
        }
        if self.note_origin(key, prompt, origin) == Some(true) {
            self.hide(key, held.event.timestamp.unwrap_or(now), now);
        } else {
            self.apply(key, kind, &held.event, now);
        }
    }

    /// Records what the transcript said began a turn, and returns whether
    /// that was Claude Code itself.
    fn note_origin(&mut self, key: &str, prompt: &str, origin: Option<String>) -> Option<bool> {
        let automatic = origin.as_deref().map(|origin| origin == SCHEDULED || origin.ends_with(CHECK_IN));
        if automatic == Some(true) {
            (self.log)(&format!("{key} not shown: Claude Code began this turn itself ({})", origin.unwrap_or_default()));
        }
        if let Some(turn) = self.turns.get_mut(key).filter(|turn| turn.prompt == prompt) {
            turn.automatic = automatic;
        }
        automatic
    }

    /// A turn Claude Code began itself is under way in this session. If one
    /// is listed as running, it is the turn before, which must be over, or
    /// this one, shown before that was known.
    fn hide(&mut self, key: &str, timestamp: f64, now: f64) {
        if self.sessions.get(key).is_some_and(|session| !session.status.finished()) {
            self.end(key, timestamp, now, "hidden");
        }
    }

    /// Applies an event, unless it belongs to a turn Claude Code began by
    /// itself. Such a turn is shown only from the moment it needs the user.
    fn admit(&mut self, key: &str, kind: Kind, event: &Event, now: f64) {
        if let Some((prompt, path)) = event.turn() {
            if self.turns.get(key).is_none_or(|turn| turn.prompt != prompt) {
                // The first heard of this turn: the app started part-way through it.
                self.turns.insert(key.to_string(), Turn { prompt: prompt.to_string(), automatic: None, lookups: 0 });
            }
            let turn = self.turns.get_mut(key).expect("just checked or inserted");
            if turn.automatic.is_none() && turn.lookups < ORIGIN_LOOKUPS {
                turn.lookups += 1;
                self.note_origin(key, prompt, turn_origin(path, prompt, None));
            }
            let turn = self.turns.get_mut(key).expect("still there");
            if turn.automatic == Some(true) {
                if !event.needs_user() {
                    return self.hide(key, event.timestamp.unwrap_or(now), now);
                }
                turn.automatic = Some(false);
            }
        }
        self.apply(key, kind, event, now);
    }

    fn apply(&mut self, key: &str, kind: Kind, event: &Event, now: f64) {
        let timestamp = event.timestamp.unwrap_or(now);
        // Subagent activity keeps a live session alive but never starts one:
        // background subagents can outlast the turn that spawned them.
        let can_start = !event.from_subagent;

        match event.name.as_str() {
            "UserPromptSubmit" => self.activate(key, kind, event, timestamp, now, Status::Working, true, true),
            "PreToolUse" => {
                let blocking = event.tool_name.as_deref().is_some_and(|tool| BLOCKING_TOOLS.contains(&tool));
                let status = if blocking { Status::Waiting } else { Status::Working };
                self.activate(key, kind, event, timestamp, now, status, false, can_start);
            }
            "PostToolUse" | "PostToolUseFailure" => {
                self.activate(key, kind, event, timestamp, now, Status::Working, false, can_start);
            }
            "PermissionRequest" => self.activate(key, kind, event, timestamp, now, Status::Waiting, false, can_start),
            "Notification" => {
                let wants_attention =
                    event.notification_type.as_deref().is_some_and(|kind| ATTENTION_NOTIFICATIONS.contains(&kind));
                let working = self.sessions.get_mut(key).filter(|session| session.status == Status::Working);
                if let Some(session) = working.filter(|_| wants_attention) {
                    session.status = Status::Waiting;
                    (self.log)(&format!("{key} waiting for user"));
                }
            }
            "Stop" => self.finish(key, kind, event, Status::Done, timestamp, now),
            "StopFailure" => self.finish(key, kind, event, Status::Failed, timestamp, now),
            "Interrupt" | "SessionEnd" => {
                self.turns.remove(key);
                let finished = self.sessions.get_mut(key).map(|session| {
                    // One that had already finished keeps its checkmark until
                    // it has been seen: that is every `claude -p` run, which
                    // exits as soon as it's done.
                    session.closed = session.status.finished();
                    session.background_until = None;
                    session.closed
                });
                // A session that ends mid-turn leaves nothing behind.
                if finished == Some(false) {
                    self.end(key, timestamp, now, &event.name);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn activate(
        &mut self,
        key: &str,
        kind: Kind,
        event: &Event,
        timestamp: f64,
        now: f64,
        status: Status,
        new_turn: bool,
        can_start: bool,
    ) {
        if !new_turn && self.ended_at.get(key).is_some_and(|&ended| timestamp <= ended) {
            return;
        }
        if !self.sessions.contains_key(key) {
            if !can_start {
                return;
            }
            (self.log)(&format!("{key} started ({}, pid {})", event.name, event.pid));
            let mut session = Session::new(kind, self.free_number());
            session.turn_began = timestamp;
            self.sessions.insert(key.to_string(), session);
        }
        let session = self.sessions.get_mut(key).expect("just checked or inserted");

        if !new_turn {
            // Hooks run as separate background processes and can arrive out
            // of order; an older event must not overwrite a newer one.
            if timestamp < session.last_event {
                return;
            }
            // Nor does a subagent still winding down reopen a finished turn.
            if session.status.finished() && !can_start {
                if session.background_until.is_some() {
                    session.background_until = Some(now + REPORT_EXPIRES);
                }
                return;
            }
        }

        if session.status != status {
            (self.log)(&format!("{key} {}", if status == Status::Waiting { "waiting for user" } else { "working" }));
        }
        if new_turn || session.status.finished() {
            session.turn_began = timestamp;
        }
        session.status = status;
        session.last_event = timestamp;
        session.seen = false;
        session.closed = false;
        session.background_until = None;
        session.note_process(event, now);

        if let Some(path) = &event.transcript_path {
            if new_turn || session.transcript_path.as_ref() != Some(path) {
                // Only watch what's written from here on; earlier turns may
                // have been interrupted and must not count against this one.
                session.transcript_offset = std::fs::metadata(path).map_or(0, |file| file.len());
                session.transcript_path = Some(path.clone());
            }
        }
        if new_turn || timestamp == session.turn_began {
            self.join(key);
        }
    }

    fn finish(&mut self, key: &str, kind: Kind, event: &Event, status: Status, timestamp: f64, now: f64) {
        if self.ended_at.get(key).is_some_and(|&ended| timestamp <= ended) {
            return;
        }
        if !self.sessions.contains_key(key) {
            // The app was started mid-turn. The turn still earns its checkmark.
            self.sessions.insert(key.to_string(), Session::new(kind, self.free_number()));
        }
        let session = self.sessions.get_mut(key).expect("just checked or inserted");
        if timestamp < session.last_event {
            return;
        }
        session.status = status;
        session.last_event = timestamp;
        session.finished_at = now;
        session.ended = timestamp.min(now);
        session.seen = false;
        session.keep_until = 0.0;
        session.background_until = event.background.then_some(now + REPORT_EXPIRES);
        session.note_process(event, now);
        let background = if event.background { ", background work still going" } else { "" };
        (self.log)(&format!("{key} {}{background}", if status == Status::Done { "finished" } else { "failed" }));
        self.join(key);
    }

    /// Notes which sessions on people's computers are part of a project, and
    /// returns whether any listed here turned out to be.
    pub fn link(&mut self, project: &str, sessions: &[String], claude_app: i32, now: f64) -> bool {
        self.claude_app = claude_app;
        // Earlier ones stay: a thread only names the latest it started.
        self.links.extend(sessions.iter().map(|session| (bare(session).to_string(), project.to_string())));
        let joined = self.join_all();
        if joined {
            self.settle(now);
        }
        joined
    }

    /// Looks again at every session whose project isn't known for certain.
    fn join_all(&mut self) -> bool {
        let unsure = |session: &Session| session.project.is_none() || session.guessed;
        let keys: Vec<String> =
            self.sessions.iter().filter(|(_, session)| unsure(session)).map(|(key, _)| key.clone()).collect();
        keys.iter().filter(|key| self.join(key)).count() > 0
    }

    /// Makes a session on this Mac part of the project it was started for, if
    /// it was, and returns whether that changed anything. Claude Code's status
    /// file says what claude.ai calls it.
    ///
    /// The Claude app can take a minute to save whose it is. Until then, one
    /// that runs in that app and can be followed from claude.ai is taken to be
    /// part of the project that is showing, rather than given a number.
    fn join(&mut self, key: &str) -> bool {
        let Some(session) = self.sessions.get(key) else { return false };
        if session.kind != Kind::Claude || (session.project.is_some() && !session.guessed) {
            return false;
        }
        let id = key.split_once(':').map_or("", |(_, id)| id);
        let Some(bridge) = bridge_id(session, id) else { return false };
        let linked = self.links.get(bare(&bridge)).cloned();
        let guessed = linked.is_none();
        let in_claude_app = self.claude_app > 0 && session.host == self.claude_app;
        let Some(project) = linked.or_else(|| self.likeliest_project().filter(|_| in_claude_app && !session.guessed))
        else {
            return false;
        };
        let (own, before) = (session.number, session.project.clone());
        let moved = before.as_ref() != Some(&project);
        if moved {
            // Its number is its own to bring along, unless a guess shared one.
            let theirs = self.parts(&project).map(|part| part.number).min();
            let number = match (theirs, before) {
                (Some(theirs), None) => theirs.min(own),
                (Some(theirs), Some(_)) => theirs,
                (None, None) => own,
                (None, Some(_)) => self.free_number(),
            };
            for (other, session) in &mut self.sessions {
                if other == key || session.project.as_ref() == Some(&project) {
                    session.number = number;
                }
            }
            (self.log)(&format!("{key} is {}part of a project", if guessed { "probably " } else { "" }));
        }
        let session = self.sessions.get_mut(key).expect("looked up above");
        session.project = Some(project);
        session.guessed = guessed;
        moved
    }

    /// Of the projects showing, the one at work, or else the latest to be.
    fn likeliest_project(&self) -> Option<String> {
        let parts = self.sessions.values().filter(|session| session.project.is_some() && !session.guessed);
        let latest = parts.max_by(|a, b| {
            (!a.at_rest()).cmp(&!b.at_rest()).then(a.last_event.total_cmp(&b.last_event))
        });
        latest?.project.clone()
    }

    fn parts<'a>(&'a self, project: &'a str) -> impl Iterator<Item = &'a Session> {
        self.sessions.values().filter(move |session| session.project.as_deref() == Some(project))
    }

    /// Takes what the Claude app saved about a project chat. `host` is the
    /// Claude app.
    pub fn handle_project(&mut self, change: &Change, host: i32, now: f64) {
        let key = format!("{}:project:{}", Kind::Claude.name(), change.session);
        let good_until = change.heard_at + if change.followed { REPORT_EXPIRES } else { UNFOLLOWED_EXPIRES };
        let listed = self.sessions.get(&key);
        // A verdict only matters while the mark it changes is still there.
        // And old news doesn't say what is happening now.
        if (change.amends && !listed.is_some_and(Session::over))
            || (change.phase.running() && now > good_until)
        {
            return;
        }
        let (status, text) = match change.phase {
            Phase::Working => (Status::Working, "working"),
            Phase::Asking => (Status::Waiting, "waiting for user"),
            Phase::NeedsReply => (Status::Waiting, "finished, needs a reply"),
            Phase::Done => (Status::Done, "finished"),
            Phase::Failed => (Status::Failed, "failed"),
        };
        let parked = change.phase == Phase::NeedsReply;
        if listed.is_none_or(|session| session.status != status || session.parked != parked) {
            (self.log)(&format!("{key} {text}"));
        }
        self.claude_app = host;
        let number = self.parts(&change.project).map(|part| part.number).next().unwrap_or_else(|| self.free_number());
        let session = self.sessions.entry(key).or_insert_with(|| Session::new(Kind::Claude, number));
        session.status = status;
        session.parked = parked;
        session.project = Some(change.project.clone());
        session.host = host;
        session.good_until = Some(good_until);
        session.last_event = now;
        if !change.amends {
            session.finished_at = now;
            session.ended = change.at.min(now);
            session.seen = false;
            session.keep_until = 0.0;
        }
        // One started before its project showed may belong to it.
        self.join_all();
        self.settle(now);
    }

    /// Drops every project chat: the Claude app no longer reports on them.
    pub fn forget_projects(&mut self, now: f64) {
        let keys: Vec<String> =
            self.sessions.iter().filter(|(_, session)| session.good_until.is_some()).map(|(key, _)| key.clone()).collect();
        for key in keys {
            self.end(&key, now, now, "no longer reported on");
        }
        self.claude_app = 0;
        self.settle(now);
    }

    /// Drops a session without a checkmark.
    fn end(&mut self, key: &str, timestamp: f64, now: f64, reason: &str) {
        self.sessions.remove(key);
        self.ended_at.insert(key.to_string(), timestamp);
        if self.ended_at.len() > 64 {
            let cutoff = now - 600.0;
            self.ended_at.retain(|_, ended| *ended > cutoff);
        }
        if self.turns.len() > 64 {
            // Forgetting a turn only costs another look at its transcript.
            self.turns.retain(|key, _| self.sessions.contains_key(key) || self.held.contains_key(key));
        }
        (self.log)(&format!("{key} {reason}"));
    }

    /// The lowest number no listed session is using.
    fn free_number(&self) -> usize {
        (1..).find(|number| self.sessions.values().all(|session| session.number != *number)).unwrap_or(1)
    }

    // The user looking

    /// Notes which finished sessions the user can now see: those running in
    /// the app at the front, if the user is there. Call it after every event
    /// and whenever the front app changes.
    pub fn look(&mut self, front: Front, now: f64) {
        // Switching to a session's app clears its checkmark there and then.
        // Someone coming back to a computer that already had it in front
        // gets a moment to notice the checkmark first.
        let returning = self.away && front.present;
        self.away = !front.present;
        if front.present {
            let over = self.over();
            for (key, session) in &mut self.sessions {
                if over.contains(key) && !session.seen && session.in_front(front, self.claude_app) {
                    session.seen = true;
                    if returning {
                        session.keep_until = now + session.hold();
                    }
                    (self.log)(&format!("{key} seen"));
                }
            }
        }
        self.settle(now);
    }

    /// Whether a finished session's app is in front with nobody there to see
    /// it. The system doesn't say when the user comes back, so the app keeps
    /// looking for them while this holds.
    pub fn awaits_return(&self, front: Front) -> bool {
        let over = self.over();
        let unseen = |(key, session): (&String, &Session)| {
            over.contains(key) && !session.seen && session.in_front(front, self.claude_app)
        };
        !front.present && self.sessions.iter().any(unseen)
    }

    /// The app with this pid has quit. Checkmarks for sessions that finished
    /// in it go too: there is nothing left to come back to.
    pub fn host_quit(&mut self, host: i32, now: f64) {
        if host <= 0 {
            return;
        }
        let mut gone: Vec<(String, f64)> = Vec::new();
        for (key, session) in self.sessions.iter_mut().filter(|(_, session)| session.host == host) {
            if session.over() || session.good_until.is_some() {
                gone.push((key.clone(), session.last_event));
            } else {
                // Still going (under nohup, say): any terminal will do now.
                session.host = 0;
            }
        }
        for (key, last_event) in gone {
            self.end(&key, last_event, now, "gone with its app");
        }
        self.settle(now);
    }

    /// Clears checkmarks the user has seen, once each has had its moment.
    /// When every session has finished, that is all the seen ones. While
    /// others are still running, a finished session keeps its place among the
    /// numbers unless it has also closed. Ones not yet seen always stay.
    fn settle(&mut self, now: f64) {
        self.between.clear();
        for project in self.sessions.values().filter_map(|session| session.project.as_ref()) {
            // What matters is when the last part to finish did.
            let last = self.parts(project).max_by(|a, b| a.ended.total_cmp(&b.ended)).expect("it has this one");
            let until = last.ended + last.handover();
            if self.parts(project).all(Session::at_rest) && now + 0.01 < until {
                self.between.insert(project.clone(), until);
            }
        }

        if !self.sessions.is_empty() && !self.has_running() {
            self.all_finished_since.get_or_insert(now);
        } else {
            self.all_finished_since = None;
        }

        let cleared: Vec<(String, f64)> = self
            .sessions
            .iter()
            .filter(|(_, session)| self.clears_at(session).is_some_and(|due| now + 0.05 >= due))
            .map(|(key, session)| (key.clone(), session.last_event))
            .collect();
        for (key, last_event) in cleared {
            self.end(&key, last_event, now, "cleared");
        }
        if self.sessions.is_empty() {
            self.all_finished_since = None;
        }
    }

    /// When a session's checkmark is due to clear, if it is at all.
    fn clears_at(&self, session: &Session) -> Option<f64> {
        if !session.over() || !session.seen {
            return None;
        }
        if let Some(project) = &session.project {
            // A project goes as a whole.
            if self.between.contains_key(project) || !self.parts(project).all(|part| part.at_rest() && part.seen) {
                return None;
            }
        }
        let due = match self.all_finished_since {
            Some(since) => {
                let failed = self.entries().iter().any(|entry| entry.status == Status::Failed);
                since + if failed { FAILED_HOLD } else { DONE_HOLD }
            }
            None if session.closed && session.project.is_none() => session.finished_at + session.hold(),
            None => return None,
        };
        Some(due.max(session.keep_until))
    }

    /// When [`Store::tick`] next needs calling, if at all: the moment a
    /// checkmark the user has already seen is due to clear, a held prompt is
    /// due another look, or a project turns out to have finished.
    pub fn deadline(&self) -> Option<f64> {
        let clearing = self.sessions.values().filter_map(|session| self.clears_at(session));
        clearing.chain(self.held.values().map(|held| held.check_at)).chain(self.between.values().copied()).reduce(f64::min)
    }

    pub fn tick(&mut self, now: f64) {
        let due: Vec<String> =
            self.held.iter().filter(|(_, held)| now + 0.01 >= held.check_at).map(|(key, _)| key.clone()).collect();
        for key in due {
            self.review(&key, now, false);
        }
        self.settle(now);
    }

    // Presentation

    /// What there is to show: each session that stands on its own, and each
    /// project as one. Like a session with subagents, a project is working
    /// while any part of it is, and only stands out sooner if a part has
    /// stopped to ask. How it ended is how the last part to finish did.
    fn entries(&self) -> Vec<Entry> {
        let mut projects = HashSet::new();
        let mut entries = Vec::new();
        for session in self.sessions.values() {
            let (status, over) = match &session.project {
                None => (session.status, session.over()),
                Some(project) if projects.insert(project) => self.project_status(project),
                Some(_) => continue,
            };
            entries.push(Entry { kind: session.kind, number: session.number, status, over });
        }
        entries
    }

    fn project_status(&self, project: &str) -> (Status, bool) {
        let mut going = self.parts(project).filter(|part| !part.at_rest()).peekable();
        if going.peek().is_some() {
            let asking = going.any(|part| !part.over() && part.status == Status::Waiting);
            return (if asking { Status::Waiting } else { Status::Working }, false);
        }
        let last = self.parts(project).max_by(|a, b| a.ended.total_cmp(&b.ended));
        match last {
            Some(last) if !self.between.contains_key(project) => (last.status, true),
            _ => (Status::Working, false),
        }
    }

    /// The sessions that have finished, and whose whole project has.
    fn over(&self) -> HashSet<String> {
        let over = |session: &Session| match &session.project {
            Some(project) => self.project_status(project).1,
            None => session.over(),
        };
        self.sessions.iter().filter(|(_, session)| over(session)).map(|(key, _)| key.clone()).collect()
    }

    pub fn state(&self) -> IslandState {
        let mut state = IslandState::default();
        // Numbers appear with a second session and go once all have finished.
        let entries = self.entries();
        let numbered = entries.len() > 1 && self.has_running();
        for entry in entries {
            let logo = &mut state.agents[entry.kind as usize];
            *logo = Some(match *logo {
                _ if numbered => Status::Working,
                Some(other) if other.urgency() > entry.status.urgency() => other,
                _ => entry.status,
            });
            if numbered && entry.number <= MAX_NUMBERS {
                state.numbers[entry.number - 1] = Some(entry.status);
            }
        }
        state
    }

    /// The current state as a log line.
    pub fn describe(&self) -> String {
        let state = self.state();
        if !state.visible() {
            return "island: hidden".into();
        }
        let logos: Vec<String> = Kind::ALL
            .into_iter()
            .filter_map(|kind| Some(format!("{} {}", kind.name(), state.of(kind)?.name())))
            .collect();
        let numbers: Vec<String> = state
            .numbers
            .iter()
            .enumerate()
            .filter_map(|(index, status)| Some(format!("{} {}", index + 1, (*status)?.name())))
            .collect();
        let numbers = if numbers.is_empty() { String::new() } else { format!(", numbers [{}]", numbers.join(", ")) };
        let running = self.entries().iter().filter(|entry| !entry.over).count();
        format!("island: {}{numbers}, {running} active", logos.join(" + "))
    }

    /// Whether any session or project is at work.
    pub fn has_running(&self) -> bool {
        self.entries().iter().any(|entry| !entry.over)
    }

    /// Whether nothing is listed at all, running or finished, and no prompt
    /// is waiting to be.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.held.is_empty()
    }

    // Sessions that end without telling us

    /// Hooks don't fire when the user stops a Claude turn with Escape or
    /// when an agent process dies, so running sessions are checked once a
    /// second. Returns whether any session ended.
    pub fn check_sessions(&mut self, now: f64, alive: impl Fn(i32) -> bool) -> bool {
        // Each with why it ended and when, for telling late events apart.
        let mut ended: Vec<(String, &str, f64)> = Vec::new();
        for (key, session) in &mut self.sessions {
            if session.over() {
                session.closed |= session.pid_confirmed && !alive(session.pid);
                if session.closed || session.background_until.is_some_and(|until| now > until) {
                    session.background_until = None;
                }
                continue;
            }
            if let Some(good_until) = session.good_until {
                if now > good_until {
                    ended.push((key.clone(), "no longer reported on", now));
                }
                continue;
            }
            if session.pid > 0 {
                if alive(session.pid) {
                    if now - session.pid_first_seen >= PID_TRUST_AFTER {
                        session.pid_confirmed = true;
                    }
                } else if session.pid_confirmed {
                    ended.push((key.clone(), "process exited", now));
                    continue;
                }
            }
            if session.kind != Kind::Claude {
                continue;
            }
            // Stopped part-way through a reply: Claude Code notes it in the transcript.
            if let Some(path) = &session.transcript_path {
                if transcript_shows_interrupt(path, &mut session.transcript_offset) {
                    ended.push((key.clone(), "interrupted", now));
                    continue;
                }
            }
            // Stopped before the reply began, it notes nothing anywhere. But
            // it has gone idle, during this turn, without the turn finishing.
            let id = key.split_once(':').map_or("", |(_, id)| id);
            if let Some(idle_since) = idle_since(session, id) {
                if idle_since > session.turn_began && now - idle_since >= IDLE_GRACE {
                    ended.push((key.clone(), "stopped", idle_since));
                }
            }
        }
        for (key, reason, when) in &ended {
            self.end(key, *when, now, reason);
        }
        // Claude Code may note what claude.ai calls a session only after its
        // first events.
        if self.claude_app > 0 {
            self.join_all();
        }
        self.settle(now);
        !ended.is_empty()
    }
}

/// When Claude Code last went idle in this session, if it is idle now.
///
/// Claude Code keeps a small status file per running process, next to its
/// transcripts. It is not a documented interface, so anything unexpected in
/// it, or its absence, simply means "don't know".
fn idle_since(session: &Session, id: &str) -> Option<f64> {
    let data = read_status(session, id)?;
    let status = Json::new(&data);
    if status.get("status")?.as_string()? != "idle" {
        return None;
    }
    Some(status.get("statusUpdatedAt")?.as_f64()? / 1000.0)
}

/// What claude.ai calls this session, if it can be followed from there. From
/// the same file, and no more certain.
fn bridge_id(session: &Session, id: &str) -> Option<String> {
    Json::new(&read_status(session, id)?).get("bridgeSessionId")?.as_string()
}

/// The status file, if it is about this session.
fn read_status(session: &Session, id: &str) -> Option<Vec<u8>> {
    if session.pid <= 0 {
        return None;
    }
    let data = std::fs::read(status_file(session)?).ok()?;
    (Json::new(&data).get("sessionId")?.as_string()? == id).then_some(data)
}

/// `<claude's folder>/sessions/<pid>.json`. The transcript is at
/// `<claude's folder>/projects/<project>/<session>.jsonl`.
fn status_file(session: &Session) -> Option<PathBuf> {
    let folder = match &session.transcript_path {
        Some(transcript) => Path::new(transcript).ancestors().nth(3)?.to_path_buf(),
        None => std::env::home_dir()?.join(".claude"),
    };
    Some(folder.join("sessions").join(format!("{}.json", session.pid)))
}

/// What began the turn with this prompt id, in the words of Claude Code's
/// transcript: `human`, `task_notification`, `scheduled`, or the source of a
/// check-in such as `goal-checkin`. `None` if the transcript doesn't say.
///
/// Reads the transcript from `from` on, or else its last few megabytes. Like
/// the status file, these labels are not a documented interface.
fn turn_origin(path: &str, prompt: &str, from: Option<u64>) -> Option<String> {
    const MAX_CHUNK: u64 = 8 << 20;

    let mut file = File::open(path).ok()?;
    let end = file.seek(SeekFrom::End(0)).ok()?;
    let start = from.unwrap_or(0).min(end).max(end.saturating_sub(MAX_CHUNK));
    let mut data = Vec::new();
    file.seek(SeekFrom::Start(start)).ok()?;
    file.take(end - start).read_to_end(&mut data).ok()?;

    let id = format!("\"promptId\":\"{prompt}\"");
    // The prompt's own record says; the tool results that follow it don't.
    data.split(|&byte| byte == b'\n')
        .rev()
        .filter(|line| contains(line, id.as_bytes()))
        .find_map(|line| origin_in(line, prompt))
}

fn origin_in(line: &[u8], prompt: &str) -> Option<String> {
    let record = Json::new(line);
    let text = |json: Option<Json>, key: &str| json?.get(key)?.as_string();
    if text(Some(record), "type")? != "user" || text(Some(record), "promptId")? != prompt {
        return None;
    }
    let origin = text(Some(record), "turnOrigin")?;
    // A check-in arrives as one more task notification. What sets it apart
    // is where Claude Code says the notification came from.
    let source = text(record.get("queueOrigin"), "source").or_else(|| text(record.get("origin"), "source"));
    Some(source.filter(|source| source.ends_with(CHECK_IN)).unwrap_or(origin))
}

fn contains(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|window| window == part)
}

/// Reads what was appended to a Claude Code transcript since `offset` and
/// reports whether it records the user interrupting the turn.
fn transcript_shows_interrupt(path: &str, offset: &mut u64) -> bool {
    const MAX_CHUNK: u64 = 4 << 20;

    let Ok(mut file) = File::open(path) else { return false };
    let Ok(end) = file.seek(SeekFrom::End(0)) else { return false };
    if end < *offset {
        *offset = end; // the file was replaced by a shorter one
    }
    if end == *offset {
        return false;
    }

    let start = (*offset).max(end.saturating_sub(MAX_CHUNK));
    let mut data = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(end - start).read_to_end(&mut data).is_err() {
        return false;
    }

    // Consume whole lines only; a half-written line is re-read next time.
    let Some(last_newline) = data.iter().rposition(|&byte| byte == b'\n') else {
        if data.len() as u64 >= MAX_CHUNK {
            *offset = end;
        }
        return false;
    };
    *offset = start + last_newline as u64 + 1;

    data[..last_newline].split(|&byte| byte == b'\n').any(is_interrupt_record)
}

/// The marker also shows up quoted inside tool output, so this requires the
/// exact record Claude Code writes for a real interrupt.
fn is_interrupt_record(line: &[u8]) -> bool {
    if !contains(line, INTERRUPT_MARKER.as_bytes()) {
        return false;
    }
    let record = Json::new(line);
    let is = |json: Json, key: &str, expected: &str| {
        json.get(key).and_then(Json::as_string).as_deref() == Some(expected)
    };
    let first_content = record.get("message").and_then(|message| message.get("content")).and_then(Json::first);

    is(record, "type", "user")
        && record.get("isSidechain").and_then(Json::as_bool) != Some(true)
        && first_content.is_some_and(|content| {
            is(content, "type", "text")
                && content
                    .get("text")
                    .and_then(Json::as_string)
                    .is_some_and(|text| text.starts_with(INTERRUPT_MARKER))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use Status::*;

    const T: f64 = 1_000_000.0;
    /// The terminal the test sessions run in, and some other app.
    const TERMINAL: Front = Front { pid: 700, terminal: true, present: true };
    const BROWSER: Front = Front { pid: 800, terminal: false, present: true };
    /// Another terminal, which none of the test sessions run in.
    const OTHER_TERMINAL: Front = Front { pid: 999, terminal: true, present: true };

    fn store() -> Store {
        Store::new(|_| {})
    }

    /// An event from a session running in the terminal.
    fn event(kind: Kind, name: &str, session: &str) -> Event {
        Event { kind: Some(kind), name: name.into(), session: session.into(), host: TERMINAL.pid, ..Event::default() }
    }

    fn claude(name: &str, session: &str) -> Event {
        event(Kind::Claude, name, session)
    }

    fn logos(store: &Store) -> [Option<Status>; 2] {
        store.state().agents
    }

    /// The numbers beside the notch, in order.
    fn numbers(store: &Store) -> Vec<Option<Status>> {
        let numbers = store.state().numbers;
        let used = numbers.iter().rposition(Option::is_some).map_or(0, |last| last + 1);
        numbers[..used].to_vec()
    }

    #[test]
    fn a_turn_runs_from_prompt_to_checkmark() {
        let mut store = store();
        assert_eq!(store.describe(), "island: hidden");

        store.handle(&claude("UserPromptSubmit", "a"), T);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        store.handle(&claude("PermissionRequest", "a"), T + 1.0);
        assert_eq!(store.describe(), "island: claude waiting, 1 active");
        store.handle(&claude("PostToolUse", "a"), T + 2.0);
        assert_eq!(logos(&store), [Some(Working), None]);

        let ask = Event { tool_name: Some("AskUserQuestion".into()), ..claude("PreToolUse", "a") };
        store.handle(&ask, T + 3.0);
        assert_eq!(logos(&store), [Some(Waiting), None]);
        let bash = Event { tool_name: Some("Bash".into()), ..claude("PreToolUse", "a") };
        store.handle(&bash, T + 4.0);
        assert_eq!(logos(&store), [Some(Working), None]);

        store.handle(&claude("Stop", "a"), T + 5.0);
        assert_eq!(store.describe(), "island: claude done, 0 active");
        assert!(!store.has_running());
        assert!(!store.is_empty());
        // One session never gets a number.
        assert!(numbers(&store).is_empty());
    }

    #[test]
    fn the_checkmark_stays_until_the_user_comes_to_the_terminal() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.look(BROWSER, T);
        store.handle(&claude("Stop", "a"), T + 5.0);
        store.look(BROWSER, T + 5.0);

        // Nothing clears it while they are elsewhere, however long.
        assert_eq!(store.deadline(), None);
        store.tick(T + 3600.0);
        store.look(Front { pid: 801, ..BROWSER }, T + 3601.0);
        assert_eq!(logos(&store), [Some(Done), None]);

        // Coming back to the terminal does, at once.
        store.look(TERMINAL, T + 7200.0);
        assert_eq!(store.describe(), "island: hidden");
        assert!(store.is_empty());
    }

    #[test]
    fn a_checkmark_waits_for_a_user_who_has_stepped_away() {
        let nobody_there = Front { present: false, ..TERMINAL };
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.look(TERMINAL, T);
        // It finishes with its terminal in front, but nobody at the keyboard.
        store.handle(&claude("Stop", "a"), T + 60.0);
        store.look(nobody_there, T + 60.0);
        assert!(store.awaits_return(nobody_there));
        assert_eq!(store.deadline(), None);
        store.tick(T + 3600.0);
        store.look(nobody_there, T + 3600.0);
        assert_eq!(logos(&store), [Some(Done), None]);

        // They come back. It has been seen now, and stays a moment so they notice.
        store.look(TERMINAL, T + 7200.0);
        assert!(!store.awaits_return(TERMINAL));
        assert_eq!(logos(&store), [Some(Done), None]);
        assert_eq!(store.deadline(), Some(T + 7200.0 + DONE_HOLD));
        store.tick(T + 7200.0 + DONE_HOLD);
        assert_eq!(store.describe(), "island: hidden");

        // Locked, the lock screen is in front. Unlocking into another app
        // shows nothing new; clicking over to the terminal then clears at once.
        let locked = Front { pid: 411, terminal: false, present: false };
        store.handle(&claude("UserPromptSubmit", "b"), T + 8000.0);
        store.look(locked, T + 8000.0);
        store.handle(&claude("Stop", "b"), T + 8001.0);
        store.look(locked, T + 8001.0);
        assert!(!store.awaits_return(locked));
        store.look(BROWSER, T + 9000.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        assert_eq!(store.deadline(), None);
        store.look(TERMINAL, T + 9010.0);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_checkmark_seen_as_it_happens_still_shows_for_a_moment() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&claude("Stop", "a"), T + 5.0);
        store.look(TERMINAL, T + 5.0);

        assert_eq!(logos(&store), [Some(Done), None]);
        assert_eq!(store.deadline(), Some(T + 5.0 + DONE_HOLD));
        store.tick(T + 5.0 + DONE_HOLD - 1.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        store.tick(T + 5.0 + DONE_HOLD);
        assert_eq!(store.describe(), "island: hidden");
        assert_eq!(store.deadline(), None);
    }

    #[test]
    fn switching_to_the_terminal_just_after_it_finishes_keeps_the_moment() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&claude("StopFailure", "a"), T + 5.0);
        store.look(BROWSER, T + 5.0);
        store.look(TERMINAL, T + 6.0);
        assert_eq!(logos(&store), [Some(Failed), None]);
        assert_eq!(store.deadline(), Some(T + 5.0 + FAILED_HOLD));
        store.tick(T + 5.0 + FAILED_HOLD);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_session_with_no_known_app_is_seen_from_any_terminal() {
        let mut store = store();
        let background = |name: &str| Event { host: 0, ..claude(name, "bg") };
        store.handle(&background("UserPromptSubmit"), T);
        store.handle(&background("Stop"), T + 1.0);
        store.look(BROWSER, T + 1.0);
        store.tick(T + 100.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        store.look(OTHER_TERMINAL, T + 200.0);
        assert_eq!(store.describe(), "island: hidden");

        // A session whose app is known is not: only that app counts.
        store.handle(&claude("UserPromptSubmit", "a"), T + 300.0);
        store.handle(&claude("Stop", "a"), T + 301.0);
        store.look(OTHER_TERMINAL, T + 400.0);
        assert_eq!(logos(&store), [Some(Done), None]);
    }

    #[test]
    fn several_sessions_get_numbers_that_turn_into_checkmarks() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        assert!(numbers(&store).is_empty());

        store.handle(&claude("UserPromptSubmit", "b"), T + 1.0);
        store.handle(&claude("UserPromptSubmit", "c"), T + 2.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Working), Some(Working)]);
        assert_eq!(store.describe(), "island: claude working, numbers [1 working, 2 working, 3 working], 3 active");

        // The number turns into a checkmark; the logo carries no mark meanwhile.
        store.handle(&claude("Stop", "b"), T + 3.0);
        store.handle(&claude("PermissionRequest", "c"), T + 3.5);
        assert_eq!(numbers(&store), [Some(Working), Some(Done), Some(Waiting)]);
        assert_eq!(logos(&store), [Some(Working), None]);

        // Being seen, or time passing, doesn't take a checkmark away while others run.
        store.look(TERMINAL, T + 4.0);
        store.tick(T + 100.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Done), Some(Waiting)]);

        store.handle(&claude("StopFailure", "c"), T + 101.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Done), Some(Failed)]);

        // The last one finishing folds everything into the mark on the logo.
        store.look(BROWSER, T + 102.0);
        store.handle(&claude("Stop", "a"), T + 103.0);
        store.look(BROWSER, T + 103.0);
        assert!(numbers(&store).is_empty());
        assert_eq!(store.describe(), "island: claude failed, 0 active");

        // "b" was seen earlier and clears; the other two wait for the user.
        store.tick(T + 103.0 + FAILED_HOLD);
        assert_eq!(logos(&store), [Some(Failed), None]);
        store.look(TERMINAL, T + 500.0);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_finished_session_that_closes_gives_up_its_place_once_seen() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&claude("UserPromptSubmit", "b"), T);
        store.handle(&claude("Stop", "a"), T + 1.0);
        store.look(TERMINAL, T + 2.0);
        // Seen but still open: it keeps its checkmark while the other runs.
        store.tick(T + 100.0);
        assert_eq!(store.deadline(), None);
        assert_eq!(numbers(&store), [Some(Done), Some(Working)]);
        // Then the user quits it.
        store.handle(&claude("SessionEnd", "a"), T + 101.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        // One that closes unseen (a one-shot run in another window) waits to be seen.
        store.look(BROWSER, T + 200.0);
        store.handle(&claude("UserPromptSubmit", "c"), T + 200.0);
        store.handle(&claude("Stop", "c"), T + 201.0);
        store.handle(&claude("SessionEnd", "c"), T + 201.1);
        store.look(BROWSER, T + 201.1);
        store.tick(T + 250.0);
        assert_eq!(numbers(&store), [Some(Done), Some(Working)]);
        store.look(TERMINAL, T + 300.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        // One that finishes and closes in front of the user still gets its moment.
        store.handle(&claude("UserPromptSubmit", "d"), T + 400.0);
        store.handle(&claude("StopFailure", "d"), T + 401.0);
        store.handle(&claude("SessionEnd", "d"), T + 401.1);
        store.look(TERMINAL, T + 401.1);
        assert_eq!(numbers(&store), [Some(Failed), Some(Working)]);
        assert_eq!(store.deadline(), Some(T + 401.0 + FAILED_HOLD));
        store.tick(T + 401.0 + FAILED_HOLD);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        // A process that exits counts as closing too.
        store.handle(&Event { pid: 4242, ..claude("UserPromptSubmit", "e") }, T + 500.0);
        store.check_sessions(T + 504.0, |_| true);
        store.handle(&Event { pid: 4242, ..claude("Stop", "e") }, T + 505.0);
        store.look(TERMINAL, T + 505.0);
        store.check_sessions(T + 506.0, |pid| pid != 4242);
        assert_eq!(numbers(&store), [Some(Done), Some(Working)]);
        store.check_sessions(T + 508.0, |pid| pid != 4242);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        // Resuming a session reopens it.
        store.handle(&claude("Stop", "b"), T + 600.0);
        store.handle(&claude("SessionEnd", "b"), T + 600.1);
        store.handle(&claude("UserPromptSubmit", "b"), T + 601.0);
        store.handle(&claude("UserPromptSubmit", "f"), T + 601.0);
        store.handle(&claude("Stop", "b"), T + 602.0);
        store.look(TERMINAL, T + 602.0);
        store.tick(T + 700.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Done)]);
    }

    #[test]
    fn a_finished_session_picks_its_number_back_up_when_it_resumes() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&claude("UserPromptSubmit", "b"), T);
        store.handle(&claude("Stop", "a"), T + 1.0);
        store.handle(&claude("Stop", "b"), T + 2.0);
        store.look(BROWSER, T + 2.0);
        assert!(numbers(&store).is_empty());
        assert_eq!(logos(&store), [Some(Done), None]);

        // One of them is prompted again: its number is back, the other keeps its checkmark.
        store.handle(&claude("UserPromptSubmit", "b"), T + 10.0);
        assert_eq!(numbers(&store), [Some(Done), Some(Working)]);
        assert_eq!(logos(&store), [Some(Working), None]);
    }

    #[test]
    fn numbers_are_reused_once_a_session_leaves() {
        let mut store = store();
        for session in ["a", "b", "c"] {
            store.handle(&claude("UserPromptSubmit", session), T);
        }
        store.handle(&claude("SessionEnd", "b"), T + 1.0);
        assert_eq!(numbers(&store), [Some(Working), None, Some(Working)]);
        store.handle(&event(Kind::Codex, "UserPromptSubmit", "d"), T + 2.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Working), Some(Working)]);
        assert_eq!(logos(&store), [Some(Working), Some(Working)]);

        // Down to one session, the numbers go.
        for session in ["a", "c"] {
            store.handle(&claude("SessionEnd", session), T + 3.0);
        }
        assert!(numbers(&store).is_empty());
        assert_eq!(logos(&store), [None, Some(Working)]);
    }

    #[test]
    fn each_agent_gets_its_own_mark_once_all_are_done() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&event(Kind::Codex, "UserPromptSubmit", "x"), T);
        assert_eq!(store.describe(), "island: claude working + codex working, numbers [1 working, 2 working], 2 active");
        store.handle(&event(Kind::Codex, "StopFailure", "x"), T + 1.0);
        store.handle(&claude("Stop", "a"), T + 2.0);
        assert_eq!(store.describe(), "island: claude done + codex failed, 0 active");
    }

    #[test]
    fn a_straggler_from_a_finished_turn_does_not_revive_it() {
        let mut store = store();
        store.handle(&Event { timestamp: Some(T), ..claude("UserPromptSubmit", "a") }, T);
        store.handle(&Event { timestamp: Some(T + 5.0), ..claude("Stop", "a") }, T + 5.0);
        // An older event arriving late, and a subagent still winding down.
        store.handle(&Event { timestamp: Some(T + 4.9), ..claude("PostToolUse", "a") }, T + 5.1);
        store.handle(&Event { timestamp: Some(T + 5.5), from_subagent: true, ..claude("PostToolUse", "a") }, T + 5.5);
        store.handle(&Event { notification_type: Some("permission_prompt".into()), ..claude("Notification", "a") }, T + 5.6);
        assert_eq!(logos(&store), [Some(Done), None]);

        // Nor after the checkmark has been seen and cleared.
        store.look(TERMINAL, T + 10.0);
        assert!(store.is_empty());
        store.handle(&Event { timestamp: Some(T + 4.9), ..claude("PostToolUse", "a") }, T + 11.0);
        store.handle(&Event { timestamp: Some(T + 5.0), ..claude("Stop", "a") }, T + 11.0);
        assert!(store.is_empty());

        // The agent carrying on by itself does reopen the turn, as does a new prompt.
        store.handle(&Event { timestamp: Some(T + 20.0), ..claude("PreToolUse", "a") }, T + 20.0);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&Event { timestamp: Some(T + 21.0), ..claude("Stop", "a") }, T + 21.0);
        store.handle(&Event { timestamp: Some(T + 22.0), ..claude("UserPromptSubmit", "a") }, T + 22.0);
        assert_eq!(logos(&store), [Some(Working), None]);
    }

    #[test]
    fn a_turn_that_ends_before_the_app_saw_it_start_still_gets_its_checkmark() {
        let mut store = store();
        store.handle(&claude("Stop", "a"), T);
        assert_eq!(store.describe(), "island: claude done, 0 active");
    }

    #[test]
    fn events_arriving_out_of_order_apply_in_the_order_they_happened() {
        let mut store = store();
        store.handle(&Event { timestamp: Some(T), ..claude("UserPromptSubmit", "a") }, T);
        store.handle(&Event { timestamp: Some(T + 0.50), ..claude("PermissionRequest", "a") }, T + 0.6);
        store.handle(&Event { timestamp: Some(T + 0.49), ..claude("PreToolUse", "a") }, T + 0.6);
        assert_eq!(logos(&store), [Some(Waiting), None]);
    }

    #[test]
    fn subagents_and_idle_notifications_never_start_a_session() {
        let mut store = store();
        store.handle(&Event { from_subagent: true, ..claude("PreToolUse", "a") }, T);
        store.handle(&Event { notification_type: Some("idle_prompt".into()), ..claude("Notification", "b") }, T);
        store.handle(&Event { notification_type: Some("permission_prompt".into()), ..claude("Notification", "c") }, T);
        store.handle(&claude("SessionEnd", "d"), T);
        assert_eq!(store.describe(), "island: hidden");

        // But they do count for a session that is already running.
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&Event { notification_type: Some("idle_prompt".into()), ..claude("Notification", "a") }, T + 1.0);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&Event { notification_type: Some("permission_prompt".into()), ..claude("Notification", "a") }, T + 2.0);
        assert_eq!(logos(&store), [Some(Waiting), None]);
        store.handle(&Event { from_subagent: true, ..claude("PostToolUse", "a") }, T + 3.0);
        assert_eq!(logos(&store), [Some(Working), None]);
    }

    #[test]
    fn interrupts_and_exits_leave_no_checkmark() {
        let mut store = store();
        store.handle(&event(Kind::Codex, "UserPromptSubmit", "x"), T);
        assert_eq!(logos(&store), [None, Some(Working)]);
        store.handle(&event(Kind::Codex, "Interrupt", "x"), T + 1.0);
        assert_eq!(store.describe(), "island: hidden");

        // A session quit mid-turn leaves nothing either.
        store.handle(&claude("UserPromptSubmit", "a"), T + 2.0);
        store.handle(&claude("SessionEnd", "a"), T + 3.0);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_one_shot_run_keeps_its_checkmark_after_it_exits() {
        let mut store = store();
        store.handle(&Event { pid: 4242, ..claude("UserPromptSubmit", "a") }, T);
        store.check_sessions(T + 4.0, |_| true);
        store.look(BROWSER, T + 4.0);
        // `claude -p` finishes, ends its session and exits, all at once.
        store.handle(&Event { pid: 4242, ..claude("Stop", "a") }, T + 5.0);
        store.handle(&Event { pid: 4242, ..claude("SessionEnd", "a") }, T + 5.1);
        store.look(BROWSER, T + 5.1);
        assert!(!store.check_sessions(T + 6.0, |_| false));
        store.tick(T + 600.0);
        assert_eq!(store.describe(), "island: claude done, 0 active");

        store.look(TERMINAL, T + 700.0);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_session_ends_when_its_agent_process_exits() {
        let mut store = store();
        store.handle(&Event { pid: 4242, ..claude("UserPromptSubmit", "a") }, T);

        // Seen alive for long enough to be trusted, then gone.
        assert!(!store.check_sessions(T + 1.0, |_| true));
        assert!(!store.check_sessions(T + 3.5, |_| true));
        assert!(store.check_sessions(T + 4.5, |_| false));
        assert_eq!(store.describe(), "island: hidden");

        // A pid that vanishes straight away was a wrapper, not the agent.
        store.handle(&Event { pid: 4343, ..claude("UserPromptSubmit", "b") }, T + 10.0);
        assert!(!store.check_sessions(T + 11.0, |_| false));
        assert!(!store.check_sessions(T + 20.0, |_| false));
        assert!(store.has_running());
    }

    #[test]
    fn an_unseen_checkmark_goes_when_its_app_quits() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        store.handle(&claude("UserPromptSubmit", "b"), T);
        store.handle(&claude("Stop", "a"), T + 5.0);
        store.look(BROWSER, T + 5.0);

        // Some other app quitting changes nothing.
        store.host_quit(BROWSER.pid, T + 6.0);
        store.host_quit(0, T + 6.0);
        assert_eq!(numbers(&store), [Some(Done), Some(Working)]);

        // The terminal quitting takes the finished session's checkmark with it.
        store.host_quit(TERMINAL.pid, T + 7.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");

        // A session that outlives its terminal is seen from any terminal after that.
        store.handle(&Event { host: 0, ..claude("Stop", "b") }, T + 8.0);
        store.look(BROWSER, T + 8.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        store.look(OTHER_TERMINAL, T + 20.0);
        assert_eq!(store.describe(), "island: hidden");
    }

    #[test]
    fn a_claude_interrupt_is_read_from_the_transcript() {
        let path = std::env::temp_dir().join(format!("notch-island-test-{}.jsonl", std::process::id()));
        let path_text = path.to_str().unwrap().to_string();
        let append = |line: &str| {
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).unwrap();
            writeln!(file, "{line}").unwrap();
        };
        let interrupt = |text: &str| {
            format!(r#"{{"type":"user","isSidechain":false,"message":{{"role":"user","content":[{{"type":"text","text":"{text}"}}]}}}}"#)
        };
        let _ = std::fs::remove_file(&path);

        // An interrupt from an earlier turn is already in the file.
        append(&interrupt("[Request interrupted by user]"));
        let mut store = store();
        store.handle(&Event { transcript_path: Some(path_text.clone()), ..claude("UserPromptSubmit", "a") }, T);
        assert!(!store.check_sessions(T + 1.0, |_| true));

        // The marker quoted in tool output, in a subagent's record, or mid-sentence doesn't count.
        append(r#"{"type":"user","isSidechain":false,"message":{"role":"user","content":[{"type":"tool_result","content":"grep: [Request interrupted by user]"}]}}"#);
        append(&interrupt("[Request interrupted by user]").replace("\"isSidechain\":false", "\"isSidechain\":true"));
        append(&interrupt("the log said [Request interrupted by user]"));
        append(r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#);
        assert!(!store.check_sessions(T + 2.0, |_| true));

        // A half-written record is left for the next check.
        let record = interrupt("[Request interrupted by user for tool use]");
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&record.as_bytes()[..40]).unwrap();
        assert!(!store.check_sessions(T + 3.0, |_| true));
        append(&record[40..]);
        assert!(store.check_sessions(T + 4.0, |_| true));
        assert_eq!(store.describe(), "island: hidden");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_claude_turn_stopped_before_it_replied_is_read_from_its_status_file() {
        // Claude Code's folder: transcripts under projects/, a status file per process under sessions/.
        let folder = std::env::temp_dir().join(format!("notch-island-test-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("projects/some-project")).unwrap();
        std::fs::create_dir_all(folder.join("sessions")).unwrap();
        let transcript = folder.join("projects/some-project/abc.jsonl");
        std::fs::write(&transcript, "").unwrap();
        let status = |session: &str, status: &str, since: f64| {
            let record = format!(r#"{{"pid":4242,"sessionId":"{session}","kind":"interactive","status":"{status}","statusUpdatedAt":{}}}"#, since * 1000.0);
            std::fs::write(folder.join("sessions/4242.json"), record).unwrap();
        };
        let at = |name: &str, timestamp: f64| Event {
            pid: 4242,
            timestamp: Some(timestamp),
            transcript_path: Some(transcript.to_str().unwrap().to_string()),
            ..claude(name, "abc")
        };
        let mut store = store();

        // Idle since the last turn ended, as it still says for an instant after a prompt.
        status("abc", "idle", T - 100.0);
        store.handle(&at("UserPromptSubmit", T), T);
        assert!(!store.check_sessions(T + 5.0, |_| true));
        // Working, then waiting on a dialog.
        status("abc", "busy", T + 0.1);
        assert!(!store.check_sessions(T + 6.0, |_| true));
        status("abc", "waiting", T + 7.0);
        assert!(!store.check_sessions(T + 9.0, |_| true));

        // Escape: idle again, and no word that the turn finished. Only just
        // idle could still be a turn finishing, so that gets a moment.
        status("abc", "idle", T + 10.0);
        assert!(!store.check_sessions(T + 10.5, |_| true));
        assert!(store.check_sessions(T + 11.2, |_| true));
        assert_eq!(store.describe(), "island: hidden");
        // What the stopped turn left in flight doesn't bring it back.
        store.handle(&at("PostToolUse", T + 9.9), T + 11.3);
        assert_eq!(store.describe(), "island: hidden");

        // The next prompt does. A turn that finishes keeps its checkmark, idle or not.
        store.handle(&at("UserPromptSubmit", T + 20.0), T + 20.0);
        status("abc", "idle", T + 30.0);
        store.handle(&at("Stop", T + 30.0), T + 30.0);
        assert!(!store.check_sessions(T + 35.0, |_| true));
        assert_eq!(logos(&store), [Some(Done), None]);

        // Carrying on by itself after finishing starts a new turn, with the old idle behind it.
        store.handle(&at("PreToolUse", T + 40.0), T + 40.0);
        assert!(!store.check_sessions(T + 45.0, |_| true));
        assert!(store.has_running());

        // A status file for some other session says nothing about this one.
        status("another", "idle", T + 50.0);
        assert!(!store.check_sessions(T + 55.0, |_| true));
        // Nor does one that makes no sense.
        std::fs::write(folder.join("sessions/4242.json"), "{\"status\":").unwrap();
        assert!(!store.check_sessions(T + 56.0, |_| true));
        assert!(store.has_running());

        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A stand-in for the transcript Claude Code keeps of one session.
    struct Transcript(PathBuf);

    impl Transcript {
        fn new(test: &str) -> Transcript {
            let path = std::env::temp_dir().join(format!("notch-island-test-{test}-{}.jsonl", std::process::id()));
            std::fs::write(&path, "").unwrap();
            Transcript(path)
        }

        fn write(&self, text: &str) {
            std::fs::OpenOptions::new().append(true).open(&self.0).unwrap().write_all(text.as_bytes()).unwrap();
        }

        /// Adds the record of a prompt, as Claude Code 2.1.337 writes it.
        fn prompt(&self, prompt: &str, origin: &str) {
            self.write(&(prompt_record(prompt, origin) + "\n"));
        }

        /// An event of the turn that began with this prompt.
        fn event(&self, name: &str, prompt: &str) -> Event {
            Event {
                prompt_id: Some(prompt.into()),
                transcript_path: Some(self.0.to_str().unwrap().into()),
                ..claude(name, "a")
            }
        }
    }

    impl Drop for Transcript {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn prompt_record(prompt: &str, origin: &str) -> String {
        let origin = match origin {
            "typed" => r#""origin":{"kind":"human"},"promptSource":"typed","turnOrigin":"human""#,
            "task finished" => {
                r#""origin":{"kind":"task-notification","producer":"session-task","runId":"r1"},"promptSource":"system","turnOrigin":"task_notification""#
            }
            "check-in" => {
                r#""origin":{"kind":"task-notification"},"promptSource":"system","turnOrigin":"task_notification","queueOrigin":{"kind":"task-notification","source":"goal-checkin"}"#
            }
            "scheduled" => {
                r#""isMeta":true,"promptSource":"system","wakeupSource":"schedule_wakeup","scheduledTaskId":"c1","turnOrigin":"scheduled""#
            }
            other => panic!("no such origin: {other}"),
        };
        format!(
            r#"{{"parentUuid":"u0","isSidechain":false,"promptId":"{prompt}","type":"user","message":{{"role":"user","content":"hello"}},"uuid":"u1","timestamp":"2026-12-06T18:00:33.022Z","permissionMode":"auto",{origin},"turnPromptId":"{prompt}"}}"#
        )
    }

    /// Whether nothing is shown and nothing is waiting to be.
    fn quiet(store: &Store) -> bool {
        store.describe() == "island: hidden" && store.is_empty() && store.deadline().is_none()
    }

    #[test]
    fn a_prompt_waits_for_the_transcript_to_say_who_sent_it() {
        let transcript = Transcript::new("typed");
        let mut store = store();

        // Claude Code writes the prompt down a moment after its hook has run.
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        assert_eq!(store.describe(), "island: hidden");
        assert!(!store.is_empty());
        assert_eq!(store.deadline(), Some(T + ORIGIN_CHECK));
        store.tick(T + ORIGIN_CHECK);
        assert_eq!(store.describe(), "island: hidden");
        assert_eq!(store.deadline(), Some(T + ORIGIN_CHECK + ORIGIN_CHECK));

        // Half-written, it says nothing yet.
        let record = prompt_record("p1", "typed") + "\n";
        transcript.write(&record[..90]);
        store.tick(T + 2.0 * ORIGIN_CHECK);
        assert_eq!(store.describe(), "island: hidden");
        transcript.write(&record[90..]);
        store.tick(T + 3.0 * ORIGIN_CHECK);
        assert_eq!(logos(&store), [Some(Working), None]);
        assert_eq!(store.deadline(), None);

        store.handle(&transcript.event("Stop", "p1"), T + 5.0);
        assert_eq!(logos(&store), [Some(Done), None]);
    }

    #[test]
    fn a_prompt_the_app_was_slow_to_hear_of_is_still_found() {
        // The app is started by the prompt's own hook, so the transcript may
        // already name the sender by the time the app has the event. The hook
        // says how long the transcript was when it ran.
        let transcript = Transcript::new("slow");
        transcript.prompt("p0", "typed");
        let before = std::fs::metadata(&transcript.0).unwrap().len();
        transcript.prompt("p1", "typed");
        let mut store = store();
        store.handle(&Event { transcript_size: Some(before), ..transcript.event("UserPromptSubmit", "p1") }, T);
        store.tick(T + ORIGIN_CHECK);
        assert_eq!(logos(&store), [Some(Working), None]);

        // And a scheduled one is still hidden.
        let before = std::fs::metadata(&transcript.0).unwrap().len();
        transcript.prompt("p2", "scheduled");
        store.handle(&transcript.event("Stop", "p1"), T + 5.0);
        store.handle(&Event { transcript_size: Some(before), ..transcript.event("UserPromptSubmit", "p2") }, T + 60.0);
        store.tick(T + 60.0 + ORIGIN_CHECK);
        store.handle(&transcript.event("Stop", "p2"), T + 61.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        assert!(!store.has_running());

        // Without that (a hook from before this was added), it is found on the last look.
        let mut store = self::store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        store.tick(T + ORIGIN_CHECK);
        assert_eq!(store.describe(), "island: hidden");
        store.tick(T + ORIGIN_WAIT);
        assert_eq!(logos(&store), [Some(Working), None]);
    }

    #[test]
    fn a_prompt_shows_anyway_when_the_transcript_never_says() {
        let transcript = Transcript::new("unsaid");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        store.tick(T + ORIGIN_WAIT / 2.0);
        assert_eq!(store.describe(), "island: hidden");
        store.tick(T + ORIGIN_WAIT);
        assert_eq!(logos(&store), [Some(Working), None]);
        assert_eq!(store.deadline(), None);
        store.handle(&transcript.event("Stop", "p1"), T + 5.0);
        assert_eq!(logos(&store), [Some(Done), None]);

        // The turn getting on with its work doesn't wait for it either.
        store.handle(&transcript.event("UserPromptSubmit", "p2"), T + 10.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        store.handle(&transcript.event("PreToolUse", "p2"), T + 10.2);
        assert_eq!(logos(&store), [Some(Working), None]);

        // Nor is anything held back that can't be looked up: no transcript
        // at all, no prompt id (an older hook, the demo), or Codex.
        let mut store = self::store();
        let missing = Event { transcript_path: Some("/nonexistent/t.jsonl".into()), ..transcript.event("UserPromptSubmit", "p3") };
        store.handle(&missing, T);
        store.tick(T + ORIGIN_WAIT);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&Event { prompt_id: None, ..transcript.event("UserPromptSubmit", "p4") }, T);
        store.handle(&Event { kind: Some(Kind::Codex), ..transcript.event("UserPromptSubmit", "p5") }, T);
        assert_eq!(logos(&store), [Some(Working), Some(Working)]);
        assert_eq!(store.deadline(), None);
    }

    #[test]
    fn a_turn_claude_code_began_itself_is_never_shown() {
        for origin in ["scheduled", "check-in"] {
            let transcript = Transcript::new(origin);
            let mut store = store();
            store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
            transcript.prompt("p1", origin);
            store.tick(T + ORIGIN_CHECK);
            assert!(quiet(&store), "{origin}");

            let bash = Event { tool_name: Some("Bash".into()), ..transcript.event("PreToolUse", "p1") };
            for (after, event) in [(2.0, bash), (3.0, transcript.event("PostToolUse", "p1")), (9.0, transcript.event("Stop", "p1"))] {
                store.handle(&event, T + after);
                assert!(quiet(&store), "{origin}, {}", event.name);
            }
            assert!(!store.check_sessions(T + 10.0, |_| true));

            // The next turn that somebody asked for shows as ever.
            store.handle(&transcript.event("UserPromptSubmit", "p2"), T + 20.0);
            transcript.prompt("p2", "typed");
            store.tick(T + 20.0 + ORIGIN_CHECK);
            assert_eq!(logos(&store), [Some(Working), None], "{origin}");
        }
    }

    #[test]
    fn a_turn_that_follows_up_a_background_task_is_shown() {
        let transcript = Transcript::new("task");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        transcript.prompt("p1", "task finished");
        store.tick(T + ORIGIN_CHECK);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&transcript.event("Stop", "p1"), T + 4.0);
        assert_eq!(logos(&store), [Some(Done), None]);
    }

    #[test]
    fn a_hidden_turn_leaves_an_unseen_checkmark_alone() {
        let transcript = Transcript::new("unseen");
        let mut store = store();
        store.look(BROWSER, T);
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        transcript.prompt("p1", "typed");
        store.tick(T + ORIGIN_CHECK);
        store.handle(&transcript.event("Stop", "p1"), T + 5.0);
        assert_eq!(logos(&store), [Some(Done), None]);

        // An hour on, a check-in comes and goes. The checkmark is still for the turn before.
        store.handle(&transcript.event("UserPromptSubmit", "p2"), T + 3600.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        transcript.prompt("p2", "check-in");
        store.tick(T + 3600.0 + ORIGIN_CHECK);
        store.handle(&transcript.event("PostToolUse", "p2"), T + 3605.0);
        store.handle(&transcript.event("Stop", "p2"), T + 3610.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        assert!(!store.has_running());

        store.look(TERMINAL, T + 7000.0);
        store.tick(T + 7000.0 + DONE_HOLD);
        assert!(quiet(&store));
    }

    #[test]
    fn a_hidden_turn_shows_once_it_needs_the_user() {
        let transcript = Transcript::new("asks");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        transcript.prompt("p1", "scheduled");
        store.tick(T + ORIGIN_CHECK);
        store.handle(&transcript.event("PostToolUse", "p1"), T + 2.0);
        assert!(quiet(&store));

        store.handle(&transcript.event("PermissionRequest", "p1"), T + 3.0);
        assert_eq!(logos(&store), [Some(Waiting), None]);
        store.handle(&transcript.event("PostToolUse", "p1"), T + 8.0);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&transcript.event("Stop", "p1"), T + 9.0);
        assert_eq!(logos(&store), [Some(Done), None]);
    }

    #[test]
    fn a_turn_under_way_when_the_app_starts_is_looked_up() {
        let transcript = Transcript::new("midway");
        transcript.prompt("p0", "typed");
        transcript.prompt("p1", "scheduled");
        // Tool results carry the prompt's id too, and say nothing of who sent it.
        transcript.write("{\"promptId\":\"p1\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"content\":\"ok\"}]}}\n");

        let mut store = store();
        store.handle(&transcript.event("PostToolUse", "p1"), T);
        store.handle(&transcript.event("Stop", "p1"), T + 1.0);
        assert!(quiet(&store));

        // One that somebody asked for still earns its checkmark.
        let mut store = self::store();
        store.handle(&transcript.event("PostToolUse", "p0"), T);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.handle(&transcript.event("Stop", "p0"), T + 1.0);
        assert_eq!(logos(&store), [Some(Done), None]);
    }

    #[test]
    fn a_turn_shown_before_its_origin_was_known_is_taken_back() {
        let transcript = Transcript::new("late");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        store.tick(T + ORIGIN_WAIT);
        assert_eq!(logos(&store), [Some(Working), None]);

        transcript.prompt("p1", "scheduled");
        store.handle(&transcript.event("PreToolUse", "p1"), T + 3.0);
        assert_eq!(store.describe(), "island: hidden");
        store.handle(&transcript.event("Stop", "p1"), T + 4.0);
        assert!(quiet(&store));
    }

    #[test]
    fn a_turn_left_running_gives_way_to_one_claude_code_began() {
        let transcript = Transcript::new("stale");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);
        transcript.prompt("p1", "typed");
        store.tick(T + ORIGIN_CHECK);
        assert_eq!(logos(&store), [Some(Working), None]);

        // No word that it finished, yet here is the next turn.
        store.handle(&transcript.event("UserPromptSubmit", "p2"), T + 600.0);
        transcript.prompt("p2", "scheduled");
        store.tick(T + 600.0 + ORIGIN_CHECK);
        assert!(quiet(&store));
    }

    #[test]
    fn only_the_turn_itself_settles_a_held_prompt() {
        let transcript = Transcript::new("held");
        let mut store = store();
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T);

        // A background subagent still at work, and a notification, say
        // nothing about who sent the prompt.
        store.handle(&Event { from_subagent: true, ..transcript.event("PostToolUse", "p1") }, T + 0.01);
        store.handle(&transcript.event("Notification", "p1"), T + 0.02);
        assert_eq!(store.describe(), "island: hidden");
        assert!(store.deadline().is_some());

        // The session closing means the prompt came to nothing.
        store.handle(&transcript.event("SessionEnd", "p1"), T + 0.03);
        assert!(quiet(&store));
    }

    #[test]
    fn compacting_shows_nothing() {
        let transcript = Transcript::new("compact");
        let compact = |store: &mut Store, at: f64| {
            for (name, from_subagent) in [("PreCompact", false), ("SubagentStop", true), ("SessionStart", false), ("PostCompact", false)] {
                store.handle(&Event { from_subagent, ..transcript.event(name, "p9") }, at);
            }
        };
        let mut store = store();

        // In a session that isn't listed.
        compact(&mut store, T);
        assert!(quiet(&store));

        // Part-way through a turn, and after it.
        store.handle(&transcript.event("UserPromptSubmit", "p1"), T + 1.0);
        transcript.prompt("p1", "typed");
        store.tick(T + 1.0 + ORIGIN_CHECK);
        compact(&mut store, T + 2.0);
        assert_eq!(logos(&store), [Some(Working), None]);
        store.look(BROWSER, T + 3.0);
        store.handle(&transcript.event("Stop", "p1"), T + 3.0);
        compact(&mut store, T + 3300.0);
        assert_eq!(logos(&store), [Some(Done), None]);
        assert_eq!(store.deadline(), None);
    }

    #[test]
    fn who_sent_a_prompt_is_read_from_its_own_record() {
        let transcript = Transcript::new("origin");
        let path = transcript.0.to_str().unwrap().to_string();
        let origin = |prompt: &str, from: Option<u64>| turn_origin(&path, prompt, from);
        assert_eq!(turn_origin("/nonexistent/t.jsonl", "p1", None), None);
        assert_eq!(origin("p1", None), None);

        transcript.prompt("p1", "typed");
        let after_first = std::fs::metadata(&transcript.0).unwrap().len();
        transcript.prompt("p2", "task finished");
        transcript.prompt("p3", "check-in");
        transcript.prompt("p4", "scheduled");
        assert_eq!(origin("p1", None).as_deref(), Some("human"));
        assert_eq!(origin("p2", None).as_deref(), Some("task_notification"));
        assert_eq!(origin("p3", None).as_deref(), Some("goal-checkin"));
        assert_eq!(origin("p4", None).as_deref(), Some("scheduled"));
        assert_eq!(origin("p5", None), None);

        // Only what was written after a prompt arrived is read at first.
        assert_eq!(origin("p1", Some(after_first)), None);
        assert_eq!(origin("p2", Some(after_first)).as_deref(), Some("task_notification"));
        assert_eq!(origin("p2", Some(u64::MAX)), None);

        // A record quoted in a tool's output, or by an assistant, isn't the prompt's.
        let quoted = prompt_record("p6", "scheduled").replace('"', "\\\"");
        transcript.write(&format!("{{\"promptId\":\"p7\",\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"content\":\"{quoted}\"}}]}}}}\n"));
        transcript.write(&(prompt_record("p8", "scheduled").replace("\"type\":\"user\"", "\"type\":\"assistant\"") + "\n"));
        assert_eq!(origin("p6", None), None);
        assert_eq!(origin("p7", None), None);
        assert_eq!(origin("p8", None), None);
    }

    #[test]
    fn parses_what_the_hook_sends() {
        let event = Event::parse(
            br#"{"source":"codex","event":"PreToolUse","ts":1796465599.25,"pid":38240,"session_id":"s-1","transcript_path":"/tmp/t.jsonl","tool_name":"Bash","agent_id":"a1"}"#,
        )
        .unwrap();
        assert_eq!(event.kind, Some(Kind::Codex));
        assert_eq!(event.name, "PreToolUse");
        assert_eq!(event.session, "s-1");
        assert_eq!(event.timestamp, Some(1796465599.25));
        assert_eq!(event.pid, 38240);
        assert_eq!(event.host, 0);
        assert_eq!(event.transcript_path.as_deref(), Some("/tmp/t.jsonl"));
        assert_eq!(event.tool_name.as_deref(), Some("Bash"));
        assert!(event.from_subagent);
        assert_eq!(event.prompt_id, None);
        let prompt =
            Event::parse(br#"{"source":"claude","event":"UserPromptSubmit","prompt_id":"35c8393c","transcript_size":12800000}"#)
                .unwrap();
        assert_eq!(prompt.prompt_id.as_deref(), Some("35c8393c"));
        assert_eq!(prompt.transcript_size, Some(12_800_000));

        assert!(Event::parse(br#"{"source":"claude","event":"Stop","background":true}"#).unwrap().background);
        assert!(!Event::parse(br#"{"source":"claude","event":"Stop","background":false}"#).unwrap().background);
        assert_eq!(Event::parse(br#"{"source":"claude","event":"Stop"}"#).unwrap().session, "default");
        assert!(Event::parse(br#"{"source":"other","event":"Stop"}"#).is_none());
        assert!(Event::parse(br#"{"source":"claude"}"#).is_none());
        assert!(Event::parse(b"").is_none());
    }

    /// The Claude app, which project chats are in.
    const CLAUDE_APP: Front = Front { pid: 600, terminal: true, present: true };

    fn project(store: &mut Store, phase: Phase, amends: bool, now: f64) {
        let (project, session) = ("x".into(), "p".into());
        let change = Change { project, session, phase, at: now, amends, heard_at: now, followed: true };
        store.handle_project(&change, CLAUDE_APP.pid, now);
    }

    #[test]
    fn a_project_chat_runs_to_its_checkmark_and_clears_in_the_claude_app() {
        let mut store = store();
        project(&mut store, Phase::Working, false, T);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        project(&mut store, Phase::Done, false, T + 5.0);
        store.look(TERMINAL, T + 5.0);
        store.tick(T + 500.0);
        assert_eq!(store.describe(), "island: claude done, 0 active");
        store.look(CLAUDE_APP, T + 600.0);
        assert_eq!(store.describe(), "island: hidden");
        // The verdict on a turn whose mark has gone doesn't bring it back.
        project(&mut store, Phase::NeedsReply, true, T + 610.0);
        assert!(store.is_empty());
    }

    #[test]
    fn a_project_chat_that_needs_a_reply_stays_amber_until_seen() {
        let mut store = store();
        project(&mut store, Phase::Working, false, T);
        project(&mut store, Phase::Done, false, T + 5.0);
        project(&mut store, Phase::NeedsReply, true, T + 50.0);
        assert_eq!(store.describe(), "island: claude waiting, 0 active");
        // Nothing is running, so nothing needs checking on.
        assert!(!store.has_running());
        store.check_sessions(T + 9000.0, |_| false);
        assert_eq!(logos(&store), [Some(Waiting), None]);
        store.look(CLAUDE_APP, T + 9000.0);
        assert!(store.is_empty());
    }

    #[test]
    fn a_project_chat_shows_beside_a_local_session() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        project(&mut store, Phase::Working, false, T);
        assert_eq!(numbers(&store), [Some(Working), Some(Working)]);
        project(&mut store, Phase::NeedsReply, false, T + 1.0);
        store.tick(T + 1.0 + HANDOVER);
        assert_eq!(numbers(&store), [Some(Working), Some(Waiting)]);
        // The next turn takes the amber off again.
        project(&mut store, Phase::Working, false, T + 20.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Working)]);
    }

    #[test]
    fn a_project_chat_does_not_stay_working_on_old_news() {
        let mut store = store();
        let (project_id, session) = ("x".into(), "p".into());
        let stale =
            Change { project: project_id, session, phase: Phase::Working, at: T, amends: false, heard_at: T, followed: true };
        store.handle_project(&stale, CLAUDE_APP.pid, T + 3600.0);
        assert!(store.is_empty());

        project(&mut store, Phase::Working, false, T);
        assert!(!store.check_sessions(T + REPORT_EXPIRES - 1.0, |_| false));
        project(&mut store, Phase::Working, false, T + 300.0);
        assert!(!store.check_sessions(T + REPORT_EXPIRES + 1.0, |_| false));
        // Saving the same old news again doesn't keep it going.
        store.handle_project(&Change { heard_at: T + 300.0, ..stale.clone() }, CLAUDE_APP.pid, T + 800.0);
        assert!(store.check_sessions(T + 301.0 + REPORT_EXPIRES, |_| false));
        assert!(store.is_empty());

        // One whose end won't be heard of isn't left up for long.
        store.handle_project(&Change { followed: false, ..stale }, CLAUDE_APP.pid, T);
        assert!(store.has_running());
        assert!(store.check_sessions(T + 1.0 + UNFOLLOWED_EXPIRES, |_| false));
    }

    /// News of one part of a project, as it happens.
    fn part(store: &mut Store, project: &str, session: &str, phase: Phase, now: f64) {
        let (project, session) = (project.into(), session.into());
        let change = Change { project, session, phase, at: now, amends: false, heard_at: now, followed: true };
        store.handle_project(&change, CLAUDE_APP.pid, now);
    }

    /// Claude Code's folder, with the status files of running sessions.
    struct Sessions(PathBuf);

    impl Sessions {
        fn new(name: &str) -> Sessions {
            let folder = std::env::temp_dir().join(format!("notch-store-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("sessions")).unwrap();
            Sessions(folder)
        }

        /// An event from a session with this pid, which claude.ai calls `bridge`.
        fn event(&self, name: &str, session: &str, pid: i32, bridge: Option<&str>) -> Event {
            let bridge = bridge.map_or(String::new(), |bridge| format!(r#","bridgeSessionId":"{bridge}""#));
            let status = format!(r#"{{"pid":{pid},"sessionId":"{session}","status":"busy"{bridge}}}"#);
            std::fs::write(self.0.join(format!("sessions/{pid}.json")), status).unwrap();
            let transcript = self.0.join(format!("projects/x/{session}.jsonl")).to_string_lossy().into_owned();
            Event { pid, transcript_path: Some(transcript), ..claude(name, session) }
        }
    }

    impl Drop for Sessions {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_project_counts_as_one_session_with_all_its_parts() {
        let sessions = Sessions::new("one");
        let mut store = store();
        let linked = |name: &str| sessions.event(name, "local", 31, Some("session_mac"));
        let island = "island: claude working, 1 active";
        part(&mut store, "x", "main", Phase::Working, T);
        part(&mut store, "x", "one", Phase::Working, T + 1.0);
        part(&mut store, "x", "two", Phase::Working, T + 2.0);
        assert_eq!(store.describe(), island);
        store.link("x", &["cse_mac".into()], CLAUDE_APP.pid, T + 2.0);
        store.handle(&linked("UserPromptSubmit"), T + 3.0);
        assert_eq!(store.sessions.len(), 4);
        assert_eq!(store.describe(), island);

        // Parts finishing one by one, well or not, show nothing yet.
        part(&mut store, "x", "main", Phase::NeedsReply, T + 10.0);
        part(&mut store, "x", "one", Phase::Failed, T + 20.0);
        store.tick(T + 30.0);
        assert_eq!(store.describe(), island);
        store.handle(&Event { timestamp: Some(T + 40.0), ..linked("Stop") }, T + 40.0);
        store.look(CLAUDE_APP, T + 41.0);
        store.tick(T + 100.0);
        assert_eq!(store.describe(), island);

        // The last one does, with one mark, and being seen clears it all.
        part(&mut store, "x", "two", Phase::Done, T + 110.0);
        store.look(BROWSER, T + 110.0);
        store.tick(T + 110.0 + HANDOVER);
        assert_eq!(store.describe(), "island: claude done, 0 active");
        store.look(TERMINAL, T + 200.0);
        assert_eq!(store.describe(), "island: claude done, 0 active");
        store.look(CLAUDE_APP, T + 201.0);
        assert!(store.is_empty());
    }

    #[test]
    fn a_project_asks_at_once_only_when_a_part_has_stopped() {
        let sessions = Sessions::new("asks");
        let mut store = store();
        let linked = |name: &str| sessions.event(name, "local", 32, Some("session_mac"));
        store.link("x", &["mac".into()], CLAUDE_APP.pid, T);
        part(&mut store, "x", "main", Phase::Working, T);
        part(&mut store, "x", "one", Phase::Asking, T + 1.0);
        assert_eq!(store.describe(), "island: claude waiting, 1 active");
        part(&mut store, "x", "one", Phase::Working, T + 2.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        store.handle(&linked("UserPromptSubmit"), T + 3.0);
        store.handle(&linked("PermissionRequest"), T + 4.0);
        assert_eq!(store.describe(), "island: claude waiting, 1 active");
    }

    #[test]
    fn a_project_ends_the_way_its_last_part_did() {
        for (last, mark) in [(Phase::Done, "done"), (Phase::NeedsReply, "waiting"), (Phase::Failed, "failed")] {
            let mut store = store();
            part(&mut store, "x", "one", Phase::Working, T);
            part(&mut store, "x", "main", last, T + 9.0);
            // Saved together, in no particular order.
            let earlier = Change {
                project: "x".into(),
                session: "one".into(),
                phase: if last == Phase::Done { Phase::NeedsReply } else { Phase::Done },
                at: T + 5.0,
                amends: false,
                heard_at: T + 9.0,
                followed: true,
            };
            store.handle_project(&earlier, CLAUDE_APP.pid, T + 9.0);
            store.tick(T + 9.0 + HANDOVER);
            assert_eq!(store.describe(), format!("island: claude {mark}, 0 active"));
        }
    }

    #[test]
    fn a_project_passing_from_part_to_part_does_not_flash_a_checkmark() {
        let sessions = Sessions::new("between");
        let working = "island: claude working, 1 active";
        let mut store = store();
        store.link("x", &["mac".into()], CLAUDE_APP.pid, T);
        part(&mut store, "x", "main", Phase::Working, T);
        part(&mut store, "x", "main", Phase::Done, T + 10.0);
        assert_eq!(store.describe(), working);
        assert_eq!(store.deadline(), Some(T + 10.0 + HANDOVER));
        part(&mut store, "x", "one", Phase::Working, T + 12.0);
        store.tick(T + 10.0 + HANDOVER);
        assert_eq!(store.describe(), working);

        // A session on this Mac takes longer to be picked up from.
        let local = |name: &str, at: f64| Event { timestamp: Some(at), ..sessions.event(name, "local", 33, Some("session_mac")) };
        store.handle(&local("UserPromptSubmit", T + 13.0), T + 13.0);
        part(&mut store, "x", "one", Phase::Done, T + 14.0);
        store.handle(&local("Stop", T + 30.0), T + 30.0);
        store.tick(T + 30.0 + REPORT_HANDOVER - 1.0);
        assert_eq!(store.describe(), working);
        // With nobody picking up, it is over, and someone watching sees it.
        store.tick(T + 30.0 + REPORT_HANDOVER);
        store.look(CLAUDE_APP, T + 30.0 + REPORT_HANDOVER);
        assert_eq!(store.describe(), "island: claude done, 0 active");
        store.tick(T + 30.0 + REPORT_HANDOVER + DONE_HOLD);
        assert!(store.is_empty());

        // What ended a while before it was saved needs no more waiting.
        part(&mut store, "x", "main", Phase::Working, T + 200.0);
        let late = Change {
            project: "x".into(),
            session: "main".into(),
            phase: Phase::Done,
            at: T + 210.0,
            amends: false,
            heard_at: T + 240.0,
            followed: true,
        };
        store.handle_project(&late, CLAUDE_APP.pid, T + 240.0);
        assert_eq!(store.describe(), "island: claude done, 0 active");
    }

    #[test]
    fn a_stale_part_does_not_hold_its_project_open() {
        let mut store = store();
        part(&mut store, "x", "one", Phase::Working, T);
        part(&mut store, "x", "main", Phase::Working, T + 1.0);
        part(&mut store, "x", "main", Phase::Done, T + 100.0);
        store.check_sessions(T + REPORT_EXPIRES - 1.0, |_| true);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        store.check_sessions(T + REPORT_EXPIRES + 1.0, |_| true);
        assert_eq!(store.describe(), "island: claude done, 0 active");
    }

    #[test]
    fn other_sessions_and_other_projects_stay_separate() {
        let sessions = Sessions::new("apart");
        let mut store = store();
        part(&mut store, "x", "main", Phase::Working, T);
        part(&mut store, "x", "one", Phase::Working, T);
        // One session nobody can follow from claude.ai, one that isn't any
        // project's, and one not known to be the project's yet.
        store.handle(&sessions.event("UserPromptSubmit", "plain", 34, None), T + 1.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Working)]);
        store.handle(&sessions.event("UserPromptSubmit", "followed", 35, Some("session_own")), T + 2.0);
        store.handle(&sessions.event("UserPromptSubmit", "late", 36, Some("session_mac")), T + 3.0);
        assert_eq!(numbers(&store).len(), 4);
        // The Claude app saves which it is, and it takes the project's number.
        assert!(store.link("x", &["mac".into()], CLAUDE_APP.pid, T + 4.0));
        assert!(!store.link("x", &["mac".into()], CLAUDE_APP.pid, T + 5.0));
        assert_eq!(numbers(&store), [Some(Working), Some(Working), Some(Working)]);

        part(&mut store, "y", "chat", Phase::Working, T + 6.0);
        assert_eq!(numbers(&store).len(), 4);
        part(&mut store, "y", "chat", Phase::NeedsReply, T + 7.0);
        store.tick(T + 7.0 + HANDOVER);
        assert_eq!(numbers(&store), [Some(Working), Some(Working), Some(Working), Some(Waiting)]);
    }

    /// What happened on 2 January 2027: the main chat started a thread that
    /// ran on this Mac, finished, and left "1 done, 2 working" in the notch.
    #[test]
    fn a_session_not_yet_known_to_be_the_projects_gets_no_number() {
        let sessions = Sessions::new("unlinked");
        let mac = |name: &str, at: f64| Event {
            timestamp: Some(at),
            host: CLAUDE_APP.pid,
            ..sessions.event(name, "game", 41, Some("session_game"))
        };
        let working = "island: claude working, 1 active";
        let mut store = store();
        part(&mut store, "x", "main", Phase::Working, T);
        store.handle(&mac("UserPromptSubmit", T + 18.0), T + 18.0);
        assert_eq!(store.describe(), working);
        part(&mut store, "x", "main", Phase::Done, T + 38.0);
        store.look(CLAUDE_APP, T + 42.0);
        store.tick(T + 400.0);
        assert_eq!(store.describe(), working);
        // A second one, while the first goes on.
        part(&mut store, "x", "main", Phase::Working, T + 486.0);
        let second = Event { host: CLAUDE_APP.pid, ..sessions.event("UserPromptSubmit", "notch", 42, Some("session_notch")) };
        store.handle(&Event { timestamp: Some(T + 507.0), ..second }, T + 507.0);
        assert_eq!(store.describe(), working);
        // The link, when it comes, changes nothing.
        assert!(!store.link("x", &["game".into(), "notch".into()], CLAUDE_APP.pid, T + 547.0));
        assert_eq!(store.describe(), working);
    }

    #[test]
    fn a_session_counted_with_the_wrong_project_moves_to_its_own() {
        let sessions = Sessions::new("moves");
        let mut store = store();
        part(&mut store, "x", "main", Phase::Working, T);
        let mac = Event { host: CLAUDE_APP.pid, ..sessions.event("UserPromptSubmit", "local", 43, Some("session_mac")) };
        store.handle(&mac, T + 1.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        assert!(store.link("y", &["mac".into()], CLAUDE_APP.pid, T + 30.0));
        assert_eq!(numbers(&store), [Some(Working), Some(Working)]);
        // Once known, it stays put, and its project's chats join it.
        part(&mut store, "y", "main", Phase::Working, T + 31.0);
        part(&mut store, "x", "main", Phase::Working, T + 32.0);
        assert_eq!(numbers(&store), [Some(Working), Some(Working)]);
    }

    #[test]
    fn a_session_is_counted_with_a_project_that_shows_or_is_named_later() {
        let sessions = Sessions::new("later");
        let mut store = store();
        // It started before the project showed.
        store.handle(&Event { host: CLAUDE_APP.pid, ..sessions.event("UserPromptSubmit", "a", 44, Some("session_a")) }, T);
        part(&mut store, "x", "main", Phase::Working, T + 1.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        // Claude Code noted what claude.ai calls it only after it started.
        let unnamed = Event { host: CLAUDE_APP.pid, ..sessions.event("UserPromptSubmit", "b", 45, None) };
        store.handle(&unnamed, T + 2.0);
        assert_eq!(numbers(&store).len(), 2);
        sessions.event("UserPromptSubmit", "b", 45, Some("session_b"));
        store.check_sessions(T + 3.0, |_| true);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        // One in a terminal keeps its own number, even if claude.ai can follow it.
        let terminal = Event { host: TERMINAL.pid, ..sessions.event("UserPromptSubmit", "c", 46, Some("session_c")) };
        store.handle(&terminal, T + 4.0);
        store.check_sessions(T + 5.0, |_| true);
        assert_eq!(numbers(&store).len(), 2);
    }

    #[test]
    fn a_project_is_not_done_while_background_work_goes_on() {
        let sessions = Sessions::new("background");
        let working = "island: claude working, 1 active";
        let mac = |name: &str, at: f64| Event {
            timestamp: Some(at),
            ..sessions.event(name, "local", 47, Some("session_mac"))
        };
        let mut store = store();
        store.link("x", &["mac".into()], CLAUDE_APP.pid, T);
        store.handle(&mac("UserPromptSubmit", T), T);
        store.handle(&Event { background: true, ..mac("Stop", T + 10.0) }, T + 10.0);
        store.tick(T + 10.0 + REPORT_HANDOVER);
        store.check_sessions(T + 600.0, |_| true);
        assert_eq!(store.describe(), working);
        // A subagent at work is news of it.
        store.handle(&Event { from_subagent: true, ..mac("PostToolUse", T + 800.0) }, T + 800.0);
        store.check_sessions(T + 10.0 + REPORT_EXPIRES + 1.0, |_| true);
        assert_eq!(store.describe(), working);
        // The turn that follows it up ends with nothing left to do.
        store.handle(&mac("UserPromptSubmit", T + 1000.0), T + 1000.0);
        store.handle(&mac("Stop", T + 1010.0), T + 1010.0);
        store.tick(T + 1010.0 + REPORT_HANDOVER);
        assert_eq!(store.describe(), "island: claude done, 0 active");

        // Without news, or a process, it isn't waited for for ever.
        store.handle(&mac("UserPromptSubmit", T + 2000.0), T + 2000.0);
        store.handle(&Event { background: true, ..mac("Stop", T + 2010.0) }, T + 2010.0);
        store.check_sessions(T + 2011.0 + REPORT_EXPIRES, |_| true);
        assert_eq!(store.describe(), "island: claude done, 0 active");
    }

    #[test]
    fn project_chats_go_when_the_claude_app_does() {
        let mut store = store();
        store.handle(&claude("UserPromptSubmit", "a"), T);
        project(&mut store, Phase::Working, false, T);
        store.host_quit(CLAUDE_APP.pid, T + 1.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");
        project(&mut store, Phase::Done, false, T + 2.0);
        store.forget_projects(T + 3.0);
        assert_eq!(store.describe(), "island: claude working, 1 active");
    }
}
