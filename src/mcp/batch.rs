//! Where a `download` call's files go (spec MCP1, 5.4 step 3), and which links
//! are cloud folders rustdm cannot open yet.

use crate::template::sanitize_component;
use std::path::{Path, PathBuf};
use url::Url;

/// The name of a batch folder when Claude gives none.
pub const DEFAULT_BATCH_NAME: &str = "rustdm downloads";

/// A new folder inside `base` for several files: named `subfolder` (made safe
/// as one plain name) or "rustdm downloads", with " (2)", " (3)"… when
/// `exists` says the name is taken.
pub fn batch_folder(
    base: &Path,
    subfolder: Option<&str>,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let name = folder_name(subfolder);
    let first = base.join(&name);
    if !exists(&first) {
        return first;
    }
    (2..)
        .map(|n| base.join(format!("{name} ({n})")))
        .find(|candidate| !exists(candidate))
        .expect("some number is free")
}

/// `subfolder` made safe as one plain folder name, or the default name.
pub fn folder_name(subfolder: Option<&str>) -> String {
    let safe = subfolder.map(sanitize_component).unwrap_or_default();
    if safe.is_empty() {
        DEFAULT_BATCH_NAME.to_string()
    } else {
        safe
    }
}

/// A shared Google Drive, Dropbox or OneDrive folder (MCP1b opens these).
pub fn is_cloud_folder(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = url.path();
    match host.as_str() {
        "drive.google.com" => path.contains("/folders/"),
        "www.dropbox.com" | "dropbox.com" => {
            path.starts_with("/scl/fo/") || path.starts_with("/sh/")
        }
        "1drv.ms" => path.starts_with("/f/"),
        "onedrive.live.com" => {
            path.contains("/folders") || url.query_pairs().any(|(k, _)| k == "id")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_batch_folder_and_the_default_name() {
        let base = Path::new("/d");
        assert_eq!(
            batch_folder(base, Some("Lectures"), |_| false),
            base.join("Lectures")
        );
        assert_eq!(
            batch_folder(base, None, |_| false),
            base.join("rustdm downloads")
        );
        assert_eq!(
            batch_folder(base, Some("  "), |_| false),
            base.join("rustdm downloads")
        );
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let base = Path::new("/d");
        let taken = [base.join("Lectures"), base.join("Lectures (2)")];
        let found = batch_folder(base, Some("Lectures"), |p| taken.iter().any(|t| t == p));
        assert_eq!(found, base.join("Lectures (3)"));
    }

    #[test]
    fn a_name_from_claude_stays_one_plain_folder_inside() {
        let base = Path::new("/d");
        for raw in [r"..\..\Windows", "../../etc", "a/b", "CON", "C:"] {
            let found = batch_folder(base, Some(raw), |_| false);
            assert_eq!(found.parent(), Some(base), "{raw} -> {found:?}");
            let name = found.file_name().unwrap().to_string_lossy().to_string();
            assert!(!name.contains(['/', '\\', ':']), "{raw} -> {name}");
            assert_ne!(name.to_ascii_uppercase(), "CON", "{raw}");
        }
    }

    #[test]
    fn cloud_folders_are_told_apart_from_files() {
        let yes = [
            "https://drive.google.com/drive/folders/1AbC?usp=sharing",
            "https://www.dropbox.com/scl/fo/abc/xyz?dl=0",
            "https://www.dropbox.com/sh/abc/xyz",
            "https://1drv.ms/f/s!Abc",
            "https://onedrive.live.com/?id=ABC%21123",
        ];
        let no = [
            "https://drive.google.com/file/d/1AbC/view",
            "https://www.dropbox.com/scl/fi/abc/report.pdf?dl=0",
            "https://example.com/folders/a.zip",
        ];
        for link in yes {
            assert!(is_cloud_folder(&Url::parse(link).unwrap()), "{link}");
        }
        for link in no {
            assert!(!is_cloud_folder(&Url::parse(link).unwrap()), "{link}");
        }
    }
}
