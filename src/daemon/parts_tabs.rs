//! Parts opened as tabs (N1f B): numbered parts on pages only the user's
//! browser can open (a file host's button, a browser check). rdmd keeps the
//! list; the extension opens a few pages at a time as tabs, the user presses
//! each site's download button, and the download caught from such a tab goes
//! straight to the set's folder. Then the extension closes that tab and asks
//! for the next page. Kept in memory: a restart of rdmd forgets the lists.

use crate::ipc::protocol::{AddedBy, PartsSummary};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use url::Url;

/// Most lists kept; the oldest goes first.
const MAX_LISTS: usize = 10;
/// Most pages in one list.
pub const MAX_PART_PAGES: usize = 500;
/// A page opened this long ago without a download is offered again (its tab
/// was closed, or the site gave nothing).
pub const REOPEN_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
enum PageState {
    Waiting,
    Open(Instant),
    Caught(String),
}

#[derive(Debug, Clone)]
struct PartPage {
    /// The page, without what follows its `#`.
    url: String,
    state: PageState,
}

#[derive(Debug, Clone)]
struct PartsList {
    id: String,
    name: String,
    folder: PathBuf,
    pages: Vec<PartPage>,
    added_by: Option<AddedBy>,
    ai_app: Option<String>,
}

/// Where a download caught from one of the pages goes, and who it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartCatch {
    pub list: String,
    pub page: String,
    pub folder: PathBuf,
    pub added_by: Option<AddedBy>,
    pub ai_app: Option<String>,
}

/// A new list: its name, its folder, its pages in part order, and who asked.
pub struct NewParts {
    pub name: String,
    pub folder: PathBuf,
    pub pages: Vec<String>,
    pub added_by: Option<AddedBy>,
    pub ai_app: Option<String>,
}

#[derive(Debug, Default)]
pub struct PartsTabs {
    lists: Vec<PartsList>,
    made: u64,
}

impl PartsTabs {
    /// Keep a new list; a list for the same folder is replaced.
    pub fn start(&mut self, new: NewParts) -> PartsSummary {
        self.made += 1;
        let list = PartsList {
            id: format!("parts_{}", self.made),
            name: new.name,
            pages: new
                .pages
                .iter()
                .take(MAX_PART_PAGES)
                .map(|url| PartPage {
                    url: page_key(url),
                    state: PageState::Waiting,
                })
                .collect(),
            folder: new.folder,
            added_by: new.added_by,
            ai_app: new.ai_app,
        };
        self.lists.retain(|l| l.folder != list.folder);
        self.lists.push(list);
        while self.lists.len() > MAX_LISTS {
            self.lists.remove(0);
        }
        summary(self.lists.last().expect("just pushed"))
    }

    /// Up to `want` pages of list `id` to open now, marked open: waiting ones
    /// first, then ones opened `REOPEN_AFTER` ago without a download.
    pub fn next(&mut self, id: &str, want: usize, now: Instant) -> Option<Vec<String>> {
        let list = self.lists.iter_mut().find(|l| l.id == id)?;
        let stale = |state: &PageState| matches!(state, PageState::Open(at) if now.saturating_duration_since(*at) >= REOPEN_AFTER);
        let mut chosen = Vec::new();
        for pass in [false, true] {
            for page in list.pages.iter_mut() {
                if chosen.len() >= want {
                    break;
                }
                let pick = if pass {
                    stale(&page.state)
                } else {
                    page.state == PageState::Waiting
                };
                if pick {
                    page.state = PageState::Open(now);
                    chosen.push(page.url.clone());
                }
            }
        }
        Some(chosen)
    }

    /// The list a download caught from `page` belongs to, if `page` is one of
    /// a list's pages not yet caught.
    pub fn catch(&self, page: &str) -> Option<PartCatch> {
        let key = page_key(page);
        self.lists.iter().rev().find_map(|list| {
            list.pages
                .iter()
                .find(|p| p.url == key && !matches!(p.state, PageState::Caught(_)))
                .map(|p| PartCatch {
                    list: list.id.clone(),
                    page: p.url.clone(),
                    folder: list.folder.clone(),
                    added_by: list.added_by,
                    ai_app: list.ai_app.clone(),
                })
        })
    }

    /// Note that `page` of list `id` gave download `download_id`.
    pub fn caught(&mut self, id: &str, page: &str, download_id: &str) {
        let Some(list) = self.lists.iter_mut().find(|l| l.id == id) else {
            return;
        };
        if let Some(p) = list.pages.iter_mut().find(|p| p.url == page) {
            p.state = PageState::Caught(download_id.to_string());
        }
    }

    pub fn cancel(&mut self, id: &str) -> bool {
        let before = self.lists.len();
        self.lists.retain(|l| l.id != id);
        self.lists.len() != before
    }

    /// Every list, newest last.
    pub fn summaries(&self) -> Vec<PartsSummary> {
        self.lists.iter().map(summary).collect()
    }
}

fn summary(list: &PartsList) -> PartsSummary {
    let count = |f: fn(&PageState) -> bool| list.pages.iter().filter(|p| f(&p.state)).count();
    PartsSummary {
        id: list.id.clone(),
        name: list.name.clone(),
        folder: list.folder.clone(),
        total: list.pages.len(),
        caught: count(|s| matches!(s, PageState::Caught(_))),
        open: count(|s| matches!(s, PageState::Open(_))),
        downloads: list
            .pages
            .iter()
            .filter_map(|p| match &p.state {
                PageState::Caught(id) => Some(id.clone()),
                _ => None,
            })
            .collect(),
        for_ai: list.added_by == Some(AddedBy::Ai),
    }
}

/// A page without what follows its `#`, as browsers send it as a Referer.
pub fn page_key(page: &str) -> String {
    match Url::parse(page.trim()) {
        Ok(mut url) => {
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => page.trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list_of(n: usize) -> NewParts {
        NewParts {
            name: "Game.part*.rar".to_string(),
            folder: PathBuf::from("/d/Game"),
            pages: (1..=n)
                .map(|i| format!("https://h.example/f/{i}#Game.part{i:02}.rar"))
                .collect(),
            added_by: Some(AddedBy::Ai),
            ai_app: Some("Claude".to_string()),
        }
    }

    #[test]
    fn pages_are_given_out_a_few_at_a_time_in_order() {
        let mut parts = PartsTabs::default();
        let id = parts.start(list_of(5)).id;
        let now = Instant::now();
        assert_eq!(
            parts.next(&id, 3, now).unwrap(),
            [
                "https://h.example/f/1",
                "https://h.example/f/2",
                "https://h.example/f/3"
            ]
        );
        assert_eq!(
            parts.next(&id, 3, now).unwrap(),
            ["https://h.example/f/4", "https://h.example/f/5"]
        );
        assert!(parts.next(&id, 3, now).unwrap().is_empty(), "all open");
        assert!(parts.next("parts_99", 3, now).is_none());
    }

    #[test]
    fn a_page_opened_long_ago_without_a_download_is_offered_again() {
        let mut parts = PartsTabs::default();
        let id = parts.start(list_of(2)).id;
        let start = Instant::now();
        parts.next(&id, 2, start);
        let catch = parts.catch("https://h.example/f/1").unwrap();
        parts.caught(&id, &catch.page, "dl_1");
        assert!(parts
            .next(&id, 3, start + REOPEN_AFTER / 2)
            .unwrap()
            .is_empty());
        assert_eq!(
            parts.next(&id, 3, start + REOPEN_AFTER).unwrap(),
            ["https://h.example/f/2"],
            "part 1 was caught; part 2 is offered again"
        );
    }

    #[test]
    fn a_download_from_a_page_goes_to_its_list_once() {
        let mut parts = PartsTabs::default();
        let summary = parts.start(list_of(3));
        let catch = parts.catch("https://h.example/f/2#whatever").unwrap();
        assert_eq!(catch.list, summary.id);
        assert_eq!(catch.folder, PathBuf::from("/d/Game"));
        assert_eq!(catch.added_by, Some(AddedBy::Ai));
        assert_eq!(catch.ai_app.as_deref(), Some("Claude"));
        parts.caught(&catch.list, &catch.page, "dl_7");
        assert!(
            parts.catch("https://h.example/f/2").is_none(),
            "caught once"
        );
        assert!(parts.catch("https://other.example/").is_none());

        let summary = &parts.summaries()[0];
        assert_eq!((summary.total, summary.caught), (3, 1));
        assert_eq!(summary.downloads, ["dl_7"]);
        assert!(summary.for_ai);
    }

    #[test]
    fn a_new_list_for_the_same_folder_replaces_the_old_and_lists_are_capped() {
        let mut parts = PartsTabs::default();
        let first = parts.start(list_of(1)).id;
        let second = parts.start(list_of(2)).id;
        assert_ne!(first, second);
        assert_eq!(parts.summaries().len(), 1);
        for n in 0..MAX_LISTS + 2 {
            parts.start(NewParts {
                folder: PathBuf::from(format!("/d/{n}")),
                ..list_of(1)
            });
        }
        assert_eq!(parts.summaries().len(), MAX_LISTS);
        assert!(parts.cancel(&parts.summaries()[0].id.clone()));
    }
}
