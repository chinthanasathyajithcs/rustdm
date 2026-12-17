//! Every link on a web page, with the words it shows. Relative links are made
//! whole against the page (or its `<base href>`); links that lead nowhere a
//! download could be (`javascript:`, `mailto:`, this page's own `#parts`) are
//! dropped, and a link seen twice is kept once.

use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use url::Url;

/// Longest link text kept: enough to tell "Part 07 (Mirror 2)" from an ad.
const MAX_TEXT_CHARS: usize = 120;
/// Most links taken from a page the browser read: a paste of parts or a big
/// download page holds far fewer.
pub const MAX_SEEN_LINKS: usize = 1000;
/// Longest title kept from a page the browser read.
const MAX_TITLE_CHARS: usize = 300;

/// One link as the user's browser showed it (`a.href`, already whole, and
/// its words). From the extension: checked again before use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenLink {
    pub url: String,
    #[serde(default)]
    pub text: String,
}

/// A page as the user's browser showed it: what scripts built, what a
/// sign-in shows, what an encrypted paste holds once opened.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenPage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub links: Vec<SeenLink>,
}

/// One link as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageLink {
    pub url: Url,
    /// The words of the link, spaces tidied; may be empty (an image link).
    pub text: String,
    /// The file name written after the link's `#`, which `url` no longer
    /// holds: see `judge::file_name_in_fragment`.
    pub name_hint: Option<String>,
}

impl PageLink {
    /// The name of the file the link is named after: in its path, else after
    /// its `#`.
    pub fn file_name(&self) -> Option<String> {
        super::judge::file_name_in(&self.url).or_else(|| self.name_hint.clone())
    }
}

/// What the page holds: its title, its links in page order, and where it
/// sends the browser by itself (`<meta http-equiv="refresh">`), if anywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLinks {
    pub title: Option<String>,
    pub links: Vec<PageLink>,
    pub refresh: Option<Url>,
}

/// Read `html`, served at `page`.
pub fn page_links(html: &str, page: &Url) -> PageLinks {
    let document = Html::parse_document(html);
    let base = select_first(&document, "base[href]")
        .and_then(|href| page.join(&href).ok())
        .unwrap_or_else(|| page.clone());
    let title = selector("title")
        .and_then(|s| document.select(&s).next())
        .map(|t| tidy(&t.text().collect::<String>()))
        .filter(|t| !t.is_empty());
    let mut seen = HashSet::new();
    let links = selector("a[href]")
        .map(|s| {
            document
                .select(&s)
                .filter_map(|a| {
                    let href = a.value().attr("href")?;
                    let text = a.text().collect::<String>();
                    let text = if text.trim().is_empty() {
                        a.value().attr("title").unwrap_or_default().to_string()
                    } else {
                        text
                    };
                    page_link(href, &text, &base, page)
                })
                .filter(|link| seen.insert(link.url.clone()))
                .collect()
        })
        .unwrap_or_default();
    let refresh = refresh_target(&document, &base, page);
    PageLinks {
        title,
        links,
        refresh,
    }
}

/// Where `<meta http-equiv="refresh" content="3; url=…">` sends the browser.
fn refresh_target(document: &Html, base: &Url, page: &Url) -> Option<Url> {
    let s = selector("meta[http-equiv][content]")?;
    let content = document.select(&s).find_map(|meta| {
        let equiv = meta.value().attr("http-equiv")?;
        equiv
            .eq_ignore_ascii_case("refresh")
            .then(|| meta.value().attr("content"))
            .flatten()
    })?;
    let (_, target) = content.split_once(';')?;
    let target = target.trim();
    let (key, value) = target.split_once('=')?;
    if !key.trim().eq_ignore_ascii_case("url") {
        return None;
    }
    whole_link(value.trim().trim_matches(['\'', '"']), base, page)
}

/// The links of a page the browser read, kept by the same rules as links
/// read from HTML: whole http or https links only, names after `#` kept,
/// each link once, at most `MAX_SEEN_LINKS`.
pub fn seen_links(page: &Url, seen: &SeenPage) -> PageLinks {
    let mut kept = HashSet::new();
    let links = seen
        .links
        .iter()
        .filter_map(|link| page_link(&link.url, &link.text, page, page))
        .filter(|link| kept.insert(link.url.clone()))
        .take(MAX_SEEN_LINKS)
        .collect();
    let title = seen
        .title
        .as_deref()
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|t| t.chars().take(MAX_TITLE_CHARS).collect::<String>())
        .filter(|t| !t.is_empty());
    PageLinks {
        title,
        links,
        refresh: None,
    }
}

/// One link from `href` and its words, made whole against `base`.
fn page_link(href: &str, text: &str, base: &Url, page: &Url) -> Option<PageLink> {
    let name_hint = base
        .join(href.trim())
        .ok()
        .and_then(|u| super::judge::file_name_in_fragment(&u));
    let url = whole_link(href, base, page)?;
    Some(PageLink {
        url,
        text: tidy(text),
        name_hint,
    })
}

/// `href` made whole, when it can lead to a file: http or https, and not a
/// place on this same page.
fn whole_link(href: &str, base: &Url, page: &Url) -> Option<Url> {
    let mut url = base.join(href.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let mut without_fragment = url.clone();
    without_fragment.set_fragment(None);
    let mut this_page = page.clone();
    this_page.set_fragment(None);
    if without_fragment == this_page {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn selector(css: &str) -> Option<Selector> {
    Selector::parse(css).ok()
}

fn select_first(document: &Html, css: &str) -> Option<String> {
    let s = selector(css)?;
    let element = document.select(&s).next()?;
    element.value().attr("href").map(str::to_string)
}

/// Spaces and line breaks squeezed to single spaces, cut to a short length.
fn tidy(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TEXT_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Url {
        Url::parse("https://games.example/posts/big-game.html").unwrap()
    }

    fn urls(found: &PageLinks) -> Vec<String> {
        found.links.iter().map(|l| l.url.to_string()).collect()
    }

    #[test]
    fn links_the_browser_saw_are_kept_by_the_same_rules() {
        let seen = SeenPage {
            title: Some("  Big   Game  ".to_string()),
            links: vec![
                SeenLink {
                    url: "https://host.example/f/pz8s#Big_Game.part01.rar".to_string(),
                    text: " https://host.example/f/pz8s ".to_string(),
                },
                SeenLink {
                    url: "https://host.example/f/pz8s#other-anchor".to_string(),
                    text: "again".to_string(),
                },
                SeenLink {
                    url: "javascript:void(0)".to_string(),
                    text: "Menu".to_string(),
                },
                SeenLink {
                    url: "https://games.example/posts/big-game.html#comments".to_string(),
                    text: "Comments".to_string(),
                },
                SeenLink {
                    url: "/relative/part02.rar".to_string(),
                    text: "Part 2".to_string(),
                },
            ],
        };
        let found = seen_links(&page(), &seen);
        assert_eq!(found.title.as_deref(), Some("Big Game"));
        assert_eq!(
            urls(&found),
            [
                "https://host.example/f/pz8s",
                "https://games.example/relative/part02.rar"
            ],
            "whole http links once; not this page; not script links"
        );
        assert_eq!(
            found.links[0].name_hint.as_deref(),
            Some("Big_Game.part01.rar")
        );
        assert_eq!(found.links[0].text, "https://host.example/f/pz8s");
    }

    #[test]
    fn a_page_the_browser_read_gives_at_most_the_limit() {
        let seen = SeenPage {
            title: None,
            links: (0..MAX_SEEN_LINKS + 50)
                .map(|n| SeenLink {
                    url: format!("https://a.example/f{n}.zip"),
                    text: String::new(),
                })
                .collect(),
        };
        assert_eq!(seen_links(&page(), &seen).links.len(), MAX_SEEN_LINKS);
    }

    #[test]
    fn a_page_that_sends_you_on_names_where() {
        let html = r#"<meta http-equiv="REFRESH" content="5; URL='/cdn/tool.zip'">"#;
        let found = page_links(html, &page());
        assert_eq!(
            found.refresh.map(|u| u.to_string()).as_deref(),
            Some("https://games.example/cdn/tool.zip")
        );
        let plain = page_links(r#"<meta http-equiv="refresh" content="30">"#, &page());
        assert_eq!(plain.refresh, None, "a reload of the same page");
    }

    #[test]
    fn links_are_made_whole_against_the_page() {
        let html = r#"<a href="files/game.part01.rar">Part 1</a>
            <a href="/dl/game.part02.rar">Part 2</a>
            <a href="https://mirror.example/game.part03.rar">Part 3</a>"#;
        assert_eq!(
            urls(&page_links(html, &page())),
            [
                "https://games.example/posts/files/game.part01.rar",
                "https://games.example/dl/game.part02.rar",
                "https://mirror.example/game.part03.rar",
            ]
        );
    }

    #[test]
    fn a_base_href_moves_relative_links() {
        let html = r#"<head><base href="https://cdn.example/uploads/"></head>
            <a href="game.zip">Get it</a>"#;
        assert_eq!(
            urls(&page_links(html, &page())),
            ["https://cdn.example/uploads/game.zip"]
        );
    }

    #[test]
    fn links_that_lead_to_no_file_are_dropped() {
        let html = r##"<a href="#comments">Comments</a>
            <a href="javascript:void(0)">Download</a>
            <a href="mailto:me@example.com">Mail</a>
            <a href="ftp://old.example/a.zip">FTP</a>
            <a href="big-game.html#top">Top</a>
            <a href="real.zip">Real</a>"##;
        assert_eq!(
            urls(&page_links(html, &page())),
            ["https://games.example/posts/real.zip"]
        );
    }

    #[test]
    fn a_link_seen_twice_is_kept_once_and_fragments_go() {
        let html = r#"<a href="a.zip">A</a><a href="a.zip#x">A again</a>"#;
        let found = page_links(html, &page());
        assert_eq!(urls(&found), ["https://games.example/posts/a.zip"]);
        assert_eq!(found.links[0].text, "A");
    }

    #[test]
    fn the_text_is_tidied_and_an_image_link_uses_its_title() {
        let html = r#"<a href="a.zip">  Part
              <b>01</b>   (Mirror 2) </a>
            <a href="b.zip" title="Fast download"><img src="btn.png"></a>"#;
        let found = page_links(html, &page());
        assert_eq!(found.links[0].text, "Part 01 (Mirror 2)");
        assert_eq!(found.links[1].text, "Fast download");
    }

    #[test]
    fn the_title_is_read_and_messy_html_still_works() {
        let html = "<title>  Big Game  v1.2 </title><p><a href=a.zip>A<a href=b.zip>B";
        let found = page_links(html, &page());
        assert_eq!(found.title.as_deref(), Some("Big Game v1.2"));
        assert_eq!(found.links.len(), 2);
    }

    #[test]
    fn long_link_text_is_cut() {
        let html = format!(r#"<a href="a.zip">{}</a>"#, "x".repeat(500));
        assert_eq!(
            page_links(&html, &page()).links[0].text.len(),
            MAX_TEXT_CHARS
        );
    }
}
