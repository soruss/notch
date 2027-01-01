//! Watches what the Claude app saves about its project chats, for as long as
//! that app is open. The system says when the files change; nothing polls.

use crate::ffi::{when_changed, Watch};
use notch_island::projects::{self, Change, Follower, Tracker, Unreadable};
use std::fs::File;

pub struct ClaudeApp {
    pub pid: i32,
    follower: Follower,
    tracker: Tracker,
    changed: fn(),
    /// The database's folder, where a new log turns up now and then.
    _folder: Watch,
    log: Option<Watch>,
}

impl ClaudeApp {
    /// Starts calling `changed` when there is something to [`read`](Self::read).
    /// `None` if the app has never had a project open, or can't be followed.
    pub fn follow(pid: i32, now: f64, changed: fn()) -> Option<ClaudeApp> {
        let path = projects::database()?;
        let folder = when_changed(&File::open(&path).ok()?, changed)?;
        let (follower, tracker) = (Follower::new(path), Tracker::new(now));
        Some(ClaudeApp { pid, follower, tracker, changed, _folder: folder, log: None })
    }

    /// What has changed since the last call.
    pub fn read(&mut self) -> Result<Vec<Change>, Unreadable> {
        let mut saves = self.follower.read()?;
        while self.follower.advance() {
            self.log = self.follower.log().and_then(|log| when_changed(log, self.changed));
            saves.extend(self.follower.read()?);
        }
        Ok(saves.iter().flat_map(|project| self.tracker.update(project)).collect())
    }
}
