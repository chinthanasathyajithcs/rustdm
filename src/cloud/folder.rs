//! Reading Google's public page of a shared Drive folder (spec MCP1b, 5.5).
//! It is not an official service: a page that is not understood is said to be
//! so, and never taken for an empty folder.

use super::pages::title;
use super::{recognise, CloudLink};
use crate::template::{collision_name, sanitize_component};
use std::collections::HashSet;
use std::time::Duration;
use url::Url;

/// How much of a folder is listed in one go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderLimits {
    pub files: usize,
    pub folders: usize,
    pub levels: usize,
    pub page_bytes: usize,
    pub time: Duration,
}

impl Default for FolderLimits {
    fn default() -> Self {
        Self {
            files: 500,
            folders: 50,
            levels: 10,
            page_bytes: 4 * 1024 * 1024,
            time: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderPage {
    pub name: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Folder {
        id: String,
        resource_key: Option<String>,
        name: String,
    },
    File {
        link: String,
        name: String,
    },
    /// Not a file, such as a Google Doc.
    Skipped {
        name: String,
    },
}

/// Why a folder could not be listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListingProblem {
    SignIn,
    Gone,
    TooBig,
    Unreadable,
    Empty,
    Unreachable(String),
}

pub const TOO_BIG: &str = "This folder is too big for one go. Give me one of its subfolders.";
pub const UNREADABLE: &str = "Couldn't read this folder; Google may have changed its page.";
pub const EMPTY: &str = "This folder is empty.";

/// What a folder's page lists; none when it is not a page we understand.
pub fn read_page(html: &str) -> Option<FolderPage> {
    let name = decode(title(html)?);
    let (_, list) = html.split_once("\"flip-entries\"")?;
    let entries = list
        .split("class=\"flip-entry\"")
        .skip(1)
        .map(read_entry)
        .collect::<Option<Vec<Entry>>>()?;
    Some(FolderPage { name, entries })
}

/// One entry; none when its link or name is not where we know them.
fn read_entry(html: &str) -> Option<Entry> {
    let href = decode(between(html, "href=\"", "\"")?);
    let name = decode(between(html, "flip-entry-title\">", "<")?);
    let what = Url::parse(&href).ok().and_then(|url| recognise(&url));
    Some(match what {
        Some(CloudLink::DriveFolder { id, resource_key }) => Entry::Folder {
            id,
            resource_key,
            name,
        },
        Some(CloudLink::DriveFile { id, resource_key }) => Entry::File {
            link: file_link(&id, resource_key.as_deref()),
            name,
        },
        _ => Entry::Skipped { name },
    })
}

fn file_link(id: &str, resource_key: Option<&str>) -> String {
    let key = resource_key
        .map(|key| format!("?resourcekey={key}"))
        .unwrap_or_default();
    format!("https://drive.google.com/file/d/{id}/view{key}")
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(start)?;
    rest.split_once(end).map(|(found, _)| found.trim())
}

/// HTML text as plain text. What is not an entity we know stays as it is.
fn decode(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let known = rest
            .find(';')
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        let (letter, used) = known.unwrap_or(('&', 1));
        out.push(letter);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// Safe names inside one folder, none of them used twice. Windows takes
/// "A.txt" and "a.txt" for the same file.
#[derive(Debug, Default)]
pub struct Names {
    used: HashSet<String>,
}

impl Names {
    /// `name` as one plain part under `parent` ("" for the top), as a path.
    pub fn place(&mut self, parent: &str, name: &str) -> String {
        let safe = sanitize_component(name);
        let part = if safe.is_empty() { "_" } else { &safe };
        let under = |part: &str| match parent {
            "" => part.to_string(),
            parent => format!("{parent}/{part}"),
        };
        let mut path = under(part);
        let mut n = 2;
        while !self.used.insert(path.to_lowercase()) {
            path = under(&collision_name(part, n));
            n += 1;
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::{name_units, NAME_LIMIT};

    const ROOT: &str = include_str!("../../tests/fixtures/cloud/root.html");

    fn counts(page: &FolderPage) -> (usize, usize, usize) {
        page.entries.iter().fold((0, 0, 0), |(d, f, s), e| match e {
            Entry::Folder { .. } => (d + 1, f, s),
            Entry::File { .. } => (d, f + 1, s),
            Entry::Skipped { .. } => (d, f, s + 1),
        })
    }

    #[test]
    fn real_pages_are_read_whole() {
        for (html, name, wanted) in [
            (ROOT, "gdown", (9, 5, 2)),
            (
                include_str!("../../tests/fixtures/cloud/files_51.html"),
                "files_51",
                (0, 51, 0),
            ),
            (
                include_str!("../../tests/fixtures/cloud/files_100.html"),
                "files_100",
                (0, 100, 0),
            ),
        ] {
            let page = read_page(html).expect(name);
            assert_eq!(page.name, name);
            assert_eq!(counts(&page), wanted, "{name}");
        }
    }

    #[test]
    fn a_google_doc_named_like_an_office_file_is_still_not_a_file() {
        let page = read_page(ROOT).unwrap();
        assert!(page.entries.contains(&Entry::Skipped {
            name: "gdown.docx".to_string()
        }));
        assert!(page.entries.contains(&Entry::File {
            link: "https://drive.google.com/file/d/13AhW1Z1GYGaiTpJ0Pr2TTXoQivb6jx-a/view"
                .to_string(),
            name: "gdown.pptx".to_string()
        }));
        assert!(page.entries.contains(&Entry::Folder {
            id: "1oow464Z4Et95RAwtRZn6dLOFb_YYpLwL".to_string(),
            resource_key: None,
            name: "deep_folder".to_string()
        }));
    }

    fn page_with(entries: &str) -> String {
        format!("<title>A &amp; B</title><div class=\"flip-entries\">{entries}</div>")
    }

    fn entry(href: &str, name: &str) -> String {
        format!(
            "<div class=\"flip-entry\" id=\"entry-x\"><a href=\"{href}\"><div class=\"flip-entry-title\">{name}</div></a></div>"
        )
    }

    #[test]
    fn names_and_links_are_decoded() {
        let id = "1AbC-def_GHIjklMNOpqrSTUvwxYZ01234";
        let html = page_with(&entry(
            &format!("https://drive.google.com/file/d/{id}/view?usp=x&amp;resourcekey=0-k"),
            "Tom &amp; Jerry&#39;s &lt;1&gt; &quot;x&quot; &#x0DC3;&#3540; &bogus; &#xD800;",
        ));
        let page = read_page(&html).unwrap();
        assert_eq!(page.name, "A & B");
        assert_eq!(
            page.entries,
            vec![Entry::File {
                link: format!("https://drive.google.com/file/d/{id}/view?resourcekey=0-k"),
                name: "Tom & Jerry's <1> \"x\" \u{0DC3}\u{0DD4} &bogus; &#xD800;".to_string()
            }]
        );
    }

    #[test]
    fn a_link_elsewhere_in_a_folder_is_never_followed() {
        let html = page_with(&entry(
            "https://evil.example/file/d/1AbCdefGHIjkl/view",
            "x.exe",
        ));
        assert_eq!(
            read_page(&html).unwrap().entries,
            vec![Entry::Skipped {
                name: "x.exe".to_string()
            }]
        );
    }

    #[test]
    fn a_page_that_is_not_a_listing_is_not_an_empty_folder() {
        assert_eq!(read_page("<html><title>x</title></html>"), None);
        assert_eq!(read_page("<div class=\"flip-entries\"></div>"), None);
        assert_eq!(read_page(""), None);
        // Entries whose parts are gone: the page changed.
        let odd = page_with("<div class=\"flip-entry\" id=\"entry-x\"><b>new look</b></div>");
        assert_eq!(read_page(&odd), None);
        assert_eq!(read_page(&page_with("")).unwrap().entries, vec![]);
    }

    #[test]
    fn every_part_is_one_plain_name() {
        for (raw, wanted) in [
            ("..\\..\\Windows", "_.._Windows"),
            ("CON", "_CON"),
            ("a/b", "a_b"),
            ("...", "_"),
            ("", "_"),
            ("notes.pdf", "notes.pdf"),
        ] {
            assert_eq!(Names::default().place("", raw), wanted, "{raw:?}");
        }
        for letter in ["ශ", "🔴"] {
            let placed = Names::default().place("", &letter.repeat(300));
            assert!(name_units(&placed) <= NAME_LIMIT, "{}", name_units(&placed));
            assert!(placed.starts_with(letter));
        }
    }

    #[test]
    fn long_same_names_are_told_apart_and_still_fit() {
        let mut names = Names::default();
        let long = format!("{}.pdf", "a".repeat(300));
        let placed: HashSet<String> = (0..5).map(|_| names.place("", &long)).collect();
        assert_eq!(placed.len(), 5);
        assert!(placed.iter().all(|p| name_units(p) <= NAME_LIMIT));
    }

    #[test]
    fn same_names_are_told_apart() {
        let mut names = Names::default();
        let mut place = |parent: &str, name: &str| names.place(parent, name);
        assert_eq!(place("", "A.txt"), "A.txt");
        assert_eq!(place("", "a.txt"), "a (2).txt");
        assert_eq!(place("", "A.txt"), "A (3).txt");
        assert_eq!(place("Week 1", "A.txt"), "Week 1/A.txt");
        assert_eq!(place("week 1", "a.txt"), "week 1/a (2).txt");
        assert_eq!(place("", "Week 1"), "Week 1");
        assert_eq!(place("", "week 1"), "week 1 (2)");
    }
}
