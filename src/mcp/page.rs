//! `find_files`: the files a download page links to (N1), as Claude reads
//! them. Nothing is added; Claude shows the list and the user picks.

use super::answers::{at_most, count_text, failure_text, size_text};
use super::link::McpFailure;
use super::tools::{answer_with, RustdmServer};
use crate::find::github::Release;
use crate::find::judge::is_picture;
use crate::find::page::BROWSER_STEPS;
use crate::find::{parts, FileSet, FoundFile, FoundFiles, HostPage, Skipped};
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::json;

const NEXT_STEP: &str = "If the user already said what they want and one of these is it, download that and say which one it is. If not, show the user this list and ask which to download, offering the suggested ones (sets of parts, and the newest files for this computer). To download, call download with those links (every part of a set); for several, set `subfolder` to the page's title.";
const ONLY_PICTURES: &str = "The page links to no other files than these pictures. If the user wanted something else, tell them it isn't on this page.";
const HOST_PAGE_HINT: &str = "These open a page only the user's browser can use (a file host's wait or button, or a check for a real browser), so rustdm can't fetch them; the user opens them in the browser, where the rustdm extension catches the download";
const BROWSER_NEXT: &str = "rustdm can't fetch these itself. Show the user the list; if they want the files, call open_in_browser with this page (and the set's name): rustdm opens the pages in their browser as tabs a few at a time, they press each site's download button, and the rustdm extension catches every part into one folder.";
const CHECKED_HINT: &str = "Files with a published SHA-256 are checked when they finish if you pass it: call download with that one link and its `sha256`.";
const NO_FILES_IN_RELEASE: &str = "This release has no files of its own (GitHub's source code archives aside). Tell the user, and offer the project page.";
const NOTHING_FOUND: &str = "No downloadable files found on this page. If the page only shows its links in a browser (an encrypted paste, a page built by scripts, a page behind a sign-in), ask the user to open it in Chrome or Edge, press the rustdm button and choose Find files on this page, then call find_files on the same link again: for 10 minutes rustdm uses the links their browser saw. If the files are behind a button, ask the user to press it in the browser, or to paste the direct links.";

const MORE_IN_BROWSER: &str = "None of these is a program for the user's computer, and scripts build this page, so their browser may show more than rustdm can read. Tell the user; to see the rest, they open the page in Chrome or Edge, press the rustdm button and choose Find files on this page, then you call find_files on the same link again.";
const AFTER_BROWSER: &str = "Ask the user to do that in Chrome or Edge with the rustdm extension, then call find_files on the same link again: for 10 minutes rustdm uses the links their browser saw. Don't try to read the page another way.";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageParam {
    /// The download page to read, such as a release or game page.
    pub page: String,
}

impl RustdmServer {
    pub(super) async fn find_on_page(&self, page: &str) -> CallToolResult {
        // A page can take a while: its own connection keeps the rest moving.
        let found: Result<FoundFiles, McpFailure> = self
            .link
            .another()
            .call("page.find_files", Some(json!({ "url": page, "ai": true })))
            .await;
        match found {
            Ok(found) => answer_with(page_text(&found), next_text(&found), json!(found)),
            Err(f) => CallToolResult::error(vec![ContentBlock::text(page_failure_text(&f))]),
        }
    }
}

/// Why the page couldn't be read and, when the user's browser can read it,
/// what to do next.
fn page_failure_text(failure: &McpFailure) -> String {
    let why = failure_text(failure);
    if why.ends_with(BROWSER_STEPS) {
        format!("{why} {AFTER_BROWSER}")
    } else {
        why
    }
}

/// What the page holds, then what to do next.
pub fn page_text(found: &FoundFiles) -> String {
    let title = found.title.as_deref().unwrap_or("Untitled page");
    let count = file_count(found);
    let mut lines = vec![format!("\"{title}\": {}.", count_text(count, "file"))];
    lines.extend(found.release.as_ref().map(release_line));
    for set in &found.sets {
        lines.push(set_line(set));
        lines.extend(at_most(
            set.files.iter().map(|f| file_line(f, false)).collect(),
        ));
    }
    if !found.files.is_empty() {
        if !found.sets.is_empty() {
            lines.push("Other files:".to_string());
        }
        // Suggested first, as the dashboard lists them.
        let suggested = found.files.iter().filter(|f| f.suggested);
        let others = found.files.iter().filter(|f| !f.suggested);
        lines.extend(at_most(
            suggested
                .chain(others)
                .map(|f| file_line(f, true))
                .collect(),
        ));
    }
    if !found.host_pages.is_empty() {
        lines.extend(host_page_lines(&found.host_pages));
    }
    lines.extend(skipped_text(&found.skipped));
    lines.extend(next_lines(found));
    lines.join("\n")
}

fn file_count(found: &FoundFiles) -> usize {
    found.sets.iter().map(|s| s.files.len()).sum::<usize>() + found.files.len()
}

/// What to do next, for an app that gives the AI the fields only.
fn next_text(found: &FoundFiles) -> String {
    let mut lines = Vec::new();
    if !found.host_pages.is_empty() && file_count(found) > 0 {
        lines.push(format!("`host_pages`: {HOST_PAGE_HINT}."));
    }
    lines.extend(next_lines(found));
    lines.join("\n")
}

fn next_lines(found: &FoundFiles) -> Vec<String> {
    let count = file_count(found);
    let mut lines = Vec::new();
    if found.more_in_browser && count > 0 {
        lines.push(MORE_IN_BROWSER.to_string());
    }
    let pictures = found.files.iter().filter(|f| is_picture(&f.name)).count();
    if count > 0 && pictures == count {
        lines.push(ONLY_PICTURES.to_string());
    }
    let next = match (count, &found.release) {
        (0, Some(_)) => NO_FILES_IN_RELEASE,
        (0, None) if !found.host_pages.is_empty() => BROWSER_NEXT,
        (0, None) => NOTHING_FOUND,
        _ => NEXT_STEP,
    };
    lines.push(next.to_string());
    let checked = found.files.iter().any(|f| f.sha256.is_some());
    if checked {
        lines.push(CHECKED_HINT.to_string());
    }
    lines
}

/// "Newest release of BurntSushi/ripgrep: 14.1.1 ("ripgrep 14.1.1"), published 2024-09-08."
fn release_line(r: &Release) -> String {
    let which = match (r.latest, r.prerelease) {
        (true, false) => "Newest release",
        (true, true) => "Newest release (a test version; there is no full release yet)",
        (false, false) => "Release",
        (false, true) => "Release (a test version)",
    };
    let mut line = format!("{which} of {}: {}", r.project, r.version);
    if let Some(name) = &r.name {
        line.push_str(&format!(" (\"{name}\")"));
    }
    if let Some(date) = &r.published {
        line.push_str(&format!(", published {date}"));
    }
    line.push('.');
    if let Some(newest) = &r.newest_has_no_files {
        line.push_str(&format!(
            " The newest release, {newest}, has no files of its own; this is the newest one that has. Tell the user."
        ));
    }
    line
}

/// "Set game.part*.rar: 4 parts, 3.9 GiB in all; part 3 is not on the page."
fn set_line(set: &FileSet) -> String {
    let mut line = format!(
        "Set {}: {}, {} in all",
        set.name,
        count_text(set.files.len(), "part"),
        size_text(set.size_bytes)
    );
    line.push_str(&missing_text(&set.missing));
    line.push_str(" (suggested: the whole set).");
    line
}

/// "; part 3 is not on the page", or nothing when none is missing.
fn missing_text(missing: &[u32]) -> String {
    match missing {
        [] => String::new(),
        [one] => format!("; part {one} is not on the page"),
        many => {
            let numbers: Vec<String> = many.iter().map(u32::to_string).collect();
            format!("; parts {} are not on the page", numbers.join(", "))
        }
    }
}

/// The pages for the browser, numbered parts grouped into sets.
fn host_page_lines(pages: &[HostPage]) -> Vec<String> {
    let grouped = parts::group(pages.to_vec(), |p| p.name.as_str());
    let mut lines = vec![format!("{HOST_PAGE_HINT}:")];
    for set in grouped.sets {
        lines.push(format!(
            "Set {}: {}, each on a page for the browser{}.",
            set.name,
            count_text(set.pieces.len(), "part"),
            missing_text(&set.missing)
        ));
        lines.extend(at_most(
            set.pieces
                .iter()
                .map(|(_, p)| format!("- {}: {}", p.name, p.url))
                .collect(),
        ));
    }
    lines.extend(at_most(
        grouped
            .singles
            .iter()
            .map(|p| format!("- {}: {}", p.name, p.url))
            .collect(),
    ));
    lines
}

/// "- manual.pdf, 2.1 MiB: https://… (also at https://…) · suggested: newest";
/// a part of a set (`marked` false) has no mark.
fn file_line(file: &FoundFile, marked: bool) -> String {
    let mut line = format!(
        "- {}, {}: {}",
        file.name,
        size_text(file.size_bytes),
        file.url
    );
    if !file.mirrors.is_empty() {
        line.push_str(&format!(" (also at {})", file.mirrors.join(", ")));
    }
    if let Some(hash) = &file.sha256 {
        line.push_str(&format!(" · sha256 {hash}"));
    }
    if let Some(via) = &file.via {
        line.push_str(&format!(" · found on {via}"));
    }
    if marked {
        let why = file.why.as_deref().unwrap_or("");
        let mark = match (file.suggested, why.is_empty()) {
            (true, true) => " · suggested".to_string(),
            (true, false) => format!(" · suggested: {why}"),
            (false, true) => " · not suggested".to_string(),
            (false, false) => format!(" · not suggested: {why}"),
        };
        line.push_str(&mark);
    }
    line
}

/// "Left out: 3 ads, 1 link shortener, 12 other pages."
fn skipped_text(s: &Skipped) -> Option<String> {
    let parts: Vec<String> = [
        (s.ads, "ad", "ads"),
        (s.shorteners, "link shortener", "link shorteners"),
        (s.pages, "other page", "other pages"),
        (
            s.not_files,
            "link that opened a page, not a file",
            "links that opened a page, not a file",
        ),
        (s.unreachable, "dead link", "dead links"),
        (
            s.local,
            "link on the user's own network (not opened)",
            "links on the user's own network (not opened)",
        ),
        (
            s.busy,
            "link not checked because its site is busy (try again in a few minutes)",
            "links not checked because their site is busy (try again in a few minutes)",
        ),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect();
    let mut text = (!parts.is_empty()).then(|| format!("Left out: {}.", parts.join(", ")));
    if s.not_checked > 0 {
        let links = if s.not_checked == 1 { "link" } else { "links" };
        let more = format!(
            "{} more {links} not checked: the page has too many.",
            s.not_checked
        );
        text = Some(match text {
            Some(t) => format!("{t} {more}"),
            None => more,
        });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::HostPage;

    fn file(name: &str, size: Option<u64>) -> FoundFile {
        FoundFile {
            url: format!("https://a.example/{name}"),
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

    fn page(sets: Vec<FileSet>, files: Vec<FoundFile>) -> FoundFiles {
        FoundFiles {
            page: "https://a.example/post".to_string(),
            title: Some("Big Game".to_string()),
            sets,
            files,
            host_pages: Vec::new(),
            skipped: Skipped::default(),
            release: None,
            more_in_browser: false,
        }
    }

    #[test]
    fn a_set_names_its_parts_size_and_gaps() {
        let set = FileSet {
            name: "g.part*.rar".to_string(),
            files: vec![
                file("g.part1.rar", Some(1024)),
                file("g.part2.rar", Some(1024)),
            ],
            missing: vec![3, 4],
            size_bytes: Some(2048),
        };
        let text = page_text(&page(vec![set], vec![file("readme.txt", None)]));
        assert!(
            text.contains(
                "Set g.part*.rar: 2 parts, 2.0 KiB in all; parts 3, 4 are not on the page (suggested: the whole set)."
            ),
            "{text}"
        );
        assert!(
            text.contains("Other files:\n- readme.txt, size not known yet"),
            "{text}"
        );
        assert!(text.starts_with("\"Big Game\": 3 files."), "{text}");
        assert!(
            text.contains("- g.part1.rar, 1.0 KiB: https://a.example/g.part1.rar\n"),
            "{text}"
        );
        assert!(text.ends_with(NEXT_STEP), "{text}");
    }

    #[test]
    fn suggested_files_come_first_with_their_reason() {
        let old = FoundFile {
            why: Some("older than b-2.zip".to_string()),
            ..file("b-1.zip", Some(5))
        };
        let new = FoundFile {
            suggested: true,
            why: Some("newest".to_string()),
            ..file("b-2.zip", Some(6))
        };
        let text = page_text(&page(Vec::new(), vec![old, new]));
        let at = |s: &str| text.find(s).unwrap_or(usize::MAX);
        assert!(at("b-2.zip · suggested: newest") < at("b-1.zip"), "{text}");
        assert!(
            text.contains("· not suggested: older than b-2.zip"),
            "{text}"
        );
    }

    #[test]
    fn a_mirror_and_a_host_page_are_named() {
        let mut one = file("a.zip", Some(10));
        one.mirrors.push("https://b.example/a.zip".to_string());
        let mut found = page(Vec::new(), vec![one]);
        found.host_pages.push(HostPage {
            url: "https://host.example/f/x".to_string(),
            name: "b.zip".to_string(),
            link_text: "Download".to_string(),
        });
        let text = page_text(&found);
        assert!(text.contains("(also at https://b.example/a.zip)"), "{text}");
        assert!(text.contains("- b.zip: https://host.example/f/x"), "{text}");
        assert!(!text.contains("Other files:"), "{text}");
    }

    #[test]
    fn a_file_from_a_deeper_page_names_that_page() {
        let mut one = file("a.zip", Some(10));
        one.via = Some("https://tools.example/download/7".to_string());
        let text = page_text(&page(Vec::new(), vec![one]));
        assert!(
            text.contains(" · found on https://tools.example/download/7"),
            "{text}"
        );
    }

    #[test]
    fn parts_on_pages_for_the_browser_are_one_set_with_its_gaps() {
        let mut found = page(Vec::new(), Vec::new());
        for n in [1, 2, 4] {
            found.host_pages.push(HostPage {
                url: format!("https://host.example/f/{n}"),
                name: format!("Big_Game.part{n:02}.rar"),
                link_text: String::new(),
            });
        }
        let text = page_text(&found);
        assert!(
            text.contains("Set Big_Game.part*.rar: 3 parts, each on a page for the browser; part 3 is not on the page."),
            "{text}"
        );
        assert!(
            text.contains("- Big_Game.part04.rar: https://host.example/f/4"),
            "{text}"
        );
        assert!(text.contains(BROWSER_NEXT), "{text}");
        assert!(!text.contains(NOTHING_FOUND), "{text}");
    }

    #[test]
    fn what_was_left_out_is_counted_in_words() {
        let mut found = page(Vec::new(), Vec::new());
        found.skipped = Skipped {
            ads: 1,
            pages: 24,
            not_files: 2,
            not_checked: 5,
            ..Skipped::default()
        };
        let text = page_text(&found);
        assert!(
            text.contains(
                "Left out: 1 ad, 24 other pages, 2 links that opened a page, not a file. 5 more links not checked"
            ),
            "{text}"
        );
        assert!(text.ends_with(NOTHING_FOUND), "{text}");
    }

    #[test]
    fn a_release_says_its_version_and_the_published_hashes() {
        let hash = "e".repeat(64);
        let mut tool = file("tool.zip", Some(2048));
        tool.sha256 = Some(hash.clone());
        let mut found = page(Vec::new(), vec![tool]);
        found.release = Some(Release {
            project: "me/tool".to_string(),
            version: "v1.2".to_string(),
            name: Some("Tool 1.2".to_string()),
            published: Some("2026-12-01".to_string()),
            prerelease: false,
            latest: true,
            newest_has_no_files: None,
        });
        let text = page_text(&found);
        assert!(
            text.contains("Newest release of me/tool: v1.2 (\"Tool 1.2\"), published 2026-12-01."),
            "{text}"
        );
        assert!(text.contains(&format!("· sha256 {hash}")), "{text}");
        assert!(text.ends_with(CHECKED_HINT), "{text}");

        let older = found.release.as_mut().unwrap();
        older.latest = false;
        older.newest_has_no_files = Some("v1.3".to_string());
        let text = page_text(&found);
        assert!(
            text.contains("Release of me/tool: v1.2 (\"Tool 1.2\"), published 2026-12-01. The newest release, v1.3, has no files of its own; this is the newest one that has. Tell the user."),
            "{text}"
        );

        found.files.clear();
        assert!(page_text(&found).ends_with(NO_FILES_IN_RELEASE));
    }

    #[test]
    fn a_page_that_may_show_more_in_the_browser_says_so() {
        let mut found = page(Vec::new(), vec![file("src.tar.gz", Some(5))]);
        assert!(!page_text(&found).contains(MORE_IN_BROWSER));
        found.more_in_browser = true;
        let text = page_text(&found);
        assert!(text.contains(MORE_IN_BROWSER), "{text}");
        assert!(text.ends_with(NEXT_STEP), "{text}");
        found.files.clear();
        let text = page_text(&found);
        assert!(!text.contains(MORE_IN_BROWSER), "said once: {text}");
        assert!(text.ends_with(NOTHING_FOUND), "{text}");
    }

    #[test]
    fn a_page_of_pictures_says_so_and_what_to_do_when_the_file_is_not_there() {
        let mut found = page(
            Vec::new(),
            vec![file("a.JPG", Some(5)), file("b.tif", None)],
        );
        let text = page_text(&found);
        assert!(text.contains(ONLY_PICTURES), "{text}");
        assert!(text.ends_with(NEXT_STEP), "{text}");
        found.files.push(file("tool.zip", Some(5)));
        assert!(!page_text(&found).contains(ONLY_PICTURES));
    }

    #[test]
    fn what_to_do_next_is_said_without_the_list() {
        let mut found = page(Vec::new(), vec![file("tool.zip", Some(5))]);
        found.host_pages.push(HostPage {
            name: "g.part1.rar".to_string(),
            url: "https://host.example/g".to_string(),
            link_text: String::new(),
        });
        let next = next_text(&found);
        assert!(next.contains(HOST_PAGE_HINT), "{next}");
        assert!(next.ends_with(NEXT_STEP), "{next}");
        assert!(!next.contains("tool.zip"), "{next}");
        assert!(page_text(&found).ends_with(NEXT_STEP));
    }

    #[test]
    fn a_page_only_the_browser_can_read_says_to_call_again_after() {
        let blocked = McpFailure::Refused(format!("the page answered 403. {BROWSER_STEPS}"));
        let text = page_failure_text(&blocked);
        assert!(text.starts_with("the page answered 403."), "{text}");
        assert!(text.ends_with(AFTER_BROWSER), "{text}");
        let gone = McpFailure::Refused("the page answered 404".to_string());
        assert_eq!(page_failure_text(&gone), "the page answered 404");
    }
}
