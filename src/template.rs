use std::path::{Path, PathBuf};

fn is_reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// A character that shows nothing but changes how a text reads or sorts:
/// zero-width spaces, direction marks (`photo\u{202e}gpj.exe` shows as
/// `photoexe.jpg`) and tag characters. Not the two joiners, which Sinhala,
/// Arabic and emoji are written with.
pub(crate) fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

pub fn sanitize_component(raw: &str) -> String {
    // 1. Strip control characters (U+0000 to U+001F, U+007F) and the
    // invisible ones that disguise a name.
    let s: String = raw
        .chars()
        .filter(|&c| {
            let u = c as u32;
            !(u <= 0x1F || u == 0x7F || is_invisible(c))
        })
        .collect();

    // 2. Replace each of < > : " / \ | ? * with _.
    let s: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            other => other,
        })
        .collect();

    // 3. If the result is . or .., return an empty string.
    if s == "." || s == ".." {
        return String::new();
    }

    // 4. Trim leading and trailing dots and spaces.
    let s = s.trim_matches(|c: char| c == '.' || c == ' ');

    // 5. If the part before the first dot is a reserved device name, prefix _.
    let stem = match s.split_once('.') {
        Some((before, _)) => before,
        None => s,
    };

    let s = if is_reserved_device_name(stem) {
        format!("_{s}")
    } else {
        s.to_string()
    };

    // 6. Cap the length, keeping a short ending such as `.mp4`.
    cap_keeping_ending(&s, NAME_LIMIT)
}

/// The longest ending rustdm puts after a file's name while it works on it
/// (a pieces stream's state file, while a new one is being written).
pub const LONGEST_WORK_ENDING: &str = ".part.pieces.tmp";

/// The most a made-safe name may take, so that the name with any work ending
/// still fits the 255 a file system allows.
pub const NAME_LIMIT: usize = 255 - LONGEST_WORK_ENDING.len();

/// An ending this short or shorter is kept when a long name is cut.
const KEPT_ENDING: usize = 16;

/// How long `name` is where the 255 limit counts: UTF-16 units on Windows,
/// bytes elsewhere.
pub fn name_units(name: &str) -> usize {
    if cfg!(windows) {
        name.encode_utf16().count()
    } else {
        name.len()
    }
}

/// The start of `text` that fits in `limit` units, never splitting a letter.
pub fn cap_units(text: &str, limit: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += name_units(c.encode_utf8(&mut [0; 4]));
            used <= limit
        })
        .collect()
}

/// `name` cut to `limit` units; a short ending after the last dot stays.
pub fn cap_keeping_ending(name: &str, limit: usize) -> String {
    if name_units(name) <= limit {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= KEPT_ENDING => {
            let ending = &name[dot..];
            let stem = cap_units(&name[..dot], limit - name_units(ending));
            format!("{}{ending}", stem.trim_end_matches([' ', '.']))
        }
        _ => cap_units(name, limit)
            .trim_end_matches([' ', '.'])
            .to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub downloads: String,
    pub host: String,
    pub name: String,
    pub date: String,
}

pub fn split_stem_ext(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(0) => (name.to_string(), String::new()),
        Some(i) => (name[..i].to_string(), name[i + 1..].to_string()),
        None => (name.to_string(), String::new()),
    }
}

/// Fill in the `{token}`s of `template` in one pass, so text inside a token's
/// value (such as a server-supplied name containing `{date}`) is never expanded.
/// Unknown tokens and unclosed braces are kept as written.
pub fn expand(template: &str, tokens: &Tokens) -> String {
    let s_host = sanitize_component(&tokens.host);
    let s_name = sanitize_component(&tokens.name);
    let (stem, ext) = split_stem_ext(&s_name);
    let s_date = sanitize_component(&tokens.date);
    let value = |token: &str| -> Option<&str> {
        match token {
            "downloads" => Some(&tokens.downloads),
            "host" => Some(&s_host),
            "name" => Some(&s_name),
            "stem" => Some(&stem),
            "ext" => Some(&ext),
            "date" => Some(&s_date),
            _ => None,
        }
    };

    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after
            .find('}')
            .and_then(|close| Some((close, value(&after[..close])?)))
        {
            Some((close, v)) => {
                out.push_str(v);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_content_disposition(cd: &str) -> (Option<String>, Option<String>) {
    let mut filename_star = None;
    let mut filename = None;

    for part in cd.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "filename*" {
                let val = val.trim_matches('"');
                let pieces: Vec<&str> = val.splitn(3, '\'').collect();
                if pieces.len() == 3 {
                    let encoded = pieces[2];
                    let decoded = percent_encoding::percent_decode_str(encoded)
                        .decode_utf8_lossy()
                        .to_string();
                    if !decoded.is_empty() {
                        filename_star = Some(decoded);
                    }
                }
            } else if key == "filename" {
                let val = val.trim_matches('"');
                if !val.is_empty() {
                    filename = Some(val.to_string());
                }
            }
        }
    }

    (filename_star, filename)
}

pub fn pick_name(content_disposition: Option<&str>, url: &url::Url) -> String {
    let dropbox = url
        .host_str()
        .is_some_and(|host| host.ends_with(".dl.dropboxusercontent.com"));
    let given = content_disposition.filter(|cd| {
        // What Dropbox says when it gives no name.
        !dropbox || parse_content_disposition(cd) != (None, Some("unspecified".to_string()))
    });
    if let Some(cd) = given {
        let (star, plain) = parse_content_disposition(cd);
        if let Some(name) = star {
            return name;
        }
        if let Some(name) = plain {
            return name;
        }
    }

    if is_dropbox_zip(url) {
        return "Dropbox folder.zip".to_string();
    }
    if let Some(mut segments) = url.path_segments() {
        if let Some(last) = segments.rfind(|s| !s.is_empty()) {
            let decoded = percent_encoding::percent_decode_str(last)
                .decode_utf8_lossy()
                .to_string();
            if !decoded.is_empty() {
                return decoded;
            }
        }
    }

    "download".to_string()
}

/// True for the address Dropbox sends a folder's zip from.
fn is_dropbox_zip(url: &url::Url) -> bool {
    url.host_str()
        .is_some_and(|host| host.ends_with(".dl.dropboxusercontent.com"))
        && url.path().starts_with("/zip_download_get/")
}

/// `name` for what `final_url` sends: a Dropbox subfolder's link looks like a
/// file's, so its zip gets the ending its name lacks.
pub fn with_zip_ending(name: &str, final_url: &url::Url) -> String {
    if is_dropbox_zip(final_url) && !name.to_ascii_lowercase().ends_with(".zip") {
        format!("{name}.zip")
    } else {
        name.to_string()
    }
}

pub fn is_inside(base: &str, candidate: &str) -> bool {
    let has_prefix = if let Some(rem) = candidate.strip_prefix(base) {
        if base.ends_with('\\') || base.ends_with('/') {
            true
        } else {
            rem.starts_with('\\') || rem.starts_with('/')
        }
    } else {
        false
    };

    if !has_prefix {
        return false;
    }

    for seg in candidate.split(['\\', '/']) {
        if seg == ".." {
            return false;
        }
    }

    true
}

/// `path` with the system's own separators: `C:\dl/a.zip` is `C:\dl\a.zip` on
/// Windows, where Explorer is particular about them.
pub fn native_path(path: &Path) -> PathBuf {
    path.components().collect()
}

/// `file_name` with a number, such as "a (2).pdf". The name is cut where needed
/// so that the number always fits: one cut off would give the first name again.
pub fn collision_name(file_name: &str, n: u32) -> String {
    let (stem, ext) = split_stem_ext(file_name);
    let (stem, ending) = match ext.as_str() {
        "" => (stem, format!(" ({n})")),
        // As in `cap_keeping_ending`: a long ending is no ending.
        long if long.len() >= KEPT_ENDING && name_units(file_name) + 12 > NAME_LIMIT => {
            (file_name.to_string(), format!(" ({n})"))
        }
        ext => (stem, format!(" ({n}).{ext}")),
    };
    let room = NAME_LIMIT.saturating_sub(name_units(&ending));
    if name_units(&stem) <= room {
        return format!("{stem}{ending}");
    }
    let cut = cap_units(&stem, room);
    format!("{}{ending}", cut.trim_end_matches([' ', '.']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(downloads: &str, name: &str) -> Tokens {
        Tokens {
            downloads: downloads.to_string(),
            host: "example.com".to_string(),
            name: name.to_string(),
            date: "2026-10-14".to_string(),
        }
    }

    #[test]
    fn sanitize_table() {
        let cases = [
            ("..", ""),
            ("../../evil.exe", "_.._evil.exe"), // review focus 2
            ("a<b>.txt", "a_b_.txt"),
            ("  x. ", "x"),
            ("a\u{7}b", "ab"),
            ("CON", "_CON"),                // review focus 3
            ("nul.txt", "_nul.txt"),        // review focus 3
            ("COM1.log", "_COM1.log"),      // review focus 3
            ("console.txt", "console.txt"), // not reserved: stem is "console"
        ];
        for (raw, want) in cases {
            assert_eq!(sanitize_component(raw), want, "input {raw:?}");
        }
    }

    #[test]
    fn a_long_name_leaves_room_for_the_work_endings() {
        let name = sanitize_component(&"a".repeat(300));
        assert_eq!(name_units(&name), NAME_LIMIT);
        assert!(name_units(&format!("{name}{LONGEST_WORK_ENDING}")) <= 255);
    }

    #[test]
    fn a_long_name_keeps_its_ending() {
        let name = sanitize_component(&format!("{}.mp4", "a".repeat(300)));
        assert!(name.ends_with(".mp4"), "{name}");
        assert_eq!(name_units(&name), NAME_LIMIT);
    }

    #[test]
    fn a_long_sinhala_name_is_cut_between_letters_and_fits() {
        let name = sanitize_component(&format!("{}.mkv", "සිංහල".repeat(80)));
        assert!(name.ends_with(".mkv"), "{name}");
        assert!(name_units(&name) <= NAME_LIMIT);
        assert!(name_units(&format!("{name}{LONGEST_WORK_ENDING}")) <= 255);
    }

    #[test]
    fn cap_units_never_splits_a_letter() {
        assert_eq!(cap_units("ab", 5), "ab");
        assert_eq!(cap_units("abcdef", 3), "abc");
        // Each Sinhala letter is 3 bytes on Linux and 1 unit on Windows.
        let cut = cap_units("සිංහල", 4);
        assert!("සිංහල".starts_with(&cut));
        assert!(name_units(&cut) <= 4);
    }

    #[test]
    fn hostile_name_stays_inside_base() {
        // review focus 2
        let t = tokens("C:\\Users\\me\\Downloads", "../../evil.exe");
        let out = expand("{downloads}\\{name}", &t);
        assert_eq!(out, "C:\\Users\\me\\Downloads\\_.._evil.exe");
        assert!(is_inside("C:\\Users\\me\\Downloads", &out));
    }

    #[test]
    fn is_inside_rejects_escapes_and_prefix_tricks() {
        assert!(!is_inside(
            "C:\\Users\\me\\Downloads",
            "C:\\Users\\me\\Downloads\\..\\..\\Windows\\x"
        ));
        assert!(!is_inside(
            "C:\\Users\\me\\Downloads",
            "C:\\Users\\me\\Downloads2\\x"
        ));
    }

    #[test]
    fn split_stem_ext_handles_dotfiles_and_multi_dot() {
        assert_eq!(
            split_stem_ext("file.tar.gz"),
            ("file.tar".into(), "gz".into())
        );
        assert_eq!(split_stem_ext(".bashrc"), (".bashrc".into(), "".into()));
    }

    #[test]
    fn a_numbered_name_still_fits_so_the_number_is_never_cut_off() {
        for name in [
            format!("{}.pdf", "a".repeat(300)),
            "a".repeat(300),
            "ශ".repeat(300),
            format!("a.{}", "b".repeat(300)),
        ] {
            let name = sanitize_component(&name);
            let mut seen = std::collections::HashSet::from([name.clone()]);
            for n in [1, 2, 10, 1000] {
                let numbered = collision_name(&name, n);
                assert!(name_units(&numbered) <= NAME_LIMIT, "{numbered}");
                // What the engine makes of it is the same name.
                assert_eq!(sanitize_component(&numbered), numbered);
                assert!(numbered.contains(&format!("({n})")), "{numbered}");
                assert!(seen.insert(numbered));
            }
        }
        assert_eq!(collision_name("a.pdf", 2), "a (2).pdf");
    }

    #[test]
    fn a_cut_name_never_ends_in_a_space_or_a_dot() {
        for end in [" ", "."] {
            let name = format!("{}{end}{}", "a".repeat(NAME_LIMIT - 1), "b".repeat(50));
            assert_eq!(sanitize_component(&name), "a".repeat(NAME_LIMIT - 1));
        }
    }

    #[test]
    fn dropbox_names() {
        let file =
            url::Url::parse("https://x.dl.dropboxusercontent.com/cd/0/inline/a.pdf").unwrap();
        let zip =
            url::Url::parse("https://x.dl.dropboxusercontent.com/zip_download_get/Cwe").unwrap();
        // Dropbox says "unspecified" when it gives no name.
        let unspecified = Some("attachment; filename=unspecified");
        assert_eq!(pick_name(unspecified, &file), "a.pdf");
        assert_eq!(pick_name(None, &zip), "Dropbox folder.zip");
        assert_eq!(pick_name(unspecified, &zip), "Dropbox folder.zip");
        assert_eq!(
            pick_name(Some("attachment; filename=\"Photos.zip\""), &zip),
            "Photos.zip"
        );
        // Elsewhere, "unspecified" is a name like any other.
        let other = url::Url::parse("https://example.com/b.bin").unwrap();
        assert_eq!(pick_name(unspecified, &other), "unspecified");
    }

    #[test]
    fn a_dropbox_zip_has_its_ending() {
        let zip =
            url::Url::parse("https://x.dl.dropboxusercontent.com/zip_download_get/Cwe").unwrap();
        let file = url::Url::parse("https://x.dl.dropboxusercontent.com/cd/0/inline/A").unwrap();
        assert_eq!(with_zip_ending("Week 1", &zip), "Week 1.zip");
        assert_eq!(with_zip_ending("a.ZIP", &zip), "a.ZIP");
        assert_eq!(with_zip_ending("LICENSE", &file), "LICENSE");
        let other = url::Url::parse("https://example.com/zip_download_get/x").unwrap();
        assert_eq!(with_zip_ending("Week 1", &other), "Week 1");
    }

    #[test]
    fn pick_name_priority() {
        let u = url::Url::parse("https://x.test/dir/file%20one.iso").unwrap();
        assert_eq!(
            pick_name(Some("attachment; filename*=UTF-8''na%C3%AFve.zip"), &u),
            "naïve.zip"
        );
        assert_eq!(
            pick_name(Some("attachment; filename=\"a.txt\""), &u),
            "a.txt"
        );
        assert_eq!(pick_name(None, &u), "file one.iso");
        let root = url::Url::parse("https://x.test/").unwrap();
        assert_eq!(pick_name(None, &root), "download");
    }

    #[test]
    fn collision_names_use_numbered_suffix() {
        assert_eq!(collision_name("file.iso", 1), "file (1).iso");
        assert_eq!(collision_name("README", 2), "README (2)");
    }

    #[test]
    fn token_values_are_never_expanded_again() {
        let t = tokens("/dl", "{date} {downloads}.zip");
        assert_eq!(
            expand("{downloads}/{name}", &t),
            "/dl/{date} {downloads}.zip"
        );
        assert_eq!(
            expand("{stem}-{date}.{ext}", &t),
            "{date} {downloads}-2026-10-14.zip"
        );
    }

    #[cfg(windows)]
    #[test]
    fn paths_are_written_with_backslashes_on_windows() {
        let tidy = |p: &str| native_path(Path::new(p)).into_os_string();
        assert_eq!(
            tidy(r"C:\Users\me\Downloads/a b.zip"),
            r"C:\Users\me\Downloads\a b.zip"
        );
        assert_eq!(tidy(r"\\nas\share\x/y.zip"), r"\\nas\share\x\y.zip");
        assert_eq!(tidy("D:/y.zip"), r"D:\y.zip");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_in_a_name_is_left_alone_elsewhere() {
        let path = Path::new(r"/dl/odd\name.zip");
        assert_eq!(native_path(path).into_os_string(), path.as_os_str());
    }

    #[test]
    fn unknown_or_unclosed_braces_are_kept_as_written() {
        let t = tokens("/dl", "a.bin");
        assert_eq!(expand("{downloads}/{nope}/{name", &t), "/dl/{nope}/{name");
    }

    #[test]
    fn characters_that_disguise_a_name_are_dropped() {
        // Shown as `photoexe.jpg` without this.
        assert_eq!(sanitize_component("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(sanitize_component("a\u{200b}b\u{feff}.zip"), "ab.zip");
        let sinhala = "\u{0dc1}\u{0dca}\u{200d}\u{0dbb}\u{0dd3}.mp4";
        assert_eq!(
            sanitize_component(sinhala),
            sinhala,
            "joiners are letters' own"
        );
    }
}
