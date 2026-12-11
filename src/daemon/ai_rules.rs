//! The rules for downloads an AI adds (spec MCP1, section 4.3): never a
//! browser sign-in, never into a system folder, and the user's OK before a
//! download goes outside the download folder or to the home network.

use crate::request_context::RequestContext;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use url::{Host, Url};

pub const NO_SIGN_IN: &str = "AI downloads never carry a browser sign-in";
pub const BLOCKED_FOLDER: &str = "AI downloads can't go into this folder";
pub const NETWORK_PATH: &str =
    "AI downloads can't go to a network path; ask the user for a folder on this computer";

/// A `\\server\share`, `//server/share`, `\\?\UNC\…` or `\\.\device` path.
/// Looking at one makes Windows connect to the server, so it is refused by
/// its text alone.
pub fn is_network_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.starts_with(r"\\") || text.starts_with("//")
}

/// The most characters of an AI app's name rustdm keeps.
const APP_NAME_CHARS: usize = 40;

/// An AI app's name as it gave it over MCP, made safe to keep and show: no
/// control characters, trimmed, the first 40 characters; nothing left is `None`.
pub fn clean_app_name(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    let name: String = kept.trim().chars().take(APP_NAME_CHARS).collect();
    (!name.is_empty()).then_some(name)
}

/// Unicode's invisible formatting marks: ones that flip the direction of the
/// text after them, zero-width spaces and joiners, the byte-order mark and the
/// soft hyphen. A name holding them could show as something else.
pub(crate) fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// How the log names an AI: `AI (codex)`, or `AI` when it gave no name.
pub fn who(app: Option<&str>) -> String {
    match app {
        Some(app) => format!("AI ({app})"),
        None => "AI".to_string(),
    }
}

/// An AI download may carry a Referer, a User-Agent and a page title, but no cookies.
pub fn refuse_sign_in(ctx: &RequestContext) -> Result<(), String> {
    if ctx.cookies.is_empty() {
        Ok(())
    } else {
        Err(NO_SIGN_IN.to_string())
    }
}

/// `path` with `.` and `..` worked out, and its deepest existing folder
/// replaced by the real one, so a link or junction cannot lead elsewhere.
pub fn normalise(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    let mut existing = clean.clone();
    let mut rest = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                rest.push(name.to_os_string());
                existing.pop();
            }
            None => break,
        }
    }
    let mut out = std::fs::canonicalize(&existing)
        .map(|real| without_verbatim_prefix(&real))
        .unwrap_or(existing);
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    out
}

/// Windows' `canonicalize` gives `\\?\C:\…`; the rest of the code writes `C:\…`.
pub(crate) fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderVerdict {
    Inside,
    Outside,
    Blocked,
}

/// Where `folder` is: inside the download folder, outside it, or inside a
/// folder AI downloads may never use. Every path is normalised first.
pub fn folder_verdict(folder: &Path, download_folder: &Path, blocked: &[PathBuf]) -> FolderVerdict {
    let folder = normalise(folder);
    if blocked.iter().any(|b| is_within(&folder, &normalise(b))) {
        FolderVerdict::Blocked
    } else if is_within(&folder, &normalise(download_folder)) {
        FolderVerdict::Inside
    } else {
        FolderVerdict::Outside
    }
}

/// True when `path` is `base` or below it, part by part (any case on Windows).
fn is_within(path: &Path, base: &Path) -> bool {
    let key = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| {
                let text = c.as_os_str().to_string_lossy().to_string();
                if cfg!(windows) {
                    text.to_lowercase()
                } else {
                    text
                }
            })
            .collect()
    };
    let (path, base) = (key(path), key(base));
    !base.is_empty() && path.len() >= base.len() && path[..base.len()] == base[..]
}

/// The system folders AI downloads may never go into: Windows, the program
/// folders, and the Startup folders (a file there runs when Windows starts).
pub fn blocked_folders() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    const STARTUP: &str = r"Microsoft\Windows\Start Menu\Programs\Startup";
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    [
        var("SystemRoot"),
        var("ProgramFiles"),
        var("ProgramFiles(x86)"),
        var("APPDATA").map(|p| p.join(STARTUP)),
        var("ProgramData").map(|p| p.join(STARTUP)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The link's host when it is this computer or the home network: `localhost`,
/// a `.local` name, or a loopback, private, link-local or unspecified address.
/// A name that only resolves to such an address is not caught.
pub fn local_host(url: &Url) -> Option<String> {
    let local = match url.host()? {
        Host::Domain(name) => {
            let name = name.to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Host::Ipv4(ip) => local_v4(ip),
        Host::Ipv6(ip) => local_v6(ip),
    };
    local.then(|| url.host_str().unwrap_or_default().to_string())
}

fn local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

fn local_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return local_v4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || first & 0xfe00 == 0xfc00 // unique local, fc00::/7
        || first & 0xffc0 == 0xfe80 // link local, fe80::/10
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request_context::ContextCookie;

    #[test]
    fn an_app_name_is_kept_as_it_is() {
        assert_eq!(
            clean_app_name("claude-code").as_deref(),
            Some("claude-code")
        );
    }

    #[test]
    fn an_app_name_loses_control_characters() {
        assert_eq!(clean_app_name("a\u{7}b\n").as_deref(), Some("ab"));
    }

    #[test]
    fn an_app_name_loses_invisible_characters_that_reorder_or_hide_text() {
        // Right-to-left override, zero-width space and joiner, byte-order mark.
        assert_eq!(
            clean_app_name("Cl\u{202E}au\u{200B}de\u{200D}\u{FEFF}").as_deref(),
            Some("Claude")
        );
        assert_eq!(clean_app_name("\u{2066}\u{200F}"), None);
    }

    #[test]
    fn an_app_name_keeps_its_first_40_characters() {
        assert_eq!(clean_app_name(&"x".repeat(50)), Some("x".repeat(40)));
    }

    #[test]
    fn an_empty_app_name_is_none() {
        assert_eq!(clean_app_name("  "), None);
    }

    fn context(cookies: Vec<ContextCookie>) -> RequestContext {
        RequestContext {
            cookies,
            referer: Some("https://example.com/page".to_string()),
            user_agent: None,
            title: None,
        }
    }

    #[test]
    fn cookies_are_refused_and_a_referer_alone_is_allowed() {
        let cookie: ContextCookie =
            serde_json::from_value(serde_json::json!({"name": "sid", "value": "x", "domain": "example.com", "path": "/", "secure": true, "host_only": true})).unwrap();
        assert_eq!(
            refuse_sign_in(&context(vec![cookie])),
            Err(NO_SIGN_IN.into())
        );
        assert_eq!(refuse_sign_in(&context(Vec::new())), Ok(()));
    }

    #[test]
    fn folders_inside_outside_and_blocked() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let system = root.path().join("Windows");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let blocked = vec![system.clone()];
        let verdict = |p: PathBuf| folder_verdict(&p, &downloads, &blocked);

        assert_eq!(verdict(downloads.clone()), FolderVerdict::Inside);
        assert_eq!(
            verdict(downloads.join("sub").join("deeper")),
            FolderVerdict::Inside
        );
        assert_eq!(
            verdict(downloads.join(".").join("sub")),
            FolderVerdict::Inside
        );
        assert_eq!(verdict(root.path().join("Desktop")), FolderVerdict::Outside);
        assert_eq!(
            verdict(downloads.join("..").join("Desktop")),
            FolderVerdict::Outside
        );
        assert_eq!(
            verdict(root.path().join("Downloads2")),
            FolderVerdict::Outside,
            "a name that only starts the same is not inside"
        );
        assert_eq!(verdict(system.join("x")), FolderVerdict::Blocked);
        assert_eq!(
            verdict(downloads.join("..").join("Windows").join("x")),
            FolderVerdict::Blocked
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_download_folder_that_leads_outside_is_outside() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, downloads.join("way-out")).unwrap();
        assert_eq!(
            folder_verdict(&downloads.join("way-out").join("x"), &downloads, &[]),
            FolderVerdict::Outside
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_spellings_of_the_download_folder_are_inside() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let other = downloads
            .to_string_lossy()
            .to_lowercase()
            .replace('\\', "/");
        assert_eq!(
            folder_verdict(&PathBuf::from(format!("{other}/sub/")), &downloads, &[]),
            FolderVerdict::Inside
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_download_folder_that_leads_outside_is_outside() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let link = downloads.join("way-out");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert_eq!(
            folder_verdict(&link.join("x"), &downloads, &[]),
            FolderVerdict::Outside
        );
    }

    #[test]
    fn local_and_home_network_hosts_are_caught() {
        for link in [
            "http://localhost/a",
            "http://LOCALHOST:8080/a",
            "http://nas.local/a",
            "http://127.0.0.1/a",
            "http://192.168.1.1/a",
            "http://10.0.0.2/a",
            "http://172.16.5.5/a",
            "http://169.254.1.1/a",
            "http://0.0.0.0/a",
            "http://[::1]/a",
            "http://[fd00::1]/a",
            "http://[fe80::1]/a",
            "http://[::ffff:192.168.1.1]/a",
        ] {
            assert!(local_host(&Url::parse(link).unwrap()).is_some(), "{link}");
        }
        for link in [
            "https://example.com/a",
            "http://172.32.0.1/a",
            "http://8.8.8.8/a",
            "http://[2001:db8::1]/a",
        ] {
            assert_eq!(local_host(&Url::parse(link).unwrap()), None, "{link}");
        }
        assert_eq!(
            local_host(&Url::parse("http://nas.local/x").unwrap()).as_deref(),
            Some("nas.local")
        );
    }
}
