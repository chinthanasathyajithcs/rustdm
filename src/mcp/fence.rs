//! Claude sees and controls only the downloads it added (spec MCP1, 5.2), as
//! the browser host does for the browser's.

use crate::ipc::protocol::{AddedBy, DownloadSummary};

/// How many downloads `list` shows.
pub const LIST_LIMIT: usize = 50;

pub fn is_ai(d: &DownloadSummary) -> bool {
    d.added_by == Some(AddedBy::Ai)
}

/// The AI's downloads, newest first, at most `LIST_LIMIT`.
pub fn ai_only(list: Vec<DownloadSummary>) -> Vec<DownloadSummary> {
    let mut mine: Vec<DownloadSummary> = list.into_iter().filter(is_ai).collect();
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
