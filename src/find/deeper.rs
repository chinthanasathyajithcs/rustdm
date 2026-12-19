//! One step deeper (N1f): a link on the page that opens another page (a
//! "Download" button page, a mirror page, a file host's page that sends you
//! on by itself) is opened, and the file links on it are checked. Never two
//! steps: a page found there is not opened. Pages that need a wait, a
//! captcha or a sign-in give nothing here; the user opens them in the
//! browser.

use super::judge::{judge, SkipReason, Verdict};
use super::links::{page_links, PageLink, PageLinks};
use super::page::fetch_page;
use super::{check_all, found_file, FoundFile, CHECKS_AT_ONCE, CHECK_TIMEOUT};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::Semaphore;
use url::Url;

/// Most pages opened one step deeper for one page; the rest are counted as
/// not files.
pub const MAX_MIDDLE_PAGES: usize = 10;
/// Most links checked on all those pages together.
pub const MAX_DEEPER_CHECKS: usize = 40;
/// The words a file found through a page's own redirect is shown with.
const SENDS_ON_TEXT: &str = "the page sends you here by itself";

/// What one opened page gave.
#[derive(Debug, Default)]
pub(super) struct MiddleFinds {
    /// New files, each with `via` set to this page.
    pub files: Vec<FoundFile>,
    /// It links to a file already found elsewhere.
    pub had_known_file: bool,
}

/// What opening the pages gave, in the order of the pages passed in. `None`
/// for a page not opened: past the limit, or it couldn't be read.
#[derive(Debug, Default)]
pub(super) struct Deeper {
    pub found: Vec<Option<MiddleFinds>>,
    /// Links not opened: on this computer or the home network.
    pub local: usize,
}

/// What the main page already settled, so no link is checked twice.
pub(super) struct Known<'a> {
    /// Links that are files.
    pub files: &'a HashSet<Url>,
    /// Every link already checked.
    pub checked: &'a HashSet<Url>,
}

/// Open the first `MAX_MIDDLE_PAGES` of `pages` and check the links on them.
pub(super) async fn open_pages(
    client: &reqwest::Client,
    pages: &[PageLink],
    known: Known<'_>,
    local: &impl Fn(&Url) -> bool,
) -> Deeper {
    let opened = read_pages(client, &pages[..pages.len().min(MAX_MIDDLE_PAGES)]).await;
    let mut deeper = Deeper {
        found: pages.iter().map(|_| None).collect(),
        local: 0,
    };
    // Each link to check, with the pages (by index) that link to it.
    let mut queued: Vec<(PageLink, Vec<usize>)> = Vec::new();
    let mut index: HashMap<Url, usize> = HashMap::new();
    for (page, links) in opened.into_iter().enumerate() {
        let Some(links) = links else { continue };
        let finds = deeper.found[page].insert(MiddleFinds::default());
        for link in worth_checking(links) {
            if local(&link.url) {
                deeper.local += 1;
            } else if known.files.contains(&link.url) {
                finds.had_known_file = true;
            } else if known.checked.contains(&link.url) {
                // A page or a dead link on the main page: nothing new.
            } else if let Some(&at) = index.get(&link.url) {
                queued[at].1.push(page);
            } else if queued.len() < MAX_DEEPER_CHECKS {
                index.insert(link.url.clone(), queued.len());
                queued.push((link, vec![page]));
            }
        }
    }
    let candidates = queued
        .iter()
        .map(|(link, _)| (link.clone(), false))
        .collect();
    for (link, _, answer) in check_all(client, candidates).await {
        let super::Answer::Got(found) = answer else {
            continue;
        };
        if found.is_web_page_type() || found.is_unwanted_web_page() {
            continue; // never two steps deep
        }
        let Some(owners) = index.get(&link.url).map(|&at| &queued[at].1) else {
            continue;
        };
        let mut file = found_file(&link, &found);
        file.via = Some(pages[owners[0]].url.to_string());
        for (n, &owner) in owners.iter().enumerate() {
            let Some(finds) = deeper.found[owner].as_mut() else {
                continue;
            };
            if n == 0 {
                finds.files.push(file.clone());
            } else {
                finds.had_known_file = true;
            }
        }
    }
    deeper
}

/// The page's redirect first (unless to an ad or a link shortener), then
/// its links that are or may be files.
fn worth_checking(page: PageLinks) -> Vec<PageLink> {
    let sends_on = page
        .refresh
        .filter(|url| {
            !matches!(
                judge(url),
                Verdict::Skip(SkipReason::Ad | SkipReason::Shortener)
            )
        })
        .map(|url| PageLink {
            url,
            text: SENDS_ON_TEXT.to_string(),
            name_hint: None,
            in_menu: false,
            hidden: false,
        });
    let links = page
        .links
        .into_iter()
        .filter(|link| matches!(super::verdict(link), Verdict::File | Verdict::Maybe));
    sends_on.into_iter().chain(links).collect()
}

/// Each page's links, read a few at a time; `None` for one that failed.
async fn read_pages(client: &reqwest::Client, pages: &[PageLink]) -> Vec<Option<PageLinks>> {
    let gate = Arc::new(Semaphore::new(CHECKS_AT_ONCE));
    let mut tasks = tokio::task::JoinSet::new();
    for (at, page) in pages.iter().enumerate() {
        let client = client.clone();
        let gate = Arc::clone(&gate);
        let url = page.url.clone();
        tasks.spawn(async move {
            let _turn = gate.acquire_owned().await.ok();
            let html = tokio::time::timeout(CHECK_TIMEOUT, fetch_page(&client, &url))
                .await
                .ok()
                .and_then(Result::ok);
            (at, html.map(|html| page_links(&html, &url)))
        });
    }
    let mut read: Vec<Option<PageLinks>> = pages.iter().map(|_| None).collect();
    while let Some(Ok((at, links))) = tasks.join_next().await {
        read[at] = links;
    }
    read
}
