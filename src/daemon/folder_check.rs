//! Checking that a download folder can be used before anything is queued in it.

use crate::folder_guard;
use crate::ipc::protocol::RpcError;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Why a folder can't take downloads.
#[derive(Debug)]
pub enum FolderProblem {
    NotFullPath,
    NotAFolder,
    /// No part of the path exists, not even its root: on Windows, a drive
    /// letter or network share that isn't there.
    NoSuchDrive,
    CantWrite(io::Error),
    /// Windows Security keeps rustdm out (see `folder_guard`). `restart`: the
    /// user has allowed rustdm since, and it only has to start again.
    Blocked {
        folder: PathBuf,
        restart: bool,
    },
}

impl fmt::Display for FolderProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FolderProblem::NotFullPath => f.write_str("must be a full path"),
            FolderProblem::NotAFolder => f.write_str("is a file, not a folder"),
            FolderProblem::NoSuchDrive => {
                f.write_str("is on a drive or network share that can't be found")
            }
            FolderProblem::CantWrite(e) => write!(f, "can't write there ({e})"),
            FolderProblem::Blocked { folder, restart } => f.write_str(&if *restart {
                folder_guard::restart_message(folder)
            } else {
                folder_guard::blocked_message(folder)
            }),
        }
    }
}

/// `folder` must be a full path. A missing folder is made when a download
/// starts, so the closest part of it that exists must be a folder the daemon
/// can write in.
pub fn check_folder(folder: &Path) -> Result<(), FolderProblem> {
    if !folder.is_absolute() {
        return Err(FolderProblem::NotFullPath);
    }
    let Some(existing) = folder.ancestors().find(|p| p.exists()) else {
        return Err(FolderProblem::NoSuchDrive);
    };
    if !existing.is_dir() {
        return Err(FolderProblem::NotAFolder);
    }
    probe_write(existing).map_err(|e| {
        if folder_guard::is_block(&e) {
            FolderProblem::Blocked {
                folder: folder.to_path_buf(),
                restart: folder_guard::a_new_rustdm_may_write(existing),
            }
        } else {
            FolderProblem::CantWrite(e)
        }
    })
}

/// The error for a folder Windows Security keeps rustdm out of; the same one
/// wherever a folder is picked, so every client can tell it apart.
pub fn blocked_error(problem: &FolderProblem) -> Option<RpcError> {
    match problem {
        FolderProblem::Blocked { folder, restart } => Some(RpcError::folder_blocked(
            folder,
            *restart,
            problem.to_string(),
        )),
        _ => None,
    }
}

/// Whether this process may write in `folder`, for `rdm can-write`.
pub fn can_write(folder: &Path) -> bool {
    probe_write(folder).is_ok()
}

/// Create and remove an empty file in `folder`. Each probe has its own name,
/// so two checks running at once never remove each other's file.
fn probe_write(folder: &Path) -> io::Result<()> {
    probe_write_with(folder, |probe| std::fs::remove_file(probe))
}

/// `probe_write`, removing the probe file with `remove`. Creating the file is
/// the test; a file that can't be removed straight away (an antivirus or sync
/// client holding it on Windows) leaves the folder writable, so that is only
/// logged.
fn probe_write_with(folder: &Path, remove: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let probe = folder.join(format!(".rdm-write-test-{}-{n}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    if let Err(e) = remove(&probe) {
        tracing::warn!(
            "Could not remove the write test file {}: {e}",
            probe.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::CODE_FOLDER_BLOCKED;

    #[test]
    fn a_probe_file_that_cannot_be_removed_still_counts_as_writable() {
        let dir = tempfile::tempdir().unwrap();
        let held = |_: &Path| Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"));
        assert!(probe_write_with(dir.path(), held).is_ok());
    }

    #[test]
    fn a_blocked_folder_has_its_own_error_that_says_if_a_restart_is_enough() {
        for restart in [false, true] {
            let problem = FolderProblem::Blocked {
                folder: PathBuf::from("Pictures"),
                restart,
            };
            let err = blocked_error(&problem).expect("its own error");
            assert_eq!(err.code, CODE_FOLDER_BLOCKED);
            assert!(err.message.contains("Windows Security"), "{}", err.message);
            let data = err.data.unwrap();
            assert_eq!(data["path"], "Pictures");
            assert_eq!(data["restart"], restart);
        }
        assert!(blocked_error(&FolderProblem::NotAFolder).is_none());
    }

    #[test]
    fn a_folder_that_can_be_written_says_so() {
        let dir = tempfile::tempdir().unwrap();
        assert!(can_write(dir.path()));
        assert!(!can_write(&dir.path().join("gone")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_that_cannot_take_a_new_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone");
        // Creating inside a folder that isn't there fails like a refused write.
        assert!(probe_write_with(&missing, |p| std::fs::remove_file(p)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_on_a_drive_that_does_not_exist_is_rejected() {
        let free = ('D'..='Z')
            .rev()
            .find(|d| !Path::new(&format!("{d}:\\")).exists())
            .expect("every drive letter is in use");
        let folder = std::path::PathBuf::from(format!("{free}:\\Downloads"));
        let problem = check_folder(&folder).unwrap_err();
        assert!(matches!(problem, FolderProblem::NoSuchDrive), "{problem}");
        assert_eq!(
            problem.to_string(),
            "is on a drive or network share that can't be found"
        );
    }
}
