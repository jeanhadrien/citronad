//! The replays on disk: one folder, one file per track, the last [`KEEP`]
//! replays. A replay is every file of one match id (the truth file, the
//! client's own, or both). A save leaves one file per match and track, the
//! longest one, and removes what failed saves left behind. Writes run on their own thread; reads are the
//! caller's (a listing reads only the front of each file). The browser has no
//! folder: nothing is saved there.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use citronad_replay::{Error, Kind, MAX_FILE_BYTES, Replay, Summary, read_summary};
use tracing::{info, warn};

/// Replays kept; saving one more drops the least recently saved.
pub const KEEP: usize = 50;
const EXTENSION: &str = "ctrp";
/// An unfinished file this old is a failed save's, not one another running
/// app is writing.
const STALE_PART: Duration = Duration::from_secs(10 * 60);

/// One replay of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayEntry {
    pub match_id: u64,
    /// The server's file (or the local game's): what playback shows.
    pub truth: Option<PathBuf>,
    /// What this client saw: netcode debugging, and playback without a truth
    /// file.
    pub client: Option<PathBuf>,
    /// When this machine first saved it, seconds since the Unix epoch: the
    /// list's order, the date shown and what pruning goes by. The date inside
    /// a file is whatever its writer said.
    pub saved: u64,
    /// Of the truth file, else the client's; an error for an unreadable one.
    pub summary: Result<Summary, Error>,
}

impl ReplayEntry {
    /// The file playback shows.
    pub fn main_file(&self) -> Option<&Path> {
        self.truth.as_deref().or(self.client.as_deref())
    }
}

/// The replay folder. Without this resource nothing is recorded.
#[derive(Resource, Clone)]
pub struct ReplayStore {
    dir: PathBuf,
    /// One write at a time: saving and pruning never cross.
    writing: Arc<Mutex<()>>,
    writers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

fn file_name(match_id: u64, kind: Kind, saved_us: u64) -> String {
    let kind = match kind {
        Kind::Truth => "truth",
        Kind::Client => "client",
    };
    format!("{saved_us:020}-{match_id:016x}-{kind}.{EXTENSION}")
}

/// `(save time in microseconds, match id, kind)` of a file this store wrote.
fn parse_name(path: &Path) -> Option<(u64, u64, Kind)> {
    if path.extension()? != EXTENSION {
        return None;
    }
    let mut parts = path.file_stem()?.to_str()?.split('-');
    let saved = parts.next()?.parse().ok()?;
    let id = u64::from_str_radix(parts.next()?, 16).ok()?;
    let kind = match parts.next()? {
        "truth" => Kind::Truth,
        "client" => Kind::Client,
        _ => return None,
    };
    Some((saved, id, kind))
}

/// A file of the folder that this store wrote.
struct StoredFile {
    saved_us: u64,
    match_id: u64,
    kind: Kind,
    path: PathBuf,
}

fn files(dir: &Path) -> impl Iterator<Item = StoredFile> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let (saved_us, match_id, kind) = parse_name(&path)?;
            Some(StoredFile {
                saved_us,
                match_id,
                kind,
                path,
            })
        })
}

/// The files of one match.
struct Group {
    match_id: u64,
    saved_us: u64,
    truth: Option<PathBuf>,
    client: Option<PathBuf>,
}

/// Newest saved first.
fn groups(dir: &Path) -> Vec<Group> {
    let mut found: BTreeMap<u64, Group> = BTreeMap::new();
    for StoredFile {
        saved_us,
        match_id,
        kind,
        path,
    } in files(dir)
    {
        let group = found.entry(match_id).or_insert(Group {
            match_id,
            saved_us,
            truth: None,
            client: None,
        });
        group.saved_us = group.saved_us.min(saved_us);
        match kind {
            Kind::Truth => group.truth = Some(path),
            Kind::Client => group.client = Some(path),
        }
    }
    let mut groups: Vec<_> = found.into_values().collect();
    groups.sort_by_key(|group| (std::cmp::Reverse(group.saved_us), group.match_id));
    groups
}

/// The client track saved
pub fn client_track_of(truth: &Path) -> Option<PathBuf> {
    let (_, id, Kind::Truth) = parse_name(truth)? else {
        return None;
    };
    groups(truth.parent()?)
        .into_iter()
        .find(|group| group.match_id == id)?
        .client
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as u64)
}

fn write(dir: &Path, bytes: &[u8]) -> Result<(), String> {
    let summary = read_summary(bytes).map_err(|e| e.to_string())?;
    let name = file_name(summary.match_id, summary.kind, now_us());
    let part = dir.join(format!("{name}.part"));
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if let Err(error) = fs::write(&part, bytes).and_then(|()| fs::rename(&part, dir.join(&name))) {
        // A failed write may leave nothing to remove.
        let _ = fs::remove_file(&part);
        return Err(error.to_string());
    }
    info!(file = %name, bytes = bytes.len(), "Replay saved");
    remove_stale_parts(dir);
    keep_longest(dir);
    for old in groups(dir).into_iter().skip(KEEP) {
        remove(old.truth.iter().chain(&old.client));
    }
    Ok(())
}

/// What a crash, or a save that could not clean up, left behind.
fn remove_stale_parts(dir: &Path) {
    let now = now_us();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "part")
            && let Some((saved_us, ..)) = parse_name(&path.with_extension(""))
            && u128::from(now.saturating_sub(saved_us)) > STALE_PART.as_micros()
        {
            remove(std::iter::once(&path));
        }
    }
}

/// One file per match and track: the longest (of equals, the first saved),
/// under the time the track was first saved.
fn keep_longest(dir: &Path) {
    let mut tracks: BTreeMap<(u64, bool), Vec<StoredFile>> = BTreeMap::new();
    for file in files(dir) {
        let track = (file.match_id, file.kind == Kind::Truth);
        tracks.entry(track).or_default().push(file);
    }
    for mut copies in tracks.into_values().filter(|copies| copies.len() > 1) {
        copies.sort_by_key(|file| file.saved_us);
        let first_saved = copies[0].saved_us;
        // An unreadable file ranks below every readable one.
        let ticks = |file: &StoredFile| summary_of(&file.path).ok().map(|s| s.ticks);
        let mut longest = (ticks(&copies[0]), 0);
        for (i, file) in copies.iter().enumerate().skip(1) {
            let length = ticks(file);
            if length > longest.0 {
                longest = (length, i);
            }
        }
        let kept = copies.swap_remove(longest.1);
        remove(copies.iter().map(|file| &file.path));
        if kept.saved_us != first_saved {
            let name = file_name(kept.match_id, kept.kind, first_saved);
            if let Err(error) = fs::rename(&kept.path, dir.join(name)) {
                warn!(%error, file = %kept.path.display(), "Replay not renamed");
            }
        }
    }
}

fn remove<'a>(files: impl Iterator<Item = &'a PathBuf>) {
    for file in files {
        if let Err(error) = fs::remove_file(file) {
            warn!(%error, file = %file.display(), "Replay not removed");
        }
    }
}

fn summary_of(path: &Path) -> Result<Summary, Error> {
    let file = fs::File::open(path).map_err(|e| Error::Io(e.kind()))?;
    read_summary(std::io::BufReader::new(file))
}

impl ReplayStore {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            writing: Arc::default(),
            writers: Arc::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Save a file the recorder made, off the calling thread.
    pub fn save(&self, bytes: Vec<u8>) {
        let writing = self.writing.clone();
        self.spawn(move |dir| {
            let _one = writing.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(error) = write(dir, &bytes) {
                warn!(%error, "Replay not saved");
            }
        });
    }

    /// Check a server's file completely (it is untrusted), then save it as
    /// the truth of `match_id`, unless that match has one already. Which
    /// matches to take a file for is the caller's rule.
    pub fn save_received(&self, bytes: Vec<u8>, match_id: u64) {
        self.save_received_with(bytes, match_id, |_| {});
    }

    /// Like [`Self::save_received`], invoking `on_done` once validation and
    /// disk write finish (on the writer thread).
    pub fn save_received_with(
        &self,
        bytes: Vec<u8>,
        match_id: u64,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let writing = self.writing.clone();
        self.spawn(move |dir| {
            // Checked before the lock: a slow file delays no other write.
            let checked = Replay::open(bytes)
                .map_err(|e| e.to_string())
                .and_then(|replay| {
                    let summary = replay.summary();
                    if summary.kind != Kind::Truth || summary.match_id != match_id {
                        return Err("not the announced match's truth file".to_owned());
                    }
                    let _one = writing.lock().unwrap_or_else(PoisonError::into_inner);
                    if groups(dir)
                        .iter()
                        .any(|g| g.match_id == match_id && g.truth.is_some())
                    {
                        return Err("this match has its file already".to_owned());
                    }
                    write(dir, replay.bytes())
                });
            if let Err(error) = &checked {
                warn!(%error, "Replay from the server not saved");
            }
            on_done(checked);
        });
    }

    fn spawn(&self, work: impl FnOnce(&Path) + Send + 'static) {
        if cfg!(target_family = "wasm") {
            return;
        }
        let dir = self.dir.clone();
        let writer = std::thread::spawn(move || {
            work(&dir);
        });
        let mut writers = self.writers.lock().unwrap_or_else(PoisonError::into_inner);
        writers.retain(|writer| !writer.is_finished());
        writers.push(writer);
    }

    /// Wait for the pending writes (at exit).
    pub fn flush(&self) {
        let writers =
            std::mem::take(&mut *self.writers.lock().unwrap_or_else(PoisonError::into_inner));
        for writer in writers {
            if writer.join().is_err() {
                warn!("Replay writer failed");
            }
        }
    }

    /// The replays, newest first.
    pub fn list(&self) -> Vec<ReplayEntry> {
        groups(&self.dir)
            .into_iter()
            .map(|group| {
                let Group {
                    match_id,
                    saved_us,
                    truth,
                    client,
                } = group;
                // A truth file that cannot be read leaves the client's.
                let summary = match (&truth, &client) {
                    (Some(truth), Some(client)) => {
                        summary_of(truth).or_else(|_| summary_of(client))
                    }
                    (Some(path), None) | (None, Some(path)) => summary_of(path),
                    (None, None) => Err(Error::NotAReplay),
                };
                ReplayEntry {
                    match_id,
                    saved: saved_us / 1_000_000,
                    truth,
                    client,
                    summary,
                }
            })
            .collect()
    }

    /// Read a whole file of an entry, refusing one too large before reading.
    pub fn open(path: &Path) -> Result<Replay, Error> {
        let io = |e: std::io::Error| Error::Io(e.kind());
        if fs::metadata(path).map_err(io)?.len() > MAX_FILE_BYTES as u64 {
            return Err(Error::Corrupt("file too large"));
        }
        Replay::open(fs::read(path).map_err(io)?)
    }

    /// What playback shows of an entry: its truth file, else the client's.
    pub fn load(&self, entry: &ReplayEntry) -> Result<Replay, Error> {
        match (&entry.truth, &entry.client) {
            (Some(truth), Some(client)) => Self::open(truth).or_else(|_| Self::open(client)),
            (Some(path), None) | (None, Some(path)) => Self::open(path),
            (None, None) => Err(Error::NotAReplay),
        }
    }

    /// Remove a replay: every file of its match, so no older copy takes its
    /// place. Never waits for a write.
    pub fn delete(&self, entry: &ReplayEntry) {
        let copies: Vec<_> = files(&self.dir)
            .filter(|file| file.match_id == entry.match_id)
            .map(|file| file.path)
            .collect();
        remove(copies.iter());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citronad_replay::{Frame, Writer};

    fn file(match_id: u64, date: u64, kind: Kind) -> Vec<u8> {
        track(match_id, date, kind, 1)
    }

    fn track(match_id: u64, date: u64, kind: Kind, ticks: u32) -> Vec<u8> {
        let mut writer = Writer::new(60.0);
        for tick in 0..ticks {
            writer.push(tick, 0, Frame::default(), Vec::new(), Vec::new());
        }
        writer.finish(Summary {
            match_id,
            date,
            kind,
            tick_hz: 60.0,
            ..Summary::default()
        })
    }

    #[test]
    fn a_replay_is_its_two_files_and_only_the_newest_are_kept() {
        let dir = std::env::temp_dir().join(format!("citronad-replays-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = ReplayStore::new(dir.clone());
        for i in 0..KEEP as u64 + 1 {
            store.save(file(i, 1_000 + i, Kind::Client));
            store.flush();
            store.save_received(file(i, 900 + i, Kind::Truth), i);
            store.flush();
        }
        // Not the announced match: refused.
        store.save_received(file(999, 5_000, Kind::Truth), 998);
        store.flush();

        let list = store.list();
        assert_eq!(list.len(), KEEP);
        assert_eq!(list[0].match_id, KEEP as u64);
        assert!(list.iter().all(|e| e.match_id != 0), "the oldest is gone");
        assert!(list[0].truth.is_some() && list[0].client.is_some());
        assert_eq!(store.load(&list[0]).unwrap().summary().kind, Kind::Truth);

        // A damaged truth file: the client's plays. Both damaged: unreadable.
        fs::write(list[0].truth.as_ref().unwrap(), b"junk").unwrap();
        assert_eq!(store.load(&list[0]).unwrap().summary().kind, Kind::Client);
        fs::write(list[0].client.as_ref().unwrap(), b"junk").unwrap();
        assert!(store.list()[0].summary.is_err());

        store.delete(&store.list()[0]);
        assert_eq!(store.list().len(), KEEP - 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_leaves_one_file_per_track_and_no_stale_part() {
        let dir = std::env::temp_dir().join(format!("citronad-copies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Copies and unfinished files left by earlier saves.
        for (saved_us, ticks) in [(1_000_000, 2), (2_000_000, 5)] {
            let name = file_name(7, Kind::Client, saved_us);
            fs::write(dir.join(name), track(7, 0, Kind::Client, ticks)).unwrap();
        }
        let part = |saved_us| {
            let name = file_name(8, Kind::Client, saved_us);
            dir.join(format!("{name}.part"))
        };
        let (stale, fresh) = (part(1), part(now_us()));
        fs::write(&stale, b"half").unwrap();
        fs::write(&fresh, b"half").unwrap();

        let store = ReplayStore::new(dir.clone());
        // A shorter rejoin: the longest stays, dated by the first save.
        store.save(track(7, 0, Kind::Client, 3));
        store.flush();
        assert_eq!(files(&dir).count(), 1);
        let entry = store.list().remove(0);
        assert_eq!(entry.saved, 1);
        assert_eq!(entry.summary.as_ref().unwrap().ticks, 5);
        assert!(!stale.exists());
        assert!(fresh.exists(), "another app may be writing it");

        // Deleting takes the copies no save has cleaned up yet.
        let name = file_name(7, Kind::Client, 3_000_000);
        fs::write(dir.join(name), file(7, 0, Kind::Client)).unwrap();
        store.delete(&store.list()[0]);
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
