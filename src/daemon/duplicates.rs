//! A link an AI asks for that the user already has (spec MCP2a, section 6).

use super::core::DaemonState;
use crate::ipc::protocol::{DownloadStatus, Found};
use url::Url;

/// The same link, the part after `#` aside (it never reaches the server).
pub fn same_link(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Ok(mut a), Ok(mut b)) => {
            a.set_fragment(None);
            b.set_fragment(None);
            a == b
        }
        _ => a == b,
    }
}

/// The newest completed download of `url` whose file still exists.
pub fn already_have(state: &DaemonState, url: &str) -> Option<Found> {
    state
        .downloads
        .values()
        .filter_map(|task| {
            let task = task.lock().unwrap();
            let path = task.output.clone()?;
            let found = task.status == DownloadStatus::Completed
                && same_link(&task.url, url)
                && path.is_file();
            found.then(|| Found {
                id: task.id.clone(),
                path,
                size_bytes: task.total_bytes,
                quality: task.quality_text.clone(),
            })
        })
        .max_by_key(|found| id_number(&found.id))
}

/// 7 for `dl_7`: later downloads have bigger numbers.
pub(super) fn id_number(id: &str) -> u64 {
    id.rsplit('_')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_after_the_hash_is_ignored() {
        assert!(same_link("https://a.example/x#1", "https://a.example/x"));
    }

    #[test]
    fn another_query_is_another_link() {
        assert!(!same_link(
            "https://a.example/x?a=1",
            "https://a.example/x?a=2"
        ));
    }

    #[test]
    fn links_that_are_not_urls_compare_as_text() {
        assert!(same_link("not a link", "not a link"));
        assert!(!same_link("not a link", "not a link either"));
    }
}
