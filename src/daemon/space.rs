//! Room on a drive for what is coming (N1d): its free space, and the bytes
//! still to arrive there from downloads that are not done.

use super::core::DaemonCore;
use crate::disk::{available_space, volume_label};
use crate::ipc::protocol::{DiskSpace, DiskSpaceParams, DownloadStatus, RpcError};
use std::collections::HashMap;
use std::path::PathBuf;

/// Still to come: it is not done and nobody has given up on it.
fn still_coming(status: DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Queued
            | DownloadStatus::Active
            | DownloadStatus::Pausing
            | DownloadStatus::Paused
            | DownloadStatus::Retrying
            | DownloadStatus::Waiting
    )
}

/// The drive a folder is on, in a form two folders can be compared by.
fn drive_of(folder: &std::path::Path) -> String {
    volume_label(folder).to_lowercase()
}

impl DaemonCore {
    /// `disk.space`: free bytes on `folder`'s drive and the bytes on their way there.
    pub fn disk_space(&self, p: DiskSpaceParams) -> Result<DiskSpace, RpcError> {
        let free_bytes = available_space(&p.folder).map_err(|e| {
            RpcError::invalid_path(&p.folder, &format!("can't read its free space: {e}"))
        })?;
        let coming: Vec<(PathBuf, u64)> = {
            let state = self.state.lock().unwrap();
            state
                .downloads
                .values()
                .filter_map(|t| {
                    let t = t.lock().unwrap();
                    let total = t.total_bytes.or(t.size_hint)?;
                    let left = total.saturating_sub(t.downloaded_bytes);
                    (still_coming(t.status) && left > 0).then(|| (t.directory.clone(), left))
                })
                .collect()
        };
        let drive = drive_of(&p.folder);
        let mut drives: HashMap<PathBuf, String> = HashMap::new();
        let incoming_bytes = coming
            .into_iter()
            .filter(|(dir, _)| {
                let theirs = drives.entry(dir.clone()).or_insert_with(|| drive_of(dir));
                *theirs == drive
            })
            .map(|(_, left)| left)
            .sum();
        Ok(DiskSpace {
            free_bytes,
            incoming_bytes,
        })
    }
}
