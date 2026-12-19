//! `rdm find`: what an AI app is told about the files on a page, for
//! checking real pages by hand. Goes through rdmd like find_files (as an AI
//! app: nothing on the home network is read), checks links and downloads
//! nothing. With a list of pages, one line each.

use crate::find::FoundFiles;
use crate::ipc::client::DaemonClient;
use crate::ipc::protocol::FindFilesParams;
use std::error::Error;
use std::io::Write;

type CliResult = Result<(), Box<dyn Error + Send + Sync>>;

/// How the pages are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// The AI app's answer, word for word.
    Answer,
    /// One line per page.
    Summary,
    /// The whole result as JSON.
    Json,
}

/// Find the files on each page and show them.
pub async fn run(
    client: &mut DaemonClient,
    pages: &[String],
    show: Show,
    out: &mut dyn Write,
) -> CliResult {
    for (n, page) in pages.iter().enumerate() {
        let params = FindFilesParams {
            url: page.clone(),
            ai: true,
            seen: None,
        };
        let found: Result<FoundFiles, _> = client
            .call("page.find_files", Some(serde_json::json!(params)))
            .await;
        match (show, found) {
            (Show::Answer, Ok(found)) => {
                if n > 0 {
                    writeln!(out)?;
                }
                writeln!(out, "== {page}")?;
                writeln!(out, "{}", super::page::page_text(&found))?;
            }
            (Show::Json, Ok(found)) => writeln!(out, "{}", serde_json::to_string_pretty(&found)?)?,
            (Show::Summary, Ok(found)) => writeln!(out, "ok   {page}: {}", summary(&found))?,
            (Show::Summary, Err(e)) => writeln!(out, "FAIL {page}: {e}")?,
            (_, Err(e)) => writeln!(out, "== {page}\nCouldn't read it: {e}")?,
        }
    }
    Ok(())
}

/// The page links in a hand-check list: one per line; blank lines and lines
/// starting with `#` are notes.
pub fn pages_in(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// "12 files (1 set of 10 parts, none missing), 3 pages for the browser,
/// 14 left out"
pub fn summary(found: &FoundFiles) -> String {
    let files = found.sets.iter().map(|s| s.files.len()).sum::<usize>() + found.files.len();
    let mut parts = vec![count(files, "file")];
    for set in &found.sets {
        let missing = match set.missing.len() {
            0 => "none missing".to_string(),
            n => format!("{n} missing"),
        };
        parts.push(format!(
            "set {} of {} parts, {missing}",
            set.name,
            set.files.len()
        ));
    }
    if !found.host_pages.is_empty() {
        parts.push(format!(
            "{} for the browser",
            count(found.host_pages.len(), "page")
        ));
    }
    let s = &found.skipped;
    let left_out = s.ads + s.shorteners + s.pages + s.not_files + s.unreachable + s.local;
    if left_out > 0 {
        parts.push(format!("{left_out} left out"));
    }
    if s.unreachable > 0 {
        parts.push(format!("{} unreachable", s.unreachable));
    }
    parts.join(", ")
}

fn count(n: usize, word: &str) -> String {
    match n {
        1 => format!("1 {word}"),
        n => format!("{n} {word}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::{FileSet, FoundFile, HostPage, Skipped};

    fn file(name: &str) -> FoundFile {
        FoundFile {
            url: format!("https://a.example/{name}"),
            name: name.to_string(),
            size_bytes: Some(1),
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
    fn a_list_skips_notes_and_blank_lines() {
        let list =
            "# game pages\nhttps://a.example/one\n\n  https://b.example/two  \n#https://c.example/";
        assert_eq!(
            pages_in(list),
            ["https://a.example/one", "https://b.example/two"]
        );
    }

    #[test]
    fn one_line_says_what_a_page_gave() {
        let found = FoundFiles {
            page: "https://a.example/".to_string(),
            title: None,
            sets: vec![FileSet {
                name: "g.part*.rar".to_string(),
                files: vec![file("g.part1.rar"), file("g.part2.rar")],
                missing: vec![3],
                size_bytes: Some(2),
            }],
            files: vec![file("readme.pdf")],
            host_pages: vec![HostPage {
                url: "https://h.example/x".to_string(),
                name: "g.part4.rar".to_string(),
                link_text: String::new(),
            }],
            skipped: Skipped {
                ads: 2,
                unreachable: 1,
                ..Skipped::default()
            },
            release: None,
            more_in_browser: false,
        };
        assert_eq!(
            summary(&found),
            "3 files, set g.part*.rar of 2 parts, 1 missing, 1 page for the browser, 3 left out, 1 unreachable"
        );
    }
}
