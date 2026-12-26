//! Find the files on a download page (N1): read the page, judge every link,
//! check the likely files on the network (real name, size, whether they are
//! files at all), group numbered parts into sets, and say what was skipped
//! and why. Nothing is downloaded; the caller (an AI app, or the dashboard)
//! shows the result and adds the files the user picks.

pub mod deeper;
pub mod github;
pub mod judge;
pub mod links;
pub mod names;
mod order;
pub mod page;
pub mod parts;
pub mod privatebin;
mod sites;
pub mod suggest;
mod sums;

use crate::probe::Probe;
use crate::template::{pick_name, sanitize_component};
pub use deeper::MAX_MIDDLE_PAGES;
use judge::{is_picture, judge_link, SkipReason, Verdict};
use links::{page_links, PageLink, PageLinks};
use names::Computer;
use page::fetch_page;
use serde::{Deserialize, Serialize};
use sites::Sites;
pub use sites::CHECKS_PER_SITE;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// Most links checked on the network for one page, a big set of parts aside
/// (`order::MAX_PART_CHECKS`); the rest are counted.
pub const MAX_CHECKS: usize = 100;
/// Links checked at the same time.
const CHECKS_AT_ONCE: usize = 8;
/// Longest one check may take, retries included.
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);

/// One file found on the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundFile {
    pub url: String,
    /// The name it would be saved under.
    pub name: String,
    pub size_bytes: Option<u64>,
    /// The site the file is on, to spot one that is not like the rest.
    pub host: String,
    /// The words of the link on the page.
    pub link_text: String,
    /// Other links to the same file (same name and size) on the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    /// rustdm suggests it: see `suggest`.
    #[serde(default)]
    pub suggested: bool,
    /// Why it is suggested or not, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The SHA-256 the project publishes for it, lower case (N1e).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The page it was found on, when that is a page the main page links to
    /// (a "Download" button page): see `deeper`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// Numbered pieces of one big file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSet {
    /// The pieces' name with the number as `*`, such as `game.part*.rar`.
    pub name: String,
    pub files: Vec<FoundFile>,
    /// Part numbers not found on the page.
    pub missing: Vec<u32>,
    /// All pieces together, when every size is known.
    pub size_bytes: Option<u64>,
}

/// A link named like a file that opens a web page: a file host's page with
/// its own wait or button. The user opens it in the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPage {
    pub url: String,
    pub name: String,
    pub link_text: String,
}

/// How many links were left out, by reason.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    /// Ad networks.
    pub ads: usize,
    /// Link shorteners (an ad page before the link).
    pub shorteners: usize,
    /// Ordinary pages: menus, comments, other posts.
    pub pages: usize,
    /// Checked, and a web page rather than a file.
    pub not_files: usize,
    /// Checked, and the server did not answer or refused.
    pub unreachable: usize,
    /// Not checked: more likely files than `MAX_CHECKS`.
    pub not_checked: usize,
    /// Not opened: on this computer or the home network, which an AI app
    /// may not reach without the user's OK.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub local: usize,
    /// Not checked: their site said it is too busy.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub busy: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What a page holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundFiles {
    pub page: String,
    pub title: Option<String>,
    /// Numbered pieces, grouped.
    pub sets: Vec<FileSet>,
    /// Files that belong to no set.
    pub files: Vec<FoundFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_pages: Vec<HostPage>,
    pub skipped: Skipped,
    /// For a GitHub project: the release the files are from (N1e).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<github::Release>,
    /// Scripts build this page and no file for this computer was found: the
    /// user's browser may show more (`links::seen_links`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more_in_browser: bool,
}

/// What a link probably is, by its address and words; a link named after a
/// file only after its `#` is checked like a file.
fn verdict(link: &PageLink) -> Verdict {
    match judge_link(&link.url, &link.text) {
        Verdict::Skip(SkipReason::Page) | Verdict::Maybe if link.name_hint.is_some() => {
            Verdict::File
        }
        verdict => verdict,
    }
}

/// What checking one link on the network gave.
#[derive(Debug)]
enum Answer {
    Got(Box<Probe>),
    /// A check only a real browser passes: the user opens it there.
    BrowserCheck,
    /// It redirects to this computer or the home network, where the asking
    /// AI app may not go.
    AtHome,
    /// Its site is too busy to check it now.
    Busy,
    /// No answer, or one that says the link is dead.
    Unreachable,
}

/// Find the files on the page at `page`.
pub async fn find_files(client: &reqwest::Client, page: &Url) -> Result<FoundFiles, String> {
    find_files_except(client, page, |_| false).await
}

/// Find the files on the page at `page`, never opening a link `local` says
/// is on this computer or the home network; those are counted in
/// `skipped.local`.
pub async fn find_files_except(
    client: &reqwest::Client,
    page: &Url,
    local: impl Fn(&Url) -> bool,
) -> Result<FoundFiles, String> {
    find_files_for(client, page, local, Computer::this()).await
}

/// `find_files_except`, for the computer `me`: its files are checked and
/// suggested first.
pub async fn find_files_for(
    client: &reqwest::Client,
    page: &Url,
    local: impl Fn(&Url) -> bool,
    me: Computer,
) -> Result<FoundFiles, String> {
    if privatebin::is_paste_link(page) {
        match privatebin::read_paste(client, page).await {
            Ok(paste) => {
                let mut seen = privatebin::paste_page(page, &paste);
                if paste.burn_after_reading {
                    seen.title = seen.title.map(|t| {
                        format!("{t} (it deletes itself once read: this was its only read)")
                    });
                }
                let links = links::seen_links(page, &seen);
                return Ok(find_in_links(client, page, links, local, me).await);
            }
            Err(privatebin::PasteError::Failed(why)) => return Err(why),
            Err(privatebin::PasteError::NotAPaste) => {} // an ordinary page
        }
    }
    let html = fetch_page(client, page).await?;
    // Parsed and dropped here: a parsed page can't be held across an await.
    let links = page_links(&html, page);
    Ok(find_in_links(client, page, links, local, me).await)
}

/// Find the files among `links`, the links of the page at `page` (read by
/// rustdm, or as the user's browser showed it: `links::seen_links`).
pub async fn find_in_links(
    client: &reqwest::Client,
    page: &Url,
    links: PageLinks,
    local: impl Fn(&Url) -> bool,
    me: Computer,
) -> FoundFiles {
    let PageLinks {
        title,
        links,
        by_scripts,
        ..
    } = links;
    let mut skipped = Skipped::default();
    let mut sums = sums::lists_among(&links);
    sums.retain(|list| !local(list));
    let (pictures, links): (Vec<_>, Vec<_>) = links
        .into_iter()
        .partition(|link| is_plain_picture(link) && !local(&link.url));
    let candidates = worth_checking(links, &local, &mut skipped, me);
    let checked_urls: HashSet<Url> = candidates.iter().map(|(l, _)| l.url.clone()).collect();

    let checked = check_all(client, candidates).await;
    let mut files: Vec<FoundFile> = Vec::new();
    // Links that open a page, each with whether it is named like a file.
    let mut pages: Vec<(PageLink, bool)> = Vec::new();
    // Links only a real browser gets through: never opened here.
    let mut for_browser = Vec::new();
    for (link, named_like_file, answer) in checked {
        match answer {
            Answer::Unreachable => skipped.unreachable += 1,
            Answer::AtHome => skipped.local += 1,
            Answer::Busy => skipped.busy += 1,
            Answer::BrowserCheck => for_browser.push(host_page(link)),
            Answer::Got(found) if found.is_web_page_type() || found.is_unwanted_web_page() => {
                pages.push((link, named_like_file));
            }
            Answer::Got(found) => add_or_mirror(&mut files, found_file(&link, &found)),
        }
    }
    let (in_menu, in_text): (Vec<_>, Vec<_>) = pages.into_iter().partition(|(l, _)| l.in_menu);
    let mut host_pages = look_deeper(
        client,
        in_text,
        &checked_urls,
        &mut files,
        &mut skipped,
        &local,
    )
    .await;
    host_pages.extend(for_browser);
    // The site's menu leads to other downloads than this page's, so its
    // pages are opened only when this one gave nothing.
    if files.is_empty() && host_pages.is_empty() {
        host_pages = look_deeper(
            client,
            in_menu,
            &checked_urls,
            &mut files,
            &mut skipped,
            &local,
        )
        .await;
    } else {
        skipped.pages += in_menu.len();
    }
    if files.is_empty() && host_pages.is_empty() {
        add_pictures(client, pictures, &mut files, &mut skipped).await;
    } else {
        skipped.pages += pictures.len();
    }
    let grouped = parts::group(files, |file| file.name.as_str());
    let mut singles = grouped.singles;
    suggest::suggest(&mut singles, me);
    sums::attach(client, page, sums, &mut singles).await;
    let more_in_browser = by_scripts
        && grouped.sets.is_empty()
        && host_pages.is_empty()
        && suggest::lacks_this_computer(&singles, me);
    FoundFiles {
        page: page.to_string(),
        title,
        sets: grouped.sets.into_iter().map(file_set).collect(),
        files: singles,
        host_pages,
        skipped,
        release: None,
        more_in_browser,
    }
}

/// A picture in the page's text that nothing else marks as a download.
fn is_plain_picture(link: &PageLink) -> bool {
    let name = link
        .url
        .path_segments()
        .and_then(|mut parts| parts.next_back());
    !link.in_menu
        // A wiki's `File:photo.jpg` is a page about the picture.
        && name.is_some_and(|name| is_picture(name) && !name.contains(':'))
        && matches!(verdict(link), Verdict::Skip(SkipReason::Page))
}

/// Check the page's pictures and add those that are there to `files`.
async fn add_pictures(
    client: &reqwest::Client,
    mut pictures: Vec<PageLink>,
    files: &mut Vec<FoundFile>,
    skipped: &mut Skipped,
) {
    skipped.not_checked += pictures.len().saturating_sub(MAX_CHECKS);
    pictures.truncate(MAX_CHECKS);
    let candidates = pictures.into_iter().map(|link| (link, true)).collect();
    for (link, _, answer) in check_all(client, candidates).await {
        match answer {
            // A page around the picture, or a check only a browser passes.
            Answer::Got(found) if found.is_web_page_type() || found.is_unwanted_web_page() => {
                skipped.not_files += 1;
            }
            Answer::BrowserCheck | Answer::Unreachable => skipped.unreachable += 1,
            Answer::AtHome => skipped.local += 1,
            Answer::Busy => skipped.busy += 1,
            Answer::Got(found) => add_or_mirror(files, found_file(&link, &found)),
        }
    }
}

/// The links worth a check on the network, each with whether it is named
/// like a file: the likeliest `MAX_CHECKS` (see `order`), in page order. The
/// rest are counted in `skipped`.
fn worth_checking(
    links: Vec<PageLink>,
    local: &impl Fn(&Url) -> bool,
    skipped: &mut Skipped,
    me: Computer,
) -> Vec<(PageLink, bool)> {
    let mut candidates = Vec::new();
    for link in links {
        if local(&link.url) {
            skipped.local += 1;
            continue;
        }
        match verdict(&link) {
            Verdict::Skip(SkipReason::Ad) => skipped.ads += 1,
            Verdict::Skip(SkipReason::Shortener) => skipped.shorteners += 1,
            Verdict::Skip(SkipReason::Page) => skipped.pages += 1,
            Verdict::File | Verdict::Maybe => {
                let named_like_file = link.file_name().is_some();
                candidates.push((link, named_like_file));
            }
        }
    }
    let names: Vec<Option<String>> = candidates.iter().map(|(l, _)| l.file_name()).collect();
    let kept = order::likeliest(&names, me, MAX_CHECKS);
    skipped.not_checked = candidates.len() - kept.len();
    let mut kept = kept.into_iter().peekable();
    candidates
        .into_iter()
        .enumerate()
        .filter(|(i, _)| kept.next_if_eq(i).is_some())
        .map(|(_, candidate)| candidate)
        .collect()
}

/// Open the links that turned out to be pages, one step deeper, and add the
/// files found there to `files`. A page that gave nothing is a file host's
/// page (when named like a file, returned) or not a file (counted).
async fn look_deeper(
    client: &reqwest::Client,
    pages: Vec<(PageLink, bool)>,
    checked: &HashSet<Url>,
    files: &mut Vec<FoundFile>,
    skipped: &mut Skipped,
    local: &impl Fn(&Url) -> bool,
) -> Vec<HostPage> {
    // A page named after a file already found is about that file (its
    // statistics, its comments): neither opened nor listed.
    let (pages, about_known): (Vec<_>, Vec<_>) = pages.into_iter().partition(|(link, _)| {
        link.file_name()
            .is_none_or(|name| !files.iter().any(|f| f.name.eq_ignore_ascii_case(&name)))
    });
    skipped.pages += about_known.len();
    let file_urls: HashSet<Url> = files
        .iter()
        .flat_map(|f| std::iter::once(&f.url).chain(&f.mirrors))
        .filter_map(|u| Url::parse(u).ok())
        .collect();
    let links: Vec<PageLink> = pages.iter().map(|(link, _)| link.clone()).collect();
    let known = deeper::Known {
        files: &file_urls,
        checked,
    };
    let deeper = deeper::open_pages(client, &links, known, local).await;
    skipped.local += deeper.local;
    let mut host_pages = Vec::new();
    for ((link, named_like_file), finds) in pages.into_iter().zip(deeper.found) {
        let finds = finds.unwrap_or_default();
        let gave_something = finds.had_known_file || !finds.files.is_empty();
        for file in finds.files {
            add_or_mirror(files, file);
        }
        if gave_something {
            continue;
        }
        if named_like_file {
            host_pages.push(host_page(link));
        } else {
            skipped.not_files += 1;
        }
    }
    host_pages
}

/// A link the user opens in the browser, named after its file (or, with no
/// file name, its words, or else its site).
fn host_page(link: PageLink) -> HostPage {
    let link_text = link.shown_text();
    let name = link
        .file_name()
        .or_else(|| (!link_text.is_empty()).then(|| link_text.clone()))
        .or_else(|| link.url.host_str().map(str::to_string));
    HostPage {
        name: name.unwrap_or_default(),
        url: link.url.to_string(),
        link_text,
    }
}

/// Check every candidate, a few at a time (see `sites`), keeping page order.
async fn check_all(
    client: &reqwest::Client,
    candidates: Vec<(PageLink, bool)>,
) -> Vec<(PageLink, bool, Answer)> {
    let sites = Arc::new(Sites::new(client));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, (link, named_like_file)) in candidates.into_iter().enumerate() {
        let sites = Arc::clone(&sites);
        tasks.spawn(async move {
            let answer = sites.check(&link.url).await;
            (index, link, named_like_file, answer)
        });
    }
    let mut done = Vec::new();
    while let Some(Ok(result)) = tasks.join_next().await {
        done.push(result);
    }
    done.sort_by_key(|(index, ..)| *index);
    done.into_iter()
        .map(|(_, link, named, answer)| (link, named, answer))
        .collect()
}

fn found_file(link: &PageLink, found: &Probe) -> FoundFile {
    let name = sanitize_component(&pick_name(
        found.content_disposition.as_deref(),
        &found.final_url,
    ));
    FoundFile {
        url: link.url.to_string(),
        name: if name.is_empty() {
            "download".to_string()
        } else {
            name
        },
        size_bytes: found.total,
        host: link.url.host_str().unwrap_or_default().to_string(),
        link_text: link.shown_text(),
        mirrors: Vec::new(),
        suggested: false,
        why: None,
        sha256: None,
        via: None,
    }
}

/// Add `file`, or note it as a mirror of a file with the same name and size.
fn add_or_mirror(files: &mut Vec<FoundFile>, file: FoundFile) {
    let same = files.iter_mut().find(|known| {
        known.name.eq_ignore_ascii_case(&file.name) && known.size_bytes == file.size_bytes
    });
    match same {
        Some(known) => known.mirrors.push(file.url),
        None => files.push(file),
    }
}

pub(super) fn file_set(set: parts::Set<FoundFile>) -> FileSet {
    let size_bytes = set
        .pieces
        .iter()
        .map(|(_, file)| file.size_bytes)
        .sum::<Option<u64>>();
    FileSet {
        name: set.name,
        files: set.pieces.into_iter().map(|(_, file)| file).collect(),
        missing: set.missing,
        size_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: Option<u64>, url: &str) -> FoundFile {
        FoundFile {
            url: url.to_string(),
            name: name.to_string(),
            size_bytes: size,
            host: "a.example".to_string(),
            link_text: String::new(),
            mirrors: Vec::new(),
            suggested: false,
            why: None,
            sha256: None,
            via: None,
        }
    }

    #[test]
    fn the_same_file_twice_becomes_a_mirror() {
        let mut files = Vec::new();
        add_or_mirror(&mut files, file("a.zip", Some(10), "https://one/a.zip"));
        add_or_mirror(&mut files, file("A.ZIP", Some(10), "https://two/a.zip"));
        add_or_mirror(&mut files, file("a.zip", Some(99), "https://three/a.zip"));
        assert_eq!(files.len(), 2, "a different size is a different file");
        assert_eq!(files[0].mirrors, ["https://two/a.zip"]);
    }

    #[test]
    fn a_set_has_a_size_only_when_every_piece_has_one() {
        let set = |sizes: [Option<u64>; 2]| {
            file_set(parts::Set {
                name: "g.part*.rar".to_string(),
                pieces: vec![
                    (1, file("g.part1.rar", sizes[0], "u1")),
                    (2, file("g.part2.rar", sizes[1], "u2")),
                ],
                missing: vec![],
            })
        };
        assert_eq!(set([Some(5), Some(7)]).size_bytes, Some(12));
        assert_eq!(set([Some(5), None]).size_bytes, None);
    }
}
