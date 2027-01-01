//! Watches what the Claude app saves about its project chats, for as long as
//! that app is open. The system says when the files change; nothing polls.

use crate::ffi::{when_changed, Watch};
use crate::log;
use notch_island::projects::{self, Change, Follower, Project, Saves, Tracker, Unreadable};
use std::fs::File;

/// How many reads in a row can come to nothing but unreadable saves before
/// the format is taken to have changed for good. The Claude app saves about
/// once a minute.
const MAX_FAILURES: u32 = 5;

pub struct ClaudeApp {
    pub pid: i32,
    follower: Follower,
    tracker: Tracker,
    changed: fn(),
    /// The database's folder, where a new log turns up now and then.
    _folder: Watch,
    log: Option<Watch>,
    /// Unreadable saves since the last readable one.
    failures: u32,
    warned: bool,
}

impl ClaudeApp {
    /// Starts calling `changed` when there is something to [`read`](Self::read).
    /// `None` if the app has never had a project open, or can't be followed.
    pub fn follow(pid: i32, now: f64, changed: fn()) -> Option<ClaudeApp> {
        let path = projects::database()?;
        let folder = when_changed(&File::open(&path).ok()?, changed)?;
        let (follower, tracker) = (Follower::new(path), Tracker::new(now));
        Some(ClaudeApp { pid, follower, tracker, changed, _folder: folder, log: None, failures: 0, warned: false })
    }

    /// The projects saved since the last call, each with what has changed in
    /// it. `Unreadable` once there is no point in going on.
    pub fn read(&mut self) -> Result<Vec<(Project, Vec<Change>)>, Unreadable> {
        let mut saves = self.follower.read();
        while self.follower.advance() {
            self.log = self.follower.log().and_then(|log| when_changed(log, self.changed));
            let Saves { projects, unreadable } = self.follower.read();
            saves.projects.extend(projects);
            saves.unreadable |= unreadable;
        }
        if saves.unreadable && !self.warned {
            self.warned = true;
            log::write("couldn't read something the Claude app saved; carrying on with the next save");
        }
        if !saves.projects.is_empty() {
            self.failures = 0;
        } else if saves.unreadable {
            self.failures += 1;
            if self.failures >= MAX_FAILURES {
                return Err(Unreadable);
            }
        }
        let changes: Vec<_> = saves.projects.iter().map(|project| self.tracker.update(project)).collect();
        Ok(saves.projects.into_iter().zip(changes).collect())
    }
}
