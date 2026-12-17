//! Pages as the user's browser showed them (the panel's "Find files on this
//! page"): kept a short while so that finding files on that page, from the
//! dashboard or an AI app, uses the links the browser saw instead of reading
//! the page again, which may show nothing (an encrypted paste, a page built
//! by scripts, a signed-in page). The same store keeps the last files
//! found on a page, so opening its parts as tabs needn't check them again.

use crate::find::links::PageLinks;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use url::Url;

/// How long a page the browser read is used.
pub const SEEN_FOR: Duration = Duration::from_secs(10 * 60);
/// Most pages kept; the oldest goes first.
const MAX_PAGES: usize = 20;

/// Pages as the browser showed them.
pub type SeenPages = Recent<PageLinks>;
/// The last files found on a page.
pub type FoundPages = Recent<crate::find::FoundFiles>;

/// Something about a page, kept for `SEEN_FOR`, at most `MAX_PAGES` pages.
#[derive(Debug)]
pub struct Recent<T> {
    pages: VecDeque<(String, Instant, T)>,
}

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self {
            pages: VecDeque::new(),
        }
    }
}

impl<T: Clone> Recent<T> {
    /// Keep `links` for `page`, replacing what was kept for it.
    pub fn remember(&mut self, page: &Url, links: T, now: Instant) {
        let key = key_of(page);
        self.pages.retain(|(k, ..)| *k != key);
        self.pages.push_back((key, now, links));
        while self.pages.len() > MAX_PAGES {
            self.pages.pop_front();
        }
    }

    /// The links kept for `page`, if the browser read it in the last
    /// `SEEN_FOR`.
    pub fn recall(&mut self, page: &Url, now: Instant) -> Option<T> {
        self.pages
            .retain(|(_, at, _)| now.saturating_duration_since(*at) < SEEN_FOR);
        let key = key_of(page);
        self.pages
            .iter()
            .find(|(k, ..)| *k == key)
            .map(|(.., links)| links.clone())
    }
}

/// The page without what follows its `#`: a paste's key, a place on the page.
fn key_of(page: &Url) -> String {
    let mut page = page.clone();
    page.set_fragment(None);
    page.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn titled(title: &str) -> PageLinks {
        PageLinks {
            title: Some(title.to_string()),
            ..PageLinks::default()
        }
    }

    #[test]
    fn a_page_is_recalled_for_a_while_whatever_follows_the_hash() {
        let mut seen = SeenPages::default();
        let start = Instant::now();
        seen.remember(&url("https://p.example/?a#key"), titled("A"), start);
        let later = start + SEEN_FOR - Duration::from_secs(1);
        let found = seen.recall(&url("https://p.example/?a"), later);
        assert_eq!(found.and_then(|l| l.title).as_deref(), Some("A"));
        assert!(seen.recall(&url("https://p.example/?b"), later).is_none());
        assert!(
            seen.recall(&url("https://p.example/?a"), start + SEEN_FOR)
                .is_none(),
            "too old"
        );
    }

    #[test]
    fn a_newer_read_replaces_the_older_and_the_oldest_page_goes_first() {
        let mut seen = SeenPages::default();
        let now = Instant::now();
        seen.remember(&url("https://p.example/0"), titled("old"), now);
        seen.remember(&url("https://p.example/0"), titled("new"), now);
        let found = seen.recall(&url("https://p.example/0"), now);
        assert_eq!(found.and_then(|l| l.title).as_deref(), Some("new"));
        for n in 1..=MAX_PAGES {
            seen.remember(&url(&format!("https://p.example/{n}")), titled("x"), now);
        }
        assert!(seen.recall(&url("https://p.example/0"), now).is_none());
        assert!(seen.recall(&url("https://p.example/1"), now).is_some());
    }
}
