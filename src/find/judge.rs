//! What a link on a download page probably is, from the link alone: a file
//! (its name ends like one), worth a look (its path talks about downloads),
//! or something to skip (an ad, a link shortener, an ordinary page). Only
//! files and links worth a look are checked on the network.

use url::Url;

/// What a link probably is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The name ends like a file: check it.
    File,
    /// No file name, but the path or query talks about downloads: check it.
    Maybe,
    Skip(SkipReason),
}

/// Why a link was skipped without checking it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// An ad network.
    Ad,
    /// A link shortener: an ad page stands between it and any file.
    Shortener,
    /// An ordinary page: the site's menus, comments, other posts.
    Page,
}

/// Endings of the files people download from pages like these.
const FILE_ENDINGS: &[&str] = &[
    // archives and disc images
    "zip", "rar", "7z", "tar", "gz", "tgz", "xz", "bz2", "zst", "iso", "img", "dmg", "cab",
    // programs and packages
    "exe", "msi", "msix", "apk", "deb", "rpm", "appimage", "pkg", "jar",
    // game and disc data
    "bin", "cue", "pak", // documents and books
    "pdf", "epub", "mobi", "azw3", "djvu", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
    // video and sound
    "mp4", "mkv", "avi", "mov", "webm", "m4v", "mp3", "flac", "wav", "m4a", "ogg", "opus",
    // other downloads
    "torrent", "srt",
];

/// Endings of pictures. A page's pictures are listed only when it links to no
/// other files: beside a real download they are its screenshots.
const PICTURE_ENDINGS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "tif", "tiff", "bmp", "svg", "psd", "heic", "avif",
];

/// Ad networks seen on download pages; a host ending in one is an ad.
const AD_HOSTS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "adservice.google.com",
    "popads.net",
    "popcash.net",
    "propellerads.com",
    "adsterra.com",
    "exoclick.com",
    "juicyads.com",
    "hilltopads.net",
    "clickadu.com",
    "trafficjunky.net",
    "onclickads.net",
];

/// Link shorteners, which put ad pages before the real link.
const SHORTENERS: &[&str] = &[
    "bit.ly",
    "tinyurl.com",
    "adf.ly",
    "ouo.io",
    "ouo.press",
    "shrinkme.io",
    "shrinkearn.com",
    "linkvertise.com",
    "exe.io",
    "gplinks.co",
    "droplink.co",
    "adfoc.us",
    "sh.st",
    "bc.vc",
    "cutt.ly",
    "is.gd",
    "t.co",
];

/// Words in a path or query that point at a file without naming it.
const DOWNLOAD_WORDS: &[&str] = &[
    "download",
    "downloads",
    "dl",
    "get",
    "file",
    "files",
    "attachment",
];

/// Words on a link that offer a download, though its address doesn't say so.
const DOWNLOAD_TEXT_WORDS: &[&str] = &["mirror", "dl"];

/// Judge one link by its address and, when the address looks like an
/// ordinary page, by its words ("Download", "Mirror 2").
pub fn judge_link(url: &Url, text: &str) -> Verdict {
    match judge(url) {
        Verdict::Skip(SkipReason::Page) if text_offers_download(text) => Verdict::Maybe,
        verdict => verdict,
    }
}

/// Whether a link's words offer a download.
pub fn text_offers_download(text: &str) -> bool {
    let text = text.to_lowercase();
    text.contains("download")
        || text
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| DOWNLOAD_TEXT_WORDS.contains(&word))
}

/// Judge one link.
pub fn judge(url: &Url) -> Verdict {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if on_any(&host, AD_HOSTS) {
        return Verdict::Skip(SkipReason::Ad);
    }
    if on_any(&host, SHORTENERS) {
        return Verdict::Skip(SkipReason::Shortener);
    }
    if file_ending(url).is_some() {
        return Verdict::File;
    }
    if talks_about_downloads(url) {
        return Verdict::Maybe;
    }
    Verdict::Skip(SkipReason::Page)
}

/// The file ending of the link's last path part, when it is a known one or a
/// numbered piece (`.001`, `.r00`, `.z01`).
pub fn file_ending(url: &Url) -> Option<String> {
    name_ending(url.path_segments()?.next_back()?)
}

/// The last path part that is named like a file (decoded), wherever it sits:
/// a file host's page often comes after the name (`…/game.rar/file`).
pub fn file_name_in(url: &Url) -> Option<String> {
    url.path_segments()?
        .rfind(|part| name_ending(part).is_some())
        .map(|part| {
            percent_encoding::percent_decode_str(part)
                .decode_utf8_lossy()
                .into_owned()
        })
}

/// The file name after the `#` (`…/pz8s3hqei9jc#Game.part01.rar`), as
/// some pastes write it; the browser never sends it, so it names the link.
pub fn file_name_in_fragment(url: &Url) -> Option<String> {
    let name = percent_encoding::percent_decode_str(url.fragment()?)
        .decode_utf8_lossy()
        .into_owned();
    let name = name.trim();
    (!name.contains('/') && name_ending(name).is_some()).then(|| name.to_string())
}

/// Whether a file of this name is of a kind people download by itself.
pub(super) fn is_usual_download(name: &str) -> bool {
    name_ending(name).is_some()
}

/// Whether a file of this name is a picture.
pub fn is_picture(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ending)| PICTURE_ENDINGS.contains(&ending.to_ascii_lowercase().as_str()))
}

/// The ending of `name` when it is a known file ending or a numbered piece.
fn name_ending(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let (_, ending) = name.rsplit_once('.')?;
    let numbered = |prefix: &str, digits: usize| {
        ending.len() == prefix.len() + digits
            && ending.starts_with(prefix)
            && ending[prefix.len()..].bytes().all(|b| b.is_ascii_digit())
    };
    let known =
        FILE_ENDINGS.contains(&ending) || numbered("", 3) || numbered("r", 2) || numbered("z", 2);
    known.then(|| ending.to_string())
}

/// True when `host` is one of `list` or below one of them.
fn on_any(host: &str, list: &[&str]) -> bool {
    list.iter()
        .any(|entry| host == *entry || host.ends_with(&format!(".{entry}")))
}

fn talks_about_downloads(url: &Url) -> bool {
    let words = url
        .path_segments()
        .into_iter()
        .flatten()
        .map(str::to_ascii_lowercase)
        .chain(url.query_pairs().map(|(key, _)| key.to_ascii_lowercase()))
        .collect::<Vec<_>>();
    words
        .iter()
        .any(|word| DOWNLOAD_WORDS.contains(&word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_after_the_hash_names_the_file() {
        let url = |s: &str| Url::parse(s).unwrap();
        assert_eq!(
            file_name_in_fragment(&url("https://h.example/pz8s#Big_Game.part01.rar")).as_deref(),
            Some("Big_Game.part01.rar")
        );
        assert_eq!(
            file_name_in_fragment(&url("https://h.example/p#My%20Game.7z")).as_deref(),
            Some("My Game.7z")
        );
        assert_eq!(
            file_name_in_fragment(&url("https://h.example/p#comments")),
            None
        );
        assert_eq!(file_name_in_fragment(&url("https://h.example/p")), None);
    }

    #[test]
    fn a_page_link_that_offers_a_download_is_worth_a_look() {
        let url = Url::parse("https://tools.example/go/9").unwrap();
        for text in ["Download", "Free DOWNLOAD (64-bit)", "Mirror 2", "DL link"] {
            assert_eq!(judge_link(&url, text), Verdict::Maybe, "{text}");
        }
        for text in ["Home", "Mirrored posts", "Handle", ""] {
            assert_eq!(
                judge_link(&url, text),
                Verdict::Skip(SkipReason::Page),
                "{text}"
            );
        }
        let ad = Url::parse("https://ad.doubleclick.net/click").unwrap();
        assert_eq!(
            judge_link(&ad, "Download"),
            Verdict::Skip(SkipReason::Ad),
            "words never undo an ad"
        );
    }

    fn verdict(link: &str) -> Verdict {
        judge(&Url::parse(link).unwrap())
    }

    #[test]
    fn names_that_end_like_files_are_files() {
        for link in [
            "https://a.example/game.part01.rar",
            "https://a.example/Game.ISO",
            "https://a.example/setup.exe?token=1",
            "https://a.example/movie.mkv",
            "https://a.example/book.pdf",
            "https://a.example/archive.7z.001",
            "https://a.example/old.r07",
            "https://a.example/split.z01",
        ] {
            assert_eq!(verdict(link), Verdict::File, "{link}");
        }
    }

    #[test]
    fn download_paths_without_a_name_are_worth_a_look() {
        for link in [
            "https://host.example/download/8f3a2c",
            "https://host.example/dl/abc",
            "https://host.example/file/123/",
            "https://host.example/index.php?file=42",
        ] {
            assert_eq!(verdict(link), Verdict::Maybe, "{link}");
        }
    }

    #[test]
    fn ads_and_shorteners_are_skipped() {
        assert_eq!(
            verdict("https://ad.doubleclick.net/x/game.zip"),
            Verdict::Skip(SkipReason::Ad)
        );
        assert_eq!(
            verdict("https://propellerads.com/go?x=1"),
            Verdict::Skip(SkipReason::Ad)
        );
        assert_eq!(
            verdict("https://ouo.io/AbC123"),
            Verdict::Skip(SkipReason::Shortener)
        );
        assert_eq!(
            verdict("https://bit.ly/3xyz"),
            Verdict::Skip(SkipReason::Shortener)
        );
    }

    #[test]
    fn ordinary_pages_are_skipped() {
        for link in [
            "https://games.example/",
            "https://games.example/category/action/",
            "https://games.example/posts/other-game.html",
            "https://twitter.com/share?url=x",
        ] {
            assert_eq!(verdict(link), Verdict::Skip(SkipReason::Page), "{link}");
        }
    }

    #[test]
    fn a_host_only_looking_like_an_ad_network_is_not_one() {
        assert_eq!(verdict("https://notdoubleclick.net/a.zip"), Verdict::File);
    }

    #[test]
    fn a_file_name_is_found_anywhere_in_the_path() {
        let name = |link: &str| file_name_in(&Url::parse(link).unwrap());
        assert_eq!(
            name("https://host.example/file/ab12/game.part01.rar/file").as_deref(),
            Some("game.part01.rar")
        );
        assert_eq!(
            name("https://host.example/f/My%20Game.zip").as_deref(),
            Some("My Game.zip")
        );
        assert_eq!(name("https://host.example/posts/a-page/"), None);
    }

    #[test]
    fn numbered_endings_must_be_exactly_numbered() {
        assert_eq!(
            file_ending(&Url::parse("https://a.example/a.0001").unwrap()),
            None
        );
        assert_eq!(
            file_ending(&Url::parse("https://a.example/a.rx1").unwrap()),
            None
        );
        assert_eq!(
            file_ending(&Url::parse("https://a.example/a.042").unwrap()),
            Some("042".to_string())
        );
    }
}
