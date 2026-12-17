//! Persistent transcript history.
//!
//! Each session is one JSON-lines file under the history directory:
//!
//! ```text
//! <history>/<session-id>.jsonl
//! ```
//!
//! One line per finalized entry. Appending is crash safe (a torn last line is
//! skipped on read), and retention deletes whole sessions, oldest first.

use std::{
    io::{BufRead, Write as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    history::{FinalTranscriptEntry, TranscriptHistory},
    ids::SessionId,
};

/// File extension for persisted sessions.
pub const HISTORY_EXTENSION: &str = "jsonl";

/// Why history could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("the history file could not be read: {0}")]
    Read(String),
    #[error("the history file could not be written: {0}")]
    Write(String),
}

/// Summary of one persisted session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub session_id: SessionId,
    pub path: PathBuf,
    pub entries: usize,
    pub bytes: u64,
    /// Last modification time, used for retention ordering.
    pub modified: SystemTime,
}

impl SessionRecord {
    /// Modification time in milliseconds since the Unix epoch (`0` when the
    /// clock is before the epoch).
    pub fn modified_ms(&self) -> u64 {
        self.modified
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }
}

/// How long finalized transcripts are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Retention {
    /// Keep everything until the user deletes it.
    #[default]
    Forever,
    /// Delete sessions last modified more than this long ago.
    OlderThan(Duration),
    /// Keep only the most recent N sessions.
    LatestSessions(usize),
}

/// Directory-backed history store.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    dir: PathBuf,
    retention: Retention,
}

impl HistoryStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            retention: Retention::Forever,
        }
    }

    pub fn with_retention(mut self, retention: Retention) -> Self {
        self.retention = retention;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn retention(&self) -> Retention {
        self.retention
    }

    fn path_for(&self, session: &SessionId) -> PathBuf {
        self.dir.join(format!("{session}.{HISTORY_EXTENSION}"))
    }

    /// Append one finalized entry to its session file.
    pub fn append(&self, entry: &FinalTranscriptEntry) -> Result<(), HistoryError> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|error| HistoryError::Write(error.to_string()))?;
        let line =
            serde_json::to_string(entry).map_err(|error| HistoryError::Write(error.to_string()))?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path_for(&entry.session_id))
            .map_err(|error| HistoryError::Write(error.to_string()))?;
        writeln!(file, "{line}").map_err(|error| HistoryError::Write(error.to_string()))
    }

    /// Load one session into an in-memory history.
    pub fn load_session(&self, session: &SessionId) -> Result<TranscriptHistory, HistoryError> {
        let path = self.path_for(session);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(TranscriptHistory::new())
            }
            Err(error) => return Err(HistoryError::Read(error.to_string())),
        };
        let mut history = TranscriptHistory::new();
        for line in std::io::BufReader::new(file).lines() {
            let line = line.map_err(|error| HistoryError::Read(error.to_string()))?;
            if line.trim().is_empty() {
                continue;
            }
            // A torn final line after a crash is skipped, not fatal.
            if let Ok(entry) = serde_json::from_str::<FinalTranscriptEntry>(&line) {
                history.push(entry);
            }
        }
        Ok(history)
    }

    /// Every persisted session, newest first.
    pub fn sessions(&self) -> Result<Vec<SessionRecord>, HistoryError> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(HistoryError::Read(error.to_string())),
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some(HISTORY_EXTENSION) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let metadata = entry.metadata().ok();
            let bytes = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = metadata
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            let entries = std::fs::read_to_string(&path)
                .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
                .unwrap_or(0);
            records.push(SessionRecord {
                session_id: SessionId::new(stem),
                path,
                entries,
                bytes,
                modified,
            });
        }
        records.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
        Ok(records)
    }

    /// Total bytes used by history files.
    pub fn total_bytes(&self) -> Result<u64, HistoryError> {
        Ok(self.sessions()?.iter().map(|session| session.bytes).sum())
    }

    /// Delete one session's file.
    pub fn delete_session(&self, session: &SessionId) -> Result<bool, HistoryError> {
        match std::fs::remove_file(self.path_for(session)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(HistoryError::Write(error.to_string())),
        }
    }

    /// Delete every session file.
    pub fn delete_all(&self) -> Result<usize, HistoryError> {
        let sessions = self.sessions()?;
        let mut removed = 0;
        for session in sessions {
            if self.delete_session(&session.session_id)? {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Apply the configured retention policy, returning the deleted sessions.
    pub fn prune(&self, now: SystemTime) -> Result<Vec<SessionId>, HistoryError> {
        let sessions = self.sessions()?;
        let doomed: Vec<&SessionRecord> = match self.retention {
            Retention::Forever => Vec::new(),
            Retention::OlderThan(max_age) => sessions
                .iter()
                .filter(|session| {
                    now.duration_since(session.modified)
                        .map(|age| age > max_age)
                        .unwrap_or(false)
                })
                .collect(),
            Retention::LatestSessions(keep) => sessions.iter().skip(keep).collect(),
        };
        let mut removed = Vec::new();
        for session in doomed {
            if self.delete_session(&session.session_id)? {
                removed.push(session.session_id.clone());
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ids::SegmentId, language::Language};

    fn entry(session: &str, segment: u64, text: &str) -> FinalTranscriptEntry {
        FinalTranscriptEntry {
            session_id: SessionId::new(session),
            segment_id: SegmentId::new(segment),
            language: Some(Language::English),
            start: Duration::from_millis(segment * 1_000),
            end: Duration::from_millis(segment * 1_000 + 800),
            original: "hello".into(),
            vietnamese: text.into(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mox-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn entries_round_trip_per_session() {
        let dir = temp_dir("roundtrip");
        let store = HistoryStore::new(&dir);
        store.append(&entry("s1", 1, "một")).expect("append");
        store.append(&entry("s1", 2, "hai")).expect("append");
        store.append(&entry("s2", 1, "ba")).expect("append");

        let session = store.load_session(&SessionId::new("s1")).expect("load");
        assert_eq!(session.len(), 2);
        assert_eq!(session.entries()[1].vietnamese, "hai");
        assert_eq!(store.sessions().expect("list").len(), 2);
        assert!(store.total_bytes().expect("bytes") > 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_session_is_empty_not_an_error() {
        let dir = temp_dir("missing");
        let store = HistoryStore::new(&dir);
        let session = store.load_session(&SessionId::new("none")).expect("load");
        assert!(session.is_empty());
        assert!(store.sessions().expect("list").is_empty());
    }

    #[test]
    fn torn_last_line_is_skipped() {
        let dir = temp_dir("torn");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = HistoryStore::new(&dir);
        store.append(&entry("s1", 1, "một")).expect("append");
        let path = dir.join("s1.jsonl");
        let mut text = std::fs::read_to_string(&path).expect("read");
        text.push_str("{\"session_id\":\"s1\",\"seg");
        std::fs::write(&path, text).expect("write");
        let session = store.load_session(&SessionId::new("s1")).expect("load");
        assert_eq!(session.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn deletion_removes_files() {
        let dir = temp_dir("delete");
        let store = HistoryStore::new(&dir);
        store.append(&entry("s1", 1, "một")).expect("append");
        store.append(&entry("s2", 1, "hai")).expect("append");
        assert!(store.delete_session(&SessionId::new("s1")).expect("delete"));
        assert!(!store.delete_session(&SessionId::new("s1")).expect("delete"));
        assert_eq!(store.delete_all().expect("all"), 1);
        assert!(store.sessions().expect("list").is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn retention_keeps_the_latest_sessions() {
        let dir = temp_dir("retention");
        let store = HistoryStore::new(&dir).with_retention(Retention::LatestSessions(1));
        for session in ["a", "b", "c"] {
            store.append(&entry(session, 1, "x")).expect("append");
            // Ensure distinct modification times for ordering.
            std::thread::sleep(Duration::from_millis(20));
        }
        let removed = store.prune(SystemTime::now()).expect("prune");
        assert_eq!(removed.len(), 2);
        let remaining = store.sessions().expect("list");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].session_id, SessionId::new("c"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn retention_by_age_removes_old_sessions() {
        let dir = temp_dir("retention-age");
        let store = HistoryStore::new(&dir);
        store.append(&entry("old", 1, "x")).expect("append");
        // Age the file one hour into the past.
        let path = dir.join("old.jsonl");
        let file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open");
        file.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .expect("set mtime");
        drop(file);
        let store = store.with_retention(Retention::OlderThan(Duration::from_secs(60)));
        let removed = store.prune(SystemTime::now()).expect("prune");
        assert_eq!(removed, vec![SessionId::new("old")]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
