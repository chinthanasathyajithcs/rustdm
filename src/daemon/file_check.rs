//! The check of a finished AI download against the SHA-256 it came with
//! (spec MCP2a, section 5.3).

use super::DaemonCore;
use crate::daemon::task::TaskRecord;
use crate::engine::Outcome;
use crate::error::Error;
use crate::ipc::protocol::ChecksumState;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What `check_finished` shows while it hashes.
pub const CHECKING_STEP: &str = "Checking the file…";
/// How long before an unreadable file (an antivirus holding it, say) is tried once more.
pub const RECHECK_AFTER: Duration = Duration::from_secs(5);

/// How the finished file compares with the SHA-256 it came with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Matches,
    Differs,
    Unreadable(String),
}

/// Hash the file at `path` and compare it with `expected` (lower-case hex).
/// A set `stop` ends the read early (a pause or cancel).
pub fn compare(path: &Path, expected: &str, stop: &AtomicBool) -> Verdict {
    match crate::tools::checksum::sha256_file_until(path, stop) {
        Ok(actual) if actual == expected => Verdict::Matches,
        Ok(_) => Verdict::Differs,
        Err(e) => Verdict::Unreadable(e.to_string()),
    }
}

/// Test hooks for the check; the defaults are what rdmd runs with.
#[derive(Clone)]
pub struct CheckSettings {
    pub recheck_after: Duration,
    /// When set, the check waits for it before hashing. For tests.
    pub hold: Option<Arc<tokio::sync::Notify>>,
}

impl Default for CheckSettings {
    fn default() -> Self {
        Self {
            recheck_after: RECHECK_AFTER,
            hold: None,
        }
    }
}

impl DaemonCore {
    /// Wait this long before trying an unreadable file again. For tests.
    pub fn with_recheck_after(mut self, wait: Duration) -> Self {
        self.check.recheck_after = wait;
        self
    }

    /// Wait before hashing for `hold`. For tests.
    pub fn with_check_hold(mut self, hold: Arc<tokio::sync::Notify>) -> Self {
        self.check.hold = Some(hold);
        self
    }

    /// A finished download that came with a SHA-256 is hashed before it counts
    /// as completed; anything else passes through. A stop asked for while it
    /// hashes ends the check as `Cancelled`, the file left in place.
    pub(super) async fn check_finished(
        &self,
        record: &Arc<Mutex<TaskRecord>>,
        outcome: Result<Outcome, Error>,
        mut cancel: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Outcome, Error> {
        let (path, expected) = match (&outcome, record.lock().unwrap().sha256.clone()) {
            (Ok(Outcome::Completed { path, .. }), Some(expected)) => (path.clone(), expected),
            _ => return outcome,
        };
        {
            let mut task = record.lock().unwrap();
            task.step = Some(CHECKING_STEP.to_string());
            task.checksum = Some(ChecksumState::Checking);
            task.output = Some(path.clone());
        }
        self.persist();
        // Dropping the hash's future leaves its thread reading: this stops it.
        let stop = Arc::new(AtomicBool::new(false));
        let verdict = tokio::select! {
            verdict = self.hash_twice(&path, &expected, &stop) => verdict,
            Ok(_) = cancel.wait_for(|stop| *stop) => {
                stop.store(true, Ordering::Relaxed);
                record.lock().unwrap().step = None;
                return Err(Error::Cancelled);
            }
        };
        let mut task = record.lock().unwrap();
        task.step = None;
        match verdict {
            Verdict::Matches => {
                task.checksum = Some(ChecksumState::Verified);
                outcome
            }
            Verdict::Differs => {
                task.checksum = Some(ChecksumState::Mismatch);
                Err(Error::ChecksumMismatch { path })
            }
            Verdict::Unreadable(why) => {
                // Still to check: a resume hashes the file again, nothing more.
                Err(Error::CheckFailed(why))
            }
        }
    }

    /// `compare` off the async threads; an unreadable file gets one more try.
    async fn hash_twice(&self, path: &Path, expected: &str, stop: &Arc<AtomicBool>) -> Verdict {
        if let Some(hold) = &self.check.hold {
            hold.notified().await;
        }
        let first = hash_off_thread(path, expected, stop).await;
        if !matches!(first, Verdict::Unreadable(_)) {
            return first;
        }
        tokio::time::sleep(self.check.recheck_after).await;
        hash_off_thread(path, expected, stop).await
    }
}

async fn hash_off_thread(path: &Path, expected: &str, stop: &Arc<AtomicBool>) -> Verdict {
    let (path, expected, stop) = (path.to_path_buf(), expected.to_string(), stop.clone());
    tokio::task::spawn_blocking(move || compare(&path, &expected, &stop))
        .await
        .unwrap_or_else(|e| Verdict::Unreadable(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn file_of(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.bin");
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    #[test]
    fn the_right_hash_matches() {
        let (_dir, path) = file_of(b"abc");
        assert_eq!(
            compare(&path, ABC, &AtomicBool::new(false)),
            Verdict::Matches
        );
    }

    #[test]
    fn another_hash_differs() {
        let (_dir, path) = file_of(b"abc");
        assert_eq!(
            compare(&path, &"0".repeat(64), &AtomicBool::new(false)),
            Verdict::Differs
        );
    }

    #[test]
    fn a_missing_file_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let verdict = compare(&dir.path().join("gone.bin"), ABC, &AtomicBool::new(false));
        assert!(matches!(verdict, Verdict::Unreadable(_)), "{verdict:?}");
    }

    #[test]
    fn a_stopped_hash_ends_without_a_verdict_on_the_file() {
        let (_dir, path) = file_of(b"abc");
        let verdict = compare(&path, ABC, &AtomicBool::new(true));
        assert_eq!(verdict, Verdict::Unreadable("stopped".to_string()));
    }
}
