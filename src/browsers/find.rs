//! Which browsers are on this computer, and the programs that open them.

use super::Browser;
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;

/// The browsers found, in the order they are listed, with their programs.
pub fn installed() -> Vec<(Browser, PathBuf)> {
    Browser::ALL
        .into_iter()
        .filter_map(|browser| Some((browser, program_of(browser)?)))
        .collect()
}

#[cfg(unix)]
fn program_of(browser: Browser) -> Option<PathBuf> {
    let names: &[&str] = match browser {
        Browser::Chrome => &["google-chrome", "google-chrome-stable"],
        Browser::Edge => &["microsoft-edge", "microsoft-edge-stable"],
        Browser::Brave => &["brave-browser", "brave"],
        Browser::Chromium => &["chromium", "chromium-browser"],
        Browser::Vivaldi => &["vivaldi", "vivaldi-stable"],
    };
    on_path(&std::env::var_os("PATH")?, names)
}

/// From `App Paths`, where each browser's setup names its program: for this
/// user, then for the whole computer.
#[cfg(windows)]
fn program_of(browser: Browser) -> Option<PathBuf> {
    use crate::nmhost::registry::{get_default, get_default_of_computer};
    let file = match browser {
        Browser::Chrome => "chrome.exe",
        Browser::Edge => "msedge.exe",
        Browser::Brave => "brave.exe",
        Browser::Vivaldi => "vivaldi.exe",
        // Its program is chrome.exe too, so it can't be told from Chrome.
        Browser::Chromium => return None,
    };
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{file}");
    [get_default(&key), get_default_of_computer(&key)]
        .into_iter()
        .filter_map(|value| value.ok().flatten())
        .map(|value| without_quotes(&value).to_path_buf())
        .find(|program| program.is_file())
}

/// The first of `names` that is a file in one of the `PATH` folders in `path`.
#[cfg(unix)]
fn on_path(path: &std::ffi::OsStr, names: &[&str]) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| !folder.as_os_str().is_empty())
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|program| program.is_file())
}

/// A program's path as Windows keeps it, which may be in quotes.
#[cfg(any(windows, test))]
fn without_quotes(text: &str) -> &Path {
    Path::new(text.trim().trim_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn a_browser_is_found_by_any_of_its_names() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(b.join("chromium")).unwrap();
        std::fs::write(b.join("google-chrome-stable"), "").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(
            on_path(&path, &["google-chrome", "google-chrome-stable"]),
            Some(b.join("google-chrome-stable"))
        );
        assert_eq!(
            on_path(&path, &["chromium"]),
            None,
            "a folder is no program"
        );
        assert_eq!(on_path(std::ffi::OsStr::new(""), &["google-chrome"]), None);
    }

    #[test]
    fn a_path_in_quotes_is_read() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(without_quotes(chrome), Path::new(chrome));
        assert_eq!(without_quotes(&format!("\"{chrome}\"")), Path::new(chrome));
    }

    #[test]
    fn every_browser_found_is_a_file_and_listed_once() {
        let found = installed();
        for (i, (browser, program)) in found.iter().enumerate() {
            assert!(program.is_file(), "{}", program.display());
            assert!(!found[..i].iter().any(|(b, _)| b == browser), "{browser:?}");
        }
    }
}
