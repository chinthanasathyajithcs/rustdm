//! What AI apps did through rustdm (spec MCP2b, section 6): the newest
//! `ACTIVITY_LIMIT` entries, kept in `activity.json` beside the queue.

use crate::daemon::ai_rules::is_invisible;
use crate::ipc::protocol::ActivityEntry;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// The most entries kept; older ones drop off.
pub const ACTIVITY_LIMIT: usize = 500;
pub const ACTIVITY_FILE_NAME: &str = "activity.json";
/// Where a file that can't be read is moved, so a fresh log can start.
const DAMAGED_FILE_NAME: &str = "activity.json.bad";
/// The first this many characters of a name are kept.
pub const NAME_CHARS: usize = 200;

/// The log, oldest first, saved after every new entry when it has a file.
#[derive(Debug, Default)]
pub struct ActivityLog {
    entries: VecDeque<ActivityEntry>,
    path: Option<PathBuf>,
}

impl ActivityLog {
    /// A log that is never saved.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The log saved in `dir`. A file that can't be read is set aside as
    /// `activity.json.bad` and the log starts empty: rdmd starts anyway.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(ACTIVITY_FILE_NAME);
        let entries = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<ActivityEntry>>(&bytes) {
                Ok(entries) => entries.into(),
                Err(e) => {
                    set_aside(&path, &dir.join(DAMAGED_FILE_NAME), &e);
                    VecDeque::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => VecDeque::new(),
            Err(e) => {
                tracing::warn!(
                    "can't read {}: {e}; the AI activity starts empty",
                    path.display()
                );
                VecDeque::new()
            }
        };
        Self {
            entries,
            path: Some(path),
        }
    }

    /// Add `entry`, dropping the oldest past the limit, and save. A save that
    /// fails is only logged: nothing waits on this log.
    pub fn push(&mut self, entry: ActivityEntry) {
        self.entries.push_back(entry);
        while self.entries.len() > ACTIVITY_LIMIT {
            self.entries.pop_front();
        }
        let Some(path) = &self.path else { return };
        let saved = serde_json::to_vec(&self.entries)
            .map_err(std::io::Error::other)
            .and_then(|bytes| crate::state::write_atomic(path, &bytes));
        if let Err(e) = saved {
            tracing::warn!("couldn't save the AI activity to {}: {e}", path.display());
        }
    }

    pub fn newest_first(&self) -> Vec<ActivityEntry> {
        self.entries.iter().rev().cloned().collect()
    }
}

fn set_aside(path: &Path, bad: &Path, why: &serde_json::Error) {
    let _ = std::fs::remove_file(bad);
    match std::fs::rename(path, bad) {
        Ok(()) => tracing::warn!(
            "{} couldn't be read ({why}); kept as {} and started a new AI activity log",
            path.display(),
            bad.display()
        ),
        Err(e) => tracing::warn!(
            "{} couldn't be read ({why}) or set aside: {e}",
            path.display()
        ),
    }
}

/// A name fit to show: no control characters or invisible marks, trimmed,
/// the first `NAME_CHARS` characters.
pub fn shown_name(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    kept.trim().chars().take(NAME_CHARS).collect()
}

/// What to call a link no download was made for: its last path part, else
/// its host, else the link itself.
pub fn link_name(link: &str) -> String {
    let name = match url::Url::parse(link) {
        Ok(url) => url
            .path_segments()
            .and_then(|mut parts| parts.rfind(|p| !p.is_empty()).map(str::to_string))
            .or_else(|| url.host_str().map(str::to_string))
            .unwrap_or_else(|| link.to_string()),
        Err(_) => link.to_string(),
    };
    shown_name(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{ActivityAction, ActivityEntry};

    fn entry(n: u64) -> ActivityEntry {
        ActivityEntry {
            at_ms: n,
            app: Some("codex".to_string()),
            action: ActivityAction::Added,
            download_id: Some(format!("dl_{n}")),
            name: format!("file{n}.bin"),
            size_bytes: Some(n),
        }
    }

    #[test]
    fn keeps_the_newest_500() {
        let mut log = ActivityLog::in_memory();
        for n in 0..=ACTIVITY_LIMIT as u64 {
            log.push(entry(n));
        }
        let all = log.newest_first();
        assert_eq!(all.len(), ACTIVITY_LIMIT);
        assert_eq!(all.last().unwrap().at_ms, 1, "the oldest went");
    }

    #[test]
    fn lists_newest_first() {
        let mut log = ActivityLog::in_memory();
        log.push(entry(1));
        log.push(entry(2));
        let at: Vec<u64> = log.newest_first().iter().map(|e| e.at_ms).collect();
        assert_eq!(at, vec![2, 1]);
    }

    #[test]
    fn comes_back_after_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::open(dir.path());
        log.push(entry(7));
        let again = ActivityLog::open(dir.path());
        assert_eq!(again.newest_first(), vec![entry(7)]);
    }

    #[test]
    fn no_file_is_an_empty_log() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ActivityLog::open(dir.path()).newest_first().is_empty());
    }

    #[test]
    fn a_damaged_file_becomes_bad_and_the_log_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ACTIVITY_FILE_NAME), "not json").unwrap();
        let log = ActivityLog::open(dir.path());
        assert!(log.newest_first().is_empty());
        let bad = dir.path().join("activity.json.bad");
        assert_eq!(std::fs::read_to_string(bad).unwrap(), "not json");
        assert!(!dir.path().join(ACTIVITY_FILE_NAME).exists());
    }

    #[test]
    fn a_file_that_is_not_a_list_is_damaged_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ACTIVITY_FILE_NAME), "{}").unwrap();
        assert!(ActivityLog::open(dir.path()).newest_first().is_empty());
        assert!(dir.path().join("activity.json.bad").exists());
    }

    #[test]
    fn a_save_that_fails_still_keeps_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::open(dir.path());
        // A folder where the file goes: the write fails.
        std::fs::create_dir(dir.path().join(ACTIVITY_FILE_NAME)).unwrap();
        log.push(entry(3));
        assert_eq!(log.newest_first(), vec![entry(3)]);
    }

    #[test]
    fn link_name_takes_the_last_path_part() {
        assert_eq!(link_name("https://h.example/a/b.zip?x=1"), "b.zip");
        assert_eq!(link_name("https://h.example/a/dir/"), "dir");
    }

    #[test]
    fn link_name_falls_back_to_the_host() {
        assert_eq!(link_name("https://h.example/"), "h.example");
        assert_eq!(link_name("not a link"), "not a link");
    }

    #[test]
    fn shown_name_drops_hidden_marks_and_cuts_at_200() {
        assert_eq!(shown_name("  a\u{202E}b\u{0007}c  "), "abc");
        assert_eq!(shown_name(&"x".repeat(300)).chars().count(), NAME_CHARS);
    }
}
