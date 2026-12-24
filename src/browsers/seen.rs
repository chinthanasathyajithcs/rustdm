//! When each browser's extension last talked to rustdm. The browser starts
//! rdm as the extension's host; that rdm leaves a note here, and the dashboard
//! reads it to say which browsers are connected.

use super::Browser;
use crate::nmhost::origin::BUNDLED_EXTENSION_ID;
use crate::state::write_atomic;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// The folder of notes in rustdm's data folder, one file per browser.
const FOLDER: &str = "browsers";
/// The extension's panel talks to rustdm every second or two; a note this
/// fresh is left as it is.
const WRITE_EVERY_SECS: u64 = 60;

/// The last time a browser's extension talked to rustdm.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// The extension's ID: the one that comes with rustdm, or the store's.
    pub extension: String,
    /// Unix seconds.
    pub last_seen: u64,
}

impl Seen {
    /// It was the extension that comes with rustdm, not the store's.
    pub fn is_bundled(&self) -> bool {
        self.extension == BUNDLED_EXTENSION_ID
    }
}

fn note_path(data_dir: &Path, browser: Browser) -> PathBuf {
    data_dir
        .join(FOLDER)
        .join(format!("{}.json", browser.key()))
}

/// Note that `extension` in `browser` talked to rustdm at `now`.
pub fn mark(data_dir: &Path, browser: Browser, extension: &str, now: u64) -> io::Result<()> {
    let recent = load(data_dir, browser)
        .is_some_and(|s| s.extension == extension && now.abs_diff(s.last_seen) < WRITE_EVERY_SECS);
    if recent {
        return Ok(());
    }
    let path = note_path(data_dir, browser);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let note = Seen {
        extension: extension.to_string(),
        last_seen: now,
    };
    write_atomic(&path, &serde_json::to_vec(&note)?)
}

/// What was last noted for `browser`; `None` when nothing readable was.
pub fn load(data_dir: &Path, browser: Browser) -> Option<Seen> {
    serde_json::from_slice(&std::fs::read(note_path(data_dir, browser)).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(extension: &str, last_seen: u64) -> Option<Seen> {
        Some(Seen {
            extension: extension.to_string(),
            last_seen,
        })
    }

    #[test]
    fn each_browser_is_noted_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("not made yet");
        assert_eq!(load(&data, Browser::Chrome), None);
        mark(&data, Browser::Chrome, "aaaa", 1_000).unwrap();
        assert_eq!(load(&data, Browser::Chrome), seen("aaaa", 1_000));
        assert_eq!(load(&data, Browser::Edge), None);
    }

    /// The panel asks every 1.5 s while it is open; that is not a write each time.
    #[test]
    fn the_note_is_rewritten_once_a_minute_at_most() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), Browser::Edge, "aaaa", 1_000).unwrap();
        mark(dir.path(), Browser::Edge, "aaaa", 1_059).unwrap();
        assert_eq!(load(dir.path(), Browser::Edge), seen("aaaa", 1_000));
        mark(dir.path(), Browser::Edge, "aaaa", 1_060).unwrap();
        assert_eq!(load(dir.path(), Browser::Edge), seen("aaaa", 1_060));
    }

    #[test]
    fn another_extension_is_noted_at_once() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), Browser::Edge, "aaaa", 1_000).unwrap();
        mark(dir.path(), Browser::Edge, "bbbb", 1_001).unwrap();
        assert_eq!(load(dir.path(), Browser::Edge), seen("bbbb", 1_001));
    }

    #[test]
    fn a_clock_set_back_or_a_broken_note_does_not_stop_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        mark(dir.path(), Browser::Chrome, "aaaa", 9_000).unwrap();
        mark(dir.path(), Browser::Chrome, "aaaa", 1_000).unwrap();
        assert_eq!(load(dir.path(), Browser::Chrome), seen("aaaa", 1_000));
        let note = std::fs::read_dir(dir.path().join("browsers"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        std::fs::write(note.path(), "{ broken").unwrap();
        assert_eq!(load(dir.path(), Browser::Chrome), None);
        mark(dir.path(), Browser::Chrome, "aaaa", 1_001).unwrap();
        assert_eq!(load(dir.path(), Browser::Chrome), seen("aaaa", 1_001));
    }
}
