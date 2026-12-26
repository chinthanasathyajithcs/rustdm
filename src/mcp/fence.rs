//! Claude controls only the downloads it added (spec MCP1, 5.2), as the browser
//! host does for the browser's. Of the user's own it may only change the speed,
//! while they are unfinished and the setting is on.

use crate::ipc::protocol::{AddedBy, DownloadStatus, DownloadSummary};

/// How many downloads `list` shows.
pub const LIST_LIMIT: usize = 50;

pub fn is_ai(d: &DownloadSummary) -> bool {
    d.added_by == Some(AddedBy::Ai)
}

/// A download of the user's that uses the internet now or soon.
pub fn users_unfinished(d: &DownloadSummary) -> bool {
    !is_ai(d) && matches!(d.status, DownloadStatus::Active | DownloadStatus::Queued)
}

/// The downloads `keep` picks, newest first, at most `LIST_LIMIT`.
pub fn newest(
    list: &[DownloadSummary],
    keep: fn(&DownloadSummary) -> bool,
) -> Vec<DownloadSummary> {
    let mut mine: Vec<DownloadSummary> = list.iter().filter(|d| keep(d)).cloned().collect();
    mine.sort_by_key(|d| std::cmp::Reverse(id_number(&d.id)));
    mine.truncate(LIST_LIMIT);
    mine
}

/// `dl_12` → 12; anything else sorts last.
fn id_number(id: &str) -> u64 {
    id.strip_prefix("dl_")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}
