//! notch-hook — forwards an agent lifecycle hook to the Notch Island app.
//!
//! Claude Code and Codex run this as `notch-hook <claude|codex>` with the
//! hook's JSON on stdin. It must never disturb the agent, so it prints nothing
//! (stdout from some hooks is injected into the model's context), always exits
//! 0, and gives up immediately when the app isn't running.

use notch_island::json::{quote, Json};
use notch_island::paths;
use notch_island::process::Process;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The only fields that leave this process, besides the event's name. Prompts,
/// tool input and tool output are never forwarded: of a prompt, only the id
/// Claude Code gave it.
const FORWARDED: [&str; 6] =
    ["session_id", "transcript_path", "tool_name", "notification_type", "agent_id", "prompt_id"];

fn main() {
    let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64());
    let source = std::env::args().nth(1).unwrap_or_else(|| "claude".into());

    let mut input = Vec::new();
    if std::io::stdin().lock().read_to_end(&mut input).is_err() {
        return;
    }

    let mut event = None;
    let mut transcript = None;
    let mut fields = String::new();
    for (key, value) in Json::new(&input).members() {
        if key == "hook_event_name" {
            event = value.as_string();
        } else if key == "background_tasks" {
            // Only whether there are any.
            fields += &format!(",\"background\":{}", value.first().is_some());
        } else if FORWARDED.contains(&key.as_str()) {
            if let Some(text) = value.as_string() {
                fields += &format!(",{}:{}", quote(&key), quote(&text));
                if key == "transcript_path" {
                    transcript = Some(text);
                }
            }
        }
    }
    let Some(event) = event else { return };
    // Claude Code notes who sent a prompt in the transcript once this hook
    // has run. Saying how long the transcript is now (nothing, for a new
    // session's first prompt) tells the app where to look for that, however
    // long the app takes to start.
    if let Some(path) = transcript.filter(|_| event == "UserPromptSubmit") {
        let size = std::fs::metadata(path).map_or(0, |file| file.len());
        fields += &format!(",\"transcript_size\":{size}");
    }

    let message = format!(
        "{{\"source\":{},\"event\":{},\"ts\":{},\"pid\":{}{}}}",
        quote(&source),
        quote(&event),
        started,
        agent_pid(),
        fields
    );

    // Connecting fails straight away when the app isn't running.
    if let Ok(mut stream) = UnixStream::connect(paths::socket()) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = stream.write_all(message.as_bytes());
    }
}

/// The agent process that ran this hook: the nearest ancestor that isn't a
/// shell. The app uses it to notice a session whose process has gone away, and
/// to find the terminal the session is running in. Returns 0 if it can't tell.
fn agent_pid() -> i32 {
    extern "C" {
        fn getppid() -> i32;
    }
    const SHELLS: [&[u8]; 6] = [b"sh", b"bash", b"zsh", b"dash", b"fish", b"env"];

    let mut pid = unsafe { getppid() };
    for _ in 0..6 {
        if pid <= 1 {
            break;
        }
        let Some(process) = Process::lookup(pid) else { break };
        let name = process.name();
        let name = name.strip_prefix(b"-").unwrap_or(name); // login shells: "-zsh"
        if !SHELLS.contains(&name) {
            return pid;
        }
        pid = process.parent;
    }
    0
}
