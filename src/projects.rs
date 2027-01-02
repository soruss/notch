//! What the Claude app knows about its project chats.
//!
//! A project's main chat and its threads run in the cloud, where no hook can
//! reach this Mac. But the Claude app keeps a copy of each project it has open
//! in its browser database (Chromium's IndexedDB, a LevelDB folder), and that
//! copy says which sessions are working. This reads it: only ever reads, and
//! keeps nothing but session ids, statuses and times.
//!
//! None of it is a documented interface. A save that isn't as expected is
//! passed over and counted, so that the app can go on without project chats
//! if that keeps happening.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

type Result<T> = std::result::Result<T, Unreadable>;

// What a saved project says

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Working,
    /// Stopped part-way through a turn for the user's permission.
    Asking,
    /// The turn is over and the reply needs something from the user.
    NeedsReply,
    Done,
    Failed,
}

impl Phase {
    pub fn running(self) -> bool {
        matches!(self, Phase::Working | Phase::Asking)
    }
}

/// One session of a project, as last saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub id: String,
    session_status: String,
    worker_status: String,
    bucket: String,
    environment: String,
    updated_at: f64,
    /// When it last said something in the project.
    posted_at: f64,
    /// The latest time at which the app had this from claude.ai. It goes on
    /// saving what it last heard, so a save alone doesn't make it current.
    heard_at: f64,
    /// Whether it works in a thread. The one that doesn't is the main chat.
    in_thread: bool,
}

impl Session {
    fn phase(&self) -> Option<Phase> {
        // The worker's own status changes first; the others follow.
        let status = if self.worker_status.is_empty() { &self.session_status } else { &self.worker_status };
        Some(match status.as_str() {
            "running" | "pending" => Phase::Working,
            "requires_action" => Phase::Asking,
            "idle" => match self.bucket.as_str() {
                "blocked" => Phase::NeedsReply,
                "failed" => Phase::Failed,
                _ => Phase::Done,
            },
            _ => return None,
        })
    }

    /// Whether the verdict on a finished turn is in. It comes a few seconds
    /// after the turn ends.
    fn settled(&self) -> bool {
        !matches!(self.bucket.as_str(), "" | "working")
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Project {
    pub id: String,
    /// The sessions its threads started on people's own computers, by what
    /// claude.ai calls them. One on this Mac reports through its hooks. A
    /// thread names the one it is using, but only for a while. What else gives
    /// one away is a message in its name, which is only saved for the thread
    /// that is open in the app, or being tied to a thread as its session,
    /// without being in the list below. A cloud session that has since gone
    /// can look the same, which does no harm.
    pub on_computers: Vec<String>,
    /// When somebody last wrote in the main chat.
    pub asked_at: f64,
    pub sessions: Vec<Session>,
}

// Turning successive saves into turns

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The project it is part of.
    pub project: String,
    pub session: String,
    pub phase: Phase,
    /// When it came to this phase.
    pub at: f64,
    /// Only the verdict on a turn already known to be over.
    pub amends: bool,
    /// When claude.ai last said so, in seconds since 1970.
    pub heard_at: f64,
    /// Whether the app will hear of the turn's end when it comes. It follows
    /// threads all the time, but the main chat only through its messages: a
    /// turn that began without one can end without one.
    pub followed: bool,
}

/// How much later than a message the turn it began can seem to start.
const PROMPTNESS: f64 = 5.0;

/// Compares each save with the one before.
pub struct Tracker {
    /// When the watching began. What finished earlier is old news.
    since: f64,
    last: HashMap<String, (Session, Phase)>,
    /// The main chats on a turn that somebody's message began.
    asked: HashSet<String>,
}

impl Tracker {
    pub fn new(since: f64) -> Tracker {
        Tracker { since, last: HashMap::new(), asked: HashSet::new() }
    }

    pub fn update(&mut self, project: &Project) -> Vec<Change> {
        let mut changes = Vec::new();
        for session in &project.sessions {
            // One running on this Mac reports through its hooks.
            let Some(phase) = session.phase().filter(|_| session.environment != "bridge") else { continue };
            let mut amends = false;
            let news = phase.running()
                || match self.last.get(&session.id) {
                    None => session.updated_at > self.since,
                    Some((_, before)) if before.running() => true,
                    Some((before, _)) if !before.settled() => {
                        amends = true;
                        session.settled()
                    }
                    // A turn can go by without the app noting that it was
                    // working. If it left a message, that is worth a mark. If
                    // not, it was the chat's own housekeeping.
                    Some((before, _)) => session.posted_at > before.posted_at.max(before.updated_at),
                };
            if !phase.running() {
                self.asked.remove(&session.id);
            } else if session.updated_at - project.asked_at <= PROMPTNESS {
                self.asked.insert(session.id.clone());
            }
            let followed = session.in_thread || self.asked.contains(&session.id);
            if news {
                changes.push(Change {
                    project: project.id.clone(),
                    session: session.id.clone(),
                    phase,
                    at: session.updated_at,
                    amends,
                    heard_at: session.heard_at,
                    followed,
                });
            }
            self.last.insert(session.id.clone(), (session.clone(), phase));
        }
        changes
    }
}

// The database

/// Where the Claude app keeps what claude.ai stores.
pub fn database() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/Claude/IndexedDB/https_claude.ai_0.indexeddb.leveldb"))
}

/// What was read in one go.
#[derive(Debug, Default, PartialEq)]
pub struct Saves {
    pub projects: Vec<Project>,
    /// Whether something in between couldn't be made out.
    pub unreadable: bool,
}

/// Follows the database's log, where every change is written first. The log
/// is replaced by a new one now and then; the older data goes to other files,
/// which never need reading, since only the latest save matters.
pub struct Follower {
    folder: PathBuf,
    log: Option<(u64, File)>,
    offset: u64,
}

impl Follower {
    pub fn new(folder: PathBuf) -> Follower {
        Follower { folder, log: None, offset: 0 }
    }

    /// The open log, for watching it.
    pub fn log(&self) -> Option<&File> {
        self.log.as_ref().map(|(_, file)| file)
    }

    /// Moves to the newest log, if that isn't the open one. Read what is left
    /// in the old one first.
    pub fn advance(&mut self) -> bool {
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return false };
        let newest = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".log")?.parse::<u64>().ok())
            .max();
        let Some(newest) = newest.filter(|newest| self.log.as_ref().is_none_or(|(open, _)| open != newest)) else {
            return false;
        };
        let Ok(file) = File::open(self.folder.join(format!("{newest:06}.log"))) else { return false };
        self.log = Some((newest, file));
        self.offset = 0;
        true
    }

    /// The latest save of each project since the last call, oldest first.
    pub fn read(&mut self) -> Saves {
        let mut saves = Saves::default();
        let Some((_, file)) = &mut self.log else { return saves };
        let mut data = Vec::new();
        // The log can be deleted or still being written: what can't be read
        // now is either gone or announced by another change.
        if file.seek(SeekFrom::Start(self.offset)).is_err() || file.read_to_end(&mut data).is_err() {
            return saves;
        }
        let mut latest: Vec<(Vec<u8>, Saved)> = Vec::new();
        let (taken, intact) = batches(&data, self.offset, |batch| match saved_projects(batch) {
            Ok(saved) => {
                for (key, saved) in saved {
                    latest.retain(|(other, _)| *other != key);
                    latest.push((key, saved));
                }
            }
            Err(Unreadable) => saves.unreadable = true,
        });
        saves.unreadable |= !intact;
        self.offset += taken;

        for (key, saved) in latest {
            let value = match saved {
                Saved::Inline(value) => value,
                Saved::File(path) => match std::fs::read(blobs(&self.folder).join(path)) {
                    Ok(value) => value,
                    Err(_) => continue, // replaced by a newer save already
                },
            };
            match project(&value) {
                Ok(project) => saves.projects.extend(project.map(|project| Project { id: project_id(&key), ..project })),
                Err(Unreadable) => saves.unreadable = true,
            }
        }
        saves
    }
}

fn blobs(folder: &Path) -> PathBuf {
    folder.with_extension("blob")
}

/// Splits LevelDB's log into the batches it was written in. `start` is where
/// in the file `data` begins. Returns how much was taken, since a batch that
/// is still being written is left for next time, and whether all of it made
/// sense. After something that doesn't, it picks up again at the next block,
/// as LevelDB itself does.
fn batches(data: &[u8], start: u64, mut each: impl FnMut(&[u8])) -> (u64, bool) {
    const BLOCK: usize = 32 * 1024;
    const HEADER: usize = 7;
    let (mut at, mut taken, mut intact) = (0, 0, true);
    let mut parts: Option<Vec<u8>> = None;
    loop {
        let left = BLOCK - (start as usize + at) % BLOCK;
        if left < HEADER {
            at += left; // padding
            continue;
        }
        let Some(header) = data.get(at..at + HEADER) else { break };
        let length = u16::from_le_bytes([header[4], header[5]]) as usize;
        let kind = header[6];
        if kind == 0 {
            break; // not written yet
        }
        if length > left - HEADER || kind > 4 {
            (parts, intact) = (None, false);
            at += left;
            taken = at.min(data.len());
            continue;
        }
        let Some(part) = data.get(at + HEADER..at + HEADER + length) else { break };
        at += HEADER + length;
        // A whole batch, or the first, a middle or the last part of one. Parts
        // with no first one belong to a batch that was given up on.
        match kind {
            1 => each(part),
            2 => {
                parts = Some(part.to_vec());
                continue;
            }
            _ => {
                if let Some(parts) = &mut parts {
                    parts.extend_from_slice(part);
                    if kind == 3 {
                        continue;
                    }
                }
                if let Some(parts) = parts.take() {
                    each(&parts);
                }
            }
        }
        taken = at;
    }
    (taken as u64, intact)
}

/// Where a saved value is: in the log or, once it is large, in a file of its own.
#[derive(Debug, PartialEq)]
enum Saved {
    Inline(Vec<u8>),
    File(PathBuf),
}

/// The projects saved by one batch of changes, by their database keys.
fn saved_projects(batch: &[u8]) -> Result<Vec<(Vec<u8>, Saved)>> {
    let mut saved = Vec::new();
    let mut reader = Reader::new(batch);
    reader.take(8)?; // sequence number
    let count = u32::from_le_bytes(reader.take(4)?.try_into().expect("four bytes"));
    for _ in 0..count {
        let put = match reader.byte()? {
            0 => false,
            1 => true,
            _ => return Err(Unreadable),
        };
        let key = reader.sized()?;
        let value = if put { reader.sized()? } else { &[] };
        let Some(key) = Key::parse(key).filter(|key| put && key.is_project()) else { continue };
        let place = match key.index {
            DATA => {
                let mut reader = Reader::new(value);
                reader.varint()?; // the value's version
                let value = reader.rest();
                if value.starts_with(&[0xff, 0x11, 0x01]) {
                    continue; // in a file, which is named once it is all saved
                }
                Saved::Inline(value.to_vec())
            }
            FILES => {
                // For each file: its type, number, MIME type and size.
                let mut entry = Reader::new(value);
                if entry.byte().is_err() {
                    continue; // it has none any more
                }
                let number = entry.varint()?;
                Saved::File(format!("{:x}/{:02x}/{number:x}", key.database, (number >> 8) & 0xff).into())
            }
            _ => continue,
        };
        saved.push(([&key.database.to_le_bytes(), &key.store.to_le_bytes(), key.name].concat(), place));
    }
    Ok(saved)
}

/// The index every object is in, and the one that lists objects' files.
const DATA: u64 = 1;
const FILES: u64 = 3;

/// An IndexedDB key: which database, object store and index, then the
/// object's own key.
struct Key<'a> {
    database: u64,
    store: u64,
    index: u64,
    name: &'a [u8],
}

impl<'a> Key<'a> {
    fn parse(key: &'a [u8]) -> Option<Key<'a>> {
        let mut reader = Reader::new(key);
        // The first byte holds the lengths of the three numbers, less one.
        let sizes = reader.byte().ok()? as usize;
        let mut number = |size: usize| {
            let bytes = reader.take(size + 1).ok()?;
            Some(bytes.iter().rev().fold(0u64, |number, &byte| number << 8 | byte as u64))
        };
        let (database, store, index) = (number(sizes >> 5)?, number(sizes >> 2 & 7)?, number(sizes & 3)?);
        Some(Key { database, store, index, name: reader.rest() })
    }

    /// Projects are kept under the string `project:<id>`, in UTF-16.
    fn is_project(&self) -> bool {
        const STRING: u8 = 1;
        let mut reader = Reader::new(self.name);
        reader.byte() == Ok(STRING)
            && reader.varint().is_ok()
            && reader.rest().starts_with(b"\0p\0r\0o\0j\0e\0c\0t\0:")
    }
}

/// The project's id, out of what identifies its save (see [`Key`]).
fn project_id(key: &[u8]) -> String {
    let name: String = key.iter().filter(|byte| **byte != 0).map(|byte| *byte as char).collect();
    name.rsplit_once("project:").map_or(String::new(), |(_, id)| id.to_string())
}

// The saved value

/// Reads a saved project out of the bytes Chromium stored for it. `None` for
/// the short summary the app keeps of each project under the same name.
fn project(value: &[u8]) -> Result<Option<Project>> {
    const SUMMARY: usize = 4096;
    const COMPRESSED: &[u8] = &[0xff, 0x11, 0x02];
    let plain;
    let value = match value.strip_prefix(COMPRESSED) {
        Some(packed) => {
            plain = unsnappy(packed)?;
            &plain[..]
        }
        None => value,
    };
    // Chromium's own header comes first, then V8's (ff, version) and a value.
    let start = value.windows(3).take(40).position(|bytes| bytes[0] == 0xff && bytes[1] >= 13 && bytes[2] == b'o');
    let mut reader = Reader::new(&value[start.ok_or(Unreadable)?+2..]);

    let mut project = Project::default();
    let mut chat = Messages::default();
    let mut threads = Messages::default();
    let mut tied = HashSet::new();
    let (mut tree, mut found, mut read_at) = (false, false, 0.0);
    reader.object(&mut |reader, key| {
        if key != b"tree" {
            return reader.skip();
        }
        tree = true;
        reader.object(&mut |reader, key| match key {
            b"chat" => messages(reader, &mut chat),
            b"threads" => reader.items(&mut |reader| messages(reader, &mut threads)),
            b"threadList" => messages(reader, &mut threads),
            b"sessions" => reader.object(&mut |reader, key| match key {
                b"readAt" => {
                    read_at = reader.time()?;
                    Ok(())
                }
                b"sessions" => {
                    found = true;
                    reader.items(&mut |reader| {
                        let (session, on_computer) = session(reader)?;
                        project.sessions.push(session);
                        project.on_computers.extend(on_computer);
                        Ok(())
                    })
                }
                // Pairs of a thread and its session.
                b"bindings" => reader.items(&mut |reader| {
                    reader.items(&mut |reader| {
                        let id = reader.text()?.filter(|id| id.starts_with("session_") || id.starts_with("cse_"));
                        tied.extend(id.map(|id| bare(&id).to_string()));
                        Ok(())
                    })
                }),
                _ => reader.skip(),
            }),
            _ => reader.skip(),
        })
    })?;
    for session in &mut project.sessions {
        let id = bare(&session.id);
        let posted = |messages: &Messages| messages.posts.get(id).copied().unwrap_or(0.0);
        session.posted_at = posted(&chat).max(posted(&threads));
        session.in_thread = chat.bound.contains(id) || threads.bound.contains(id);
        session.heard_at = session.heard_at.max(session.updated_at).max(session.posted_at).max(read_at);
    }
    project.asked_at = chat.asked_at;
    let listed: HashSet<&str> = project.sessions.iter().map(|session| bare(&session.id)).collect();
    for ids in [chat.authors, threads.authors, chat.bound, threads.bound, tied] {
        for id in ids {
            if !listed.contains(id.as_str()) && !project.on_computers.contains(&id) {
                project.on_computers.push(id);
            }
        }
    }
    match (found, tree) {
        (true, _) => Ok(Some(project)),
        (false, false) if value.len() < SUMMARY => Ok(None),
        _ => Err(Unreadable),
    }
}

/// A session's id without its prefix, which differs from place to place
/// (`session_x`, `cse_x`).
pub fn bare(id: &str) -> &str {
    id.split_once('_').map_or(id, |(_, id)| id)
}

#[derive(Default)]
struct Messages {
    /// When each session last posted.
    posts: HashMap<String, f64>,
    /// The sessions behind any message at all, notices included: claude.ai
    /// puts one in a thread in the name of the session it started.
    authors: HashSet<String>,
    /// When a person last did.
    asked_at: f64,
    /// The sessions at work in the threads under these messages.
    bound: HashSet<String>,
}

/// Looks through the messages of a chat. Only who and when are read, never
/// what was said.
fn messages(reader: &mut Reader, messages: &mut Messages) -> Result<()> {
    reader.object(&mut |reader, key| {
        if key != b"rows" {
            return reader.skip();
        }
        reader.items(&mut |reader| {
            let (mut author, mut posted_at, mut notice) = (None, 0.0, false);
            reader.object(&mut |reader, key| {
                match key {
                    b"author_session_id" => author = reader.text()?,
                    b"created_at" => posted_at = reader.time()?,
                    b"server_notice" => {
                        notice = reader.peek()? == b'T';
                        reader.skip()?;
                    }
                    b"bound_sessions" => reader.items(&mut |reader| {
                        reader.object(&mut |reader, key| {
                            if key != b"id" {
                                return reader.skip();
                            }
                            messages.bound.extend(reader.text()?.map(|id| bare(&id).to_string()));
                            Ok(())
                        })
                    })?,
                    _ => reader.skip()?,
                }
                Ok(())
            })?;
            messages.authors.extend(author.iter().map(|id| bare(id).to_string()));
            let latest = match author {
                _ if notice => return Ok(()),
                Some(author) => messages.posts.entry(bare(&author).to_string()).or_insert(0.0),
                None => &mut messages.asked_at,
            };
            *latest = posted_at.max(*latest);
            Ok(())
        })
    })
}

/// A session, and the one it started on somebody's computer, if it did.
fn session(reader: &mut Reader) -> Result<(Session, Option<String>)> {
    let mut session = Session::default();
    let mut on_computer = None;
    reader.object(&mut |reader, key| {
        let field = match key {
            b"id" => &mut session.id,
            b"session_status" => &mut session.session_status,
            b"worker_status" => &mut session.worker_status,
            b"status_bucket" => &mut session.bucket,
            b"environment_kind" => &mut session.environment,
            b"updated_at" => {
                session.updated_at = reader.time()?;
                return Ok(());
            }
            b"row_updated_at" => {
                session.heard_at = reader.time()?;
                return Ok(());
            }
            b"external_metadata" => {
                return reader.object(&mut |reader, key| {
                    if key != b"status" {
                        return reader.skip();
                    }
                    reader.object(&mut |reader, key| {
                        if key != b"device_session_id" {
                            return reader.skip();
                        }
                        on_computer = reader.text()?.map(|id| bare(&id).to_string());
                        Ok(())
                    })
                });
            }
            _ => return reader.skip(),
        };
        *field = reader.text()?.unwrap_or_default();
        Ok(())
    })?;
    if session.id.is_empty() { Err(Unreadable) } else { Ok((session, on_computer)) }
}

/// `2027-01-01T21:36:40.83Z` in seconds since 1970.
fn seconds(time: &str) -> Option<f64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut clock = clock.split(':').map(|part| part.parse::<f64>().ok());
    let (hours, minutes, seconds) = (clock.next()??, clock.next()??, clock.next()??);
    // Days since 1970, counting years from March so a leap day comes last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400)
        + (month * 153 + 2) / 5 + day - 719_469;
    Some(days as f64 * 86_400.0 + hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Walks bytes from front to back: LevelDB's records and, in the second half,
/// the format V8 stores JavaScript values in.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    depth: u32,
}

/// Deeper nesting than this isn't the data this expects.
const MAX_DEPTH: u32 = 100;

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 0, depth: 0 }
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(length).ok_or(Unreadable)?;
        let bytes = self.data.get(self.at..end).ok_or(Unreadable)?;
        self.at = end;
        Ok(bytes)
    }

    fn rest(&self) -> &'a [u8] {
        &self.data[self.at..]
    }

    fn varint(&mut self) -> Result<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            number |= ((byte & 0x7f) as u64) << shift;
            if byte < 0x80 {
                return Ok(number);
            }
        }
        Err(Unreadable)
    }

    /// Bytes with their length in front.
    fn sized(&mut self) -> Result<&'a [u8]> {
        let length = self.varint()?;
        self.take(length as usize)
    }

    // V8 values: one byte for the type, then the contents.

    fn peek(&mut self) -> Result<u8> {
        // Zeros pad two-byte strings to an even position.
        while self.data.get(self.at) == Some(&0) {
            self.at += 1;
        }
        self.data.get(self.at).copied().ok_or(Unreadable)
    }

    fn tag(&mut self) -> Result<u8> {
        self.peek()?;
        self.byte()
    }

    /// Reads the members of an object. `each` must read or skip every value.
    /// Anything other than an object is passed over.
    fn object(&mut self, each: &mut dyn FnMut(&mut Reader<'a>, &[u8]) -> Result<()>) -> Result<()> {
        if self.peek()? != b'o' {
            return self.skip();
        }
        self.byte()?;
        self.members(b'{', each)?;
        self.varint()?;
        Ok(())
    }

    fn members(&mut self, end: u8, each: &mut dyn FnMut(&mut Reader<'a>, &[u8]) -> Result<()>) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Unreadable);
        }
        while self.peek()? != end {
            if self.peek()? == b'"' {
                self.byte()?;
                let key = self.sized()?;
                each(self, key)?;
            } else {
                self.skip()?; // a numbered member, or a name that isn't ASCII
                self.skip()?;
            }
        }
        self.depth -= 1;
        self.byte()?;
        Ok(())
    }

    /// Reads the elements of an array. Anything else is passed over.
    fn items(&mut self, each: &mut dyn FnMut(&mut Reader<'a>) -> Result<()>) -> Result<()> {
        match self.peek()? {
            b'A' => self.array(each),
            b'a' => self.sparse_array(each),
            _ => self.skip(),
        }
    }

    fn array(&mut self, each: &mut dyn FnMut(&mut Reader<'a>) -> Result<()>) -> Result<()> {
        if self.peek()? != b'A' {
            return Err(Unreadable);
        }
        self.byte()?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Unreadable);
        }
        for _ in 0..self.varint()? {
            each(self)?;
        }
        self.depth -= 1;
        self.members(b'$', &mut |reader, _| reader.skip())?;
        self.varint()?;
        self.varint()?;
        Ok(())
    }

    /// The form for an array that was made before it was filled: each element
    /// has its position in front.
    fn sparse_array(&mut self, each: &mut dyn FnMut(&mut Reader<'a>) -> Result<()>) -> Result<()> {
        self.byte()?;
        self.varint()?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Unreadable);
        }
        while self.peek()? != b'@' {
            self.skip()?;
            each(self)?;
        }
        self.depth -= 1;
        self.byte()?;
        self.varint()?;
        self.varint()?;
        Ok(())
    }

    /// A string, if that is what comes next; anything else is passed over.
    /// The ones wanted here are all ASCII.
    fn text(&mut self) -> Result<Option<String>> {
        if self.peek()? != b'"' {
            self.skip()?;
            return Ok(None);
        }
        self.byte()?;
        Ok(Some(String::from_utf8_lossy(self.sized()?).into_owned()))
    }

    /// A time in either of the forms the app uses, as seconds since 1970; 0
    /// if there is none.
    fn time(&mut self) -> Result<f64> {
        Ok(if self.peek()? == b'"' {
            self.text()?.as_deref().and_then(seconds).unwrap_or(0.0)
        } else {
            self.number()?.unwrap_or(0.0) / 1000.0
        })
    }

    fn number(&mut self) -> Result<Option<f64>> {
        Ok(Some(match self.peek()? {
            b'N' => {
                self.byte()?;
                f64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes"))
            }
            b'I' => {
                self.byte()?;
                let number = self.varint()?;
                ((number >> 1) as i64 ^ -((number & 1) as i64)) as f64
            }
            b'U' => {
                self.byte()?;
                self.varint()? as f64
            }
            _ => {
                self.skip()?;
                return Ok(None);
            }
        }))
    }

    fn skip(&mut self) -> Result<()> {
        match self.tag()? {
            // undefined, null, true, false, a hole, and true and false as objects
            b'_' | b'0' | b'T' | b'F' | b'-' | b'y' | b'x' => {}
            b'I' | b'U' | b'^' => {
                self.varint()?;
            }
            b'N' | b'D' | b'n' => {
                self.take(8)?;
            }
            b'"' | b'c' | b'S' => {
                self.sized()?;
            }
            b'Z' | b'z' => {
                let size = self.varint()? >> 1;
                self.take(size as usize)?;
            }
            b's' => self.skip()?,
            b'R' => {
                self.skip()?;
                self.varint()?;
            }
            b'o' => {
                self.members(b'{', &mut |reader, _| reader.skip())?;
                self.varint()?;
            }
            b'A' => {
                self.at -= 1;
                self.array(&mut |reader| reader.skip())?;
            }
            b'a' => {
                self.at -= 1;
                self.sparse_array(&mut |reader| reader.skip())?;
            }
            start @ (b';' | b'\'') => {
                let end = if start == b';' { b':' } else { b',' };
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(Unreadable);
                }
                while self.peek()? != end {
                    self.skip()?;
                }
                self.depth -= 1;
                self.byte()?;
                self.varint()?;
            }
            _ => return Err(Unreadable),
        }
        Ok(())
    }
}

/// Undoes Snappy compression.
fn unsnappy(packed: &[u8]) -> Result<Vec<u8>> {
    const MAX_SIZE: u64 = 64 << 20;
    let mut reader = Reader::new(packed);
    let size = reader.varint()?;
    if size > MAX_SIZE {
        return Err(Unreadable);
    }
    let mut plain = Vec::with_capacity(size as usize);
    let number = |bytes: &[u8]| bytes.iter().rev().fold(0usize, |number, &byte| number << 8 | byte as usize);
    while reader.at < packed.len() {
        let tag = reader.byte()? as usize;
        let (length, back) = match tag & 3 {
            0 => {
                let mut length = tag >> 2;
                if length >= 60 {
                    length = number(reader.take(length - 59)?);
                }
                plain.extend_from_slice(reader.take(length + 1)?);
                continue;
            }
            1 => ((tag >> 2 & 7) + 4, (tag >> 5) << 8 | reader.byte()? as usize),
            2 => ((tag >> 2) + 1, number(reader.take(2)?)),
            _ => ((tag >> 2) + 1, number(reader.take(4)?)),
        };
        let from = plain.len().checked_sub(back).filter(|_| back > 0).ok_or(Unreadable)?;
        if plain.len() + length > size as usize {
            return Err(Unreadable);
        }
        // Byte by byte: the copy may run into what it is itself adding.
        for at in from..from + length {
            plain.push(plain[at]);
        }
    }
    if plain.len() == size as usize { Ok(plain) } else { Err(Unreadable) }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up data, built the way Chromium and V8 write it.

    fn varint(mut number: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        while number >= 0x80 {
            bytes.push(number as u8 | 0x80);
            number >>= 7;
        }
        bytes.push(number as u8);
        bytes
    }

    fn sized(bytes: &[u8]) -> Vec<u8> {
        [varint(bytes.len()), bytes.to_vec()].concat()
    }

    fn text(text: &str) -> Vec<u8> {
        [b"\"".to_vec(), sized(text.as_bytes())].concat()
    }

    fn object(members: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let body: Vec<u8> = members.iter().flat_map(|(key, value)| [text(key), value.clone()].concat()).collect();
        [b"o".to_vec(), body, b"{".to_vec(), varint(members.len())].concat()
    }

    fn array(items: &[Vec<u8>]) -> Vec<u8> {
        [b"A".to_vec(), varint(items.len()), items.concat(), b"$\0".to_vec(), varint(items.len())].concat()
    }

    fn sparse_array(items: &[Vec<u8>]) -> Vec<u8> {
        let items_in_place: Vec<u8> =
            items.iter().enumerate().flat_map(|(at, item)| [vec![b'I', at as u8 * 2], item.clone()].concat()).collect();
        [b"a".to_vec(), varint(items.len()), items_in_place, b"@".to_vec(), varint(items.len()), varint(items.len())].concat()
    }

    fn saved_session(id: &str, worker: &str, bucket: Option<&str>, updated: &str) -> Vec<u8> {
        object(&[
            ("id", text(id)),
            ("title", [b"\0c".to_vec(), sized(&[0x3d, 0xd8, 0x80, 0xde])].concat()), // two-byte text
            ("worker_status", text(worker)),
            ("status_bucket", bucket.map_or(b"_".to_vec(), text)),
            ("environment_kind", text("ccs")),
            ("updated_at", text(updated)),
            ("unread", b"T".to_vec()),
            // A thread's work on somebody's computer; no more than a null without.
            ("external_metadata", match id {
                "session_b" => object(&[("x", b"T".to_vec()), ("status", object(&[("device_session_id", text("cse_mac"))]))]),
                _ => b"0".to_vec(),
            }),
        ])
    }

    fn message(author: &str, created: &str, notice: bool) -> Vec<u8> {
        object(&[
            ("body", text("never looked at")),
            ("seq", b"I\x08".to_vec()),
            ("when", [&b"D"[..], &[0; 8]].concat()),
            ("author_session_id", text(author)),
            ("created_at", text(created)),
            ("server_notice", if notice { b"T".to_vec() } else { b"F".to_vec() }),
        ])
    }

    fn saved(sessions: &[Vec<u8>]) -> Vec<u8> {
        let question = object(&[
            ("author_session_id", b"_".to_vec()),
            ("created_at", text("1970-01-02T00:00:02Z")),
            ("bound_sessions", sparse_array(&[object(&[("id", text("cse_b")), ("status_bucket", text("working"))])])),
        ]);
        let chat = object(&[("rows", array(&[question, message("cse_a", "1970-01-02T00:00:03Z", false)]))]);
        let thread = object(&[("rows", array(&[message("cse_a", "1970-01-02T00:00:09Z", true), message("cse_pc", "1970-01-02T00:00:09Z", true)]))]);
        // A thread that isn't open in the app, whose session it started on
        // somebody's computer itself. Nothing else names that session.
        let unopened = object(&[("bound_sessions", array(&[object(&[("id", text("cse_bound")), ("status", text("active"))])]))]);
        let time = |ms: f64| [b"N".to_vec(), ms.to_le_bytes().to_vec()].concat();
        let value = object(&[
            ("messages", b"U\x07".to_vec()),
            ("writtenAt", time(1_500_000.0)),
            ("tree", object(&[
                ("chat", chat),
                ("threads", array(&[thread])),
                ("threadList", object(&[("rows", array(&[unopened]))])),
                ("sessions", object(&[
                    ("sessions", array(sessions)),
                    ("bindings", array(&[array(&[text("cmsg_2"), text("session_bound")]), array(&[text("cmsg_3"), text("session_tied")])])),
                    ("readAt", time(86_405_000.0)),
                ])),
            ])),
        ]);
        [vec![0xff, 0x15, 0xfe], vec![0; 12], vec![0xff, 0x10], value].concat()
    }

    /// Snappy, with the plain bytes stored as they are.
    fn snappy(plain: &[u8]) -> Vec<u8> {
        let length = ((plain.len() - 1) as u32).to_le_bytes();
        [vec![0xff, 0x11, 0x02], varint(plain.len()), vec![63 << 2], length.to_vec(), plain.to_vec()].concat()
    }

    fn key(index: u8, name: &str) -> Vec<u8> {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        [vec![0, 1, 1, index, 1], varint(name.len() / 2), name].concat()
    }

    fn batch(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let body: Vec<u8> =
            entries.iter().flat_map(|(key, value)| [vec![1], sized(key), sized(value)].concat()).collect();
        [vec![0; 8], (entries.len() as u32).to_le_bytes().to_vec(), body].concat()
    }

    /// Appends a batch to a log, splitting it across blocks as LevelDB does.
    fn append(log: &mut Vec<u8>, mut batch: &[u8]) {
        let mut first = true;
        loop {
            let left = 32768 - log.len() % 32768;
            if left < 7 {
                log.extend(vec![0; left]);
                continue;
            }
            let length = batch.len().min(left - 7);
            let last = length == batch.len();
            let kind = match (first, last) {
                (true, true) => 1,
                (true, false) => 2,
                (false, false) => 3,
                (false, true) => 4,
            };
            log.extend([0; 4]);
            log.extend((length as u16).to_le_bytes());
            log.push(kind);
            log.extend(&batch[..length]);
            batch = &batch[length..];
            first = false;
            if last {
                return;
            }
        }
    }

    fn nothing() -> Saves {
        Saves::default()
    }

    /// The worker status of the first session in the only save read.
    fn status(saves: Saves) -> String {
        assert!(!saves.unreadable);
        assert_eq!(saves.projects.len(), 1);
        assert_eq!(saves.projects[0].id, "x");
        saves.projects[0].sessions[0].worker_status.clone()
    }

    fn one(worker: &str) -> Vec<u8> {
        saved(&[saved_session("session_a", worker, None, "1970-01-02T00:00:00Z")])
    }

    fn put(name: &str, value: &[u8]) -> Vec<u8> {
        batch(&[(key(1, name), [vec![5], value.to_vec()].concat())])
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder = std::env::temp_dir().join(format!("notch-projects-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("db.leveldb")).unwrap();
            Folder(folder)
        }
        fn database(&self) -> PathBuf {
            self.0.join("db.leveldb")
        }
        fn write(&self, log: &str, data: &[u8]) {
            std::fs::write(self.database().join(log), data).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_a_saved_project() {
        let plain = saved(&[
            saved_session("session_a", "running", Some("working"), "1970-01-02T00:00:01.5Z"),
            saved_session("session_b", "idle", None, "1970-01-02T00:00:01.5Z"),
        ]);
        for value in [plain.clone(), snappy(&plain)] {
            let project = project(&value).unwrap().unwrap();
            assert_eq!(project.sessions.len(), 2);
            assert_eq!(project.on_computers, ["mac", "pc", "bound", "tied"]);
            assert_eq!(project.asked_at, 86402.0);
            assert_eq!(project.sessions.iter().map(|session| session.in_thread).collect::<Vec<_>>(), [false, true]);
            assert_eq!(project.sessions[0].id, "session_a");
            assert_eq!(project.sessions[0].phase(), Some(Phase::Working));
            assert_eq!(project.sessions[0].updated_at, 86401.5);
            assert_eq!(project.sessions[0].posted_at, 86403.0); // the notice doesn't count
            assert_eq!(project.sessions[0].heard_at, 86405.0);
        }
    }

    #[test]
    fn anything_unexpected_is_unreadable_and_never_panics() {
        let plain = saved(&[saved_session("session_a", "idle", None, "1970-01-02T00:00:00Z")]);
        for value in [plain.clone(), snappy(&plain)] {
            for end in 0..value.len() {
                assert_eq!(project(&value[..end]), Err(Unreadable), "cut at {end}");
            }
            for at in 0..value.len() {
                let mut value = value.clone();
                value[at] ^= 0x55;
                let _ = project(&value);
            }
        }
        let other = [vec![0xff, 0x10], object(&[("tree", object(&[("threads", b"0".to_vec())]))])].concat();
        assert_eq!(project(&other), Err(Unreadable));
        let summary = [vec![0xff, 0x10], object(&[("messageCount", b"U\x07".to_vec())])].concat();
        assert_eq!(project(&summary), Ok(None));
        assert_eq!(project(&[vec![0xff, 0x10], b"o".repeat(5000)].concat()), Err(Unreadable));
    }

    #[test]
    fn unpacks_copies() {
        // "ab", then six bytes from two back, then four from three back.
        let packed = [12, 1 << 2, b'a', b'b', 5 << 2 | 2, 2, 0, 1, 3];
        assert_eq!(unsnappy(&packed).unwrap(), b"ababababbabb");
        assert_eq!(unsnappy(&[4, 0, b'a', 1, 9]), Err(Unreadable));
        assert_eq!(unsnappy(&[4, 0, b'a', 1, 0]), Err(Unreadable));
    }

    #[test]
    fn reads_times() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(seconds("2024-02-29T12:00:00Z"), Some(1_709_208_000.0));
        assert_eq!(seconds("2027-01-01T21:36:40.5Z"), Some(1_798_839_400.5));
        assert_eq!(seconds("yesterday"), None);
    }

    /// A save of a large project, as Chromium makes it: first the value, which
    /// says only that it is in a file, and in a later batch the file's number.
    fn large(folder: &Folder, number: usize, value: &[u8]) -> [Vec<u8>; 2] {
        let files = folder.0.join(format!("db.blob/1/{:02x}", number >> 8));
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join(format!("{number:x}")), value).unwrap();
        let entry = [vec![0], varint(number), vec![0, 0x40]].concat();
        [
            batch(&[(key(1, "project:x"), vec![5, 0xff, 0x11, 0x01, 0x40, 0])]),
            batch(&[(key(3, "project:x"), entry)]),
        ]
    }

    #[test]
    fn follows_the_log_as_it_grows_and_is_replaced() {
        let folder = Folder::new("follow");
        let mut follower = Follower::new(folder.database());
        assert!(!follower.advance());
        assert_eq!(follower.read(), nothing());

        let long = |worker: &str| {
            let mut sessions = vec![saved_session("session_a", worker, None, "1970-01-02T00:00:00Z")];
            // Enough to spread the batch over several blocks.
            sessions.extend((0..600).map(|n| saved_session(&format!("session_{n}"), "idle", None, "1970-01-02T00:00:00Z")));
            saved(&sessions)
        };
        let mut log = Vec::new();
        append(&mut log, &put("something else", b"not a project"));
        append(&mut log, &put("project:x", &long("idle")));
        append(&mut log, &put("project:x", &snappy(&long("running"))));
        folder.write("000004.log", &log);
        assert!(follower.advance());
        assert!(!follower.advance());
        // Only the latest save counts.
        assert_eq!(status(follower.read()), "running");
        assert_eq!(follower.read(), nothing());

        // A batch caught half-written is read once it is whole.
        let before = log.len();
        append(&mut log, &put("project:x", &long("idle")));
        folder.write("000004.log", &log[..before + 40_000]);
        assert_eq!(follower.read(), nothing());
        folder.write("000004.log", &log);
        assert_eq!(status(follower.read()), "idle");

        let mut log = Vec::new();
        append(&mut log, &put("project:x", &long("running")));
        folder.write("000012.log", &log);
        assert!(follower.advance());
        assert_eq!(status(follower.read()), "running");
    }

    #[test]
    fn reads_a_project_as_it_outgrows_the_log_and_shrinks_back() {
        let folder = Folder::new("large");
        let mut follower = Follower::new(folder.database());
        let mut log = Vec::new();
        append(&mut log, &put("project:x", &one("idle")));
        folder.write("000004.log", &log);
        follower.advance();
        assert_eq!(status(follower.read()), "idle");

        // Too large for the log now. Its file is named in a later batch,
        // which may not be there yet.
        let [value, entry] = large(&folder, 0x12c, &snappy(&one("running")));
        append(&mut log, &value);
        folder.write("000004.log", &log);
        assert_eq!(follower.read(), nothing());
        append(&mut log, &entry);
        folder.write("000004.log", &log);
        assert_eq!(status(follower.read()), "running");

        // Both at once, in a new file.
        for batch in large(&folder, 0x12d, &one("idle")) {
            append(&mut log, &batch);
        }
        folder.write("000004.log", &log);
        assert_eq!(status(follower.read()), "idle");

        // And small enough again, with no file any more.
        append(&mut log, &put("project:x", &one("running")));
        append(&mut log, &batch(&[(key(3, "project:x"), vec![])]));
        folder.write("000004.log", &log);
        assert_eq!(status(follower.read()), "running");
    }

    #[test]
    fn a_file_gone_before_it_was_read_is_nothing_to_worry_about() {
        let folder = Folder::new("gone");
        let mut follower = Follower::new(folder.database());
        let mut log = Vec::new();
        for batch in large(&folder, 7, &one("running")) {
            append(&mut log, &batch);
        }
        std::fs::remove_file(folder.0.join("db.blob/1/00/7")).unwrap();
        folder.write("000004.log", &log);
        follower.advance();
        assert_eq!(follower.read(), nothing());

        // Replaced by a later save, only that one is looked for.
        for batch in large(&folder, 8, &one("idle")) {
            append(&mut log, &batch);
        }
        folder.write("000004.log", &log);
        let mut follower = Follower::new(folder.database());
        follower.advance();
        assert_eq!(status(follower.read()), "idle");
    }

    #[test]
    fn carries_on_after_something_unreadable() {
        let unreadable = Saves { projects: vec![], unreadable: true };
        let folder = Folder::new("damage");
        let mut follower = Follower::new(folder.database());
        let mut log = Vec::new();
        // A value in some new format, and a batch that makes no sense.
        append(&mut log, &put("project:x", b"something new"));
        folder.write("000004.log", &log);
        follower.advance();
        assert_eq!(follower.read(), unreadable);
        append(&mut log, &[0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 7]);
        folder.write("000004.log", &log);
        assert_eq!(follower.read(), unreadable);
        append(&mut log, &put("project:x", &one("running")));
        folder.write("000004.log", &log);
        assert_eq!(status(follower.read()), "running");

        // Damage to the log itself costs the rest of its block.
        log.extend([0, 0, 0, 0, 0xff, 0xff, 1]);
        log.resize(32768, 0xee);
        append(&mut log, &put("project:x", &one("idle")));
        folder.write("000004.log", &log);
        let saves = follower.read();
        assert!(saves.unreadable);
        assert_eq!(saves.projects[0].sessions[0].worker_status, "idle");
        assert_eq!(follower.read(), nothing());
    }

    fn at(worker: &str, bucket: &str, updated_at: f64) -> Project {
        let session = Session {
            id: "a".into(),
            worker_status: worker.into(),
            bucket: bucket.into(),
            updated_at,
            in_thread: true,
            ..Session::default()
        };
        Project { id: "chan_x".into(), sessions: vec![session], ..Project::default() }
    }

    fn change(phase: Phase, amends: bool, at: f64) -> Vec<Change> {
        vec![Change { project: "chan_x".into(), session: "a".into(), phase, at, amends, heard_at: 0.0, followed: true }]
    }

    #[test]
    fn a_turn_is_followed_from_save_to_save() {
        let mut tracker = Tracker::new(1000.0);
        // What finished before the watching began is old news.
        assert_eq!(tracker.update(&at("idle", "blocked", 900.0)), vec![]);
        assert_eq!(tracker.update(&at("running", "working", 1100.0)), change(Phase::Working, false, 1100.0));
        assert_eq!(tracker.update(&at("running", "working", 1101.0)), change(Phase::Working, false, 1101.0));
        // It ends; the verdict follows.
        assert_eq!(tracker.update(&at("idle", "", 1101.0)), change(Phase::Done, false, 1101.0));
        assert_eq!(tracker.update(&at("idle", "", 1101.0)), vec![]);
        assert_eq!(tracker.update(&at("idle", "blocked", 1160.0)), change(Phase::NeedsReply, true, 1160.0));
        assert_eq!(tracker.update(&at("idle", "blocked", 1160.0)), vec![]);
        // A turn nobody saw begin only counts if it left a message.
        let posted = |bucket: &str, updated_at: f64, posted_at: f64| {
            let mut project = at("idle", bucket, updated_at);
            project.sessions[0].posted_at = posted_at;
            project
        };
        assert_eq!(tracker.update(&posted("completed", 1300.0, 1150.0)), vec![]);
        assert_eq!(tracker.update(&posted("failed", 1400.0, 1390.0)), change(Phase::Failed, false, 1400.0));
        assert_eq!(tracker.update(&posted("failed", 1400.0, 1390.0)), vec![]);
    }

    #[test]
    fn a_main_chat_is_only_followed_through_a_turn_somebody_asked_for() {
        let mut tracker = Tracker::new(1000.0);
        let mut followed = |worker: &str, updated_at: f64, asked_at: f64| {
            let mut project = at(worker, "", updated_at);
            project.sessions[0].in_thread = false;
            project.asked_at = asked_at;
            tracker.update(&project)[0].followed
        };
        assert!(followed("running", 1100.5, 1100.0));
        // Later news of the same turn doesn't change who began it.
        assert!(followed("running", 1200.0, 1100.0));
        followed("idle", 1201.0, 1100.0);
        assert!(!followed("running", 1300.0, 1100.0));
        // A message that comes in meanwhile does.
        assert!(followed("running", 1310.5, 1310.0));
    }

    #[test]
    fn a_new_session_that_has_already_finished_counts() {
        let mut tracker = Tracker::new(1000.0);
        assert_eq!(tracker.update(&at("idle", "review_ready", 1050.0)), change(Phase::Done, false, 1050.0));
    }

    #[test]
    fn sessions_on_this_mac_and_unknown_statuses_are_left_out() {
        let mut tracker = Tracker::new(0.0);
        let mut local = at("running", "working", 10.0);
        local.sessions[0].environment = "bridge".into();
        assert_eq!(tracker.update(&local), vec![]);
        assert_eq!(tracker.update(&at("hibernating", "", 10.0)), vec![]);
        assert_eq!(tracker.update(&at("requires_action", "blocked", 20.0)), change(Phase::Asking, false, 20.0));
    }
}
