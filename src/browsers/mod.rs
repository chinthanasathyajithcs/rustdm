//! The browsers rustdm's extension runs in: which are on this computer, which
//! have talked to rustdm, and where the extension's files are.

pub mod caller;
pub mod check;
pub mod connect;
pub mod files;
pub mod find;
pub mod seen;
pub mod store;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The extension's folder beside rdm, as the Windows setup puts it there.
const EXTENSION_FOLDER: &str = "extension";
/// Where the .deb and .rpm put it.
const PACKAGED_EXTENSION: &str = "/usr/share/rustdm/extension";

/// A browser the extension can be added to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Chromium,
    Vivaldi,
}

impl Browser {
    pub const ALL: [Browser; 5] = [
        Browser::Chrome,
        Browser::Edge,
        Browser::Brave,
        Browser::Chromium,
        Browser::Vivaldi,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Chromium => "Chromium",
            Browser::Vivaldi => "Vivaldi",
        }
    }

    /// The address of its extensions page.
    pub fn extensions_page(self) -> &'static str {
        match self {
            Browser::Chrome | Browser::Chromium => "chrome://extensions",
            Browser::Edge => "edge://extensions",
            Browser::Brave => "brave://extensions",
            Browser::Vivaldi => "vivaldi://extensions",
        }
    }

    /// The name of its note in rustdm's data folder.
    fn key(self) -> String {
        self.name().to_lowercase()
    }

    /// Where the extensions page has its Developer mode switch.
    pub fn developer_switch(self) -> &'static str {
        match self {
            Browser::Edge => "on the left",
            _ => "at the top right",
        }
    }

    /// The browser the program at `path` (or with this file name) is.
    pub fn of_program(path: &str) -> Option<Browser> {
        // Linux says so of a program that was updated while it runs.
        let path = path.strip_suffix(" (deleted)").unwrap_or(path);
        let path = path.replace('\\', "/").to_lowercase();
        let file = path.rsplit('/').next().unwrap_or_default();
        match file.strip_suffix(".exe").unwrap_or(file) {
            // Some Chromium packages call their program chrome too.
            "chrome" if path.contains("chromium") => Some(Browser::Chromium),
            "chrome" => Some(Browser::Chrome),
            "msedge" => Some(Browser::Edge),
            "brave" => Some(Browser::Brave),
            "chromium" | "chromium-browser" => Some(Browser::Chromium),
            "vivaldi" | "vivaldi-bin" => Some(Browser::Vivaldi),
            _ => None,
        }
    }
}

/// The extension that came with the rdm at `exe`: beside it, or where the
/// Linux packages put it. `None` when its files are not there.
pub fn extension_folder_of(exe: &Path) -> Option<PathBuf> {
    let beside = exe.parent().map(|dir| dir.join(EXTENSION_FOLDER));
    let packaged = exe
        .starts_with("/usr/bin")
        .then(|| PathBuf::from(PACKAGED_EXTENSION));
    beside
        .into_iter()
        .chain(packaged)
        .find(|folder| folder.join("manifest.json").is_file())
}

/// The extension that came with this rdm.
pub fn extension_folder() -> Option<PathBuf> {
    extension_folder_of(&crate::mcp::install::this_rdm().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_known_by_its_program() {
        for (path, browser) in [
            (
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                Browser::Chrome,
            ),
            ("chrome.exe", Browser::Chrome),
            ("/opt/google/chrome/chrome", Browser::Chrome),
            ("/opt/google/chrome-beta/chrome", Browser::Chrome),
            ("/opt/google/chrome/chrome (deleted)", Browser::Chrome),
            ("msedge.exe", Browser::Edge),
            ("/opt/microsoft/msedge/msedge", Browser::Edge),
            ("Brave.exe", Browser::Brave),
            ("/opt/brave.com/brave/brave", Browser::Brave),
            ("/usr/lib/chromium/chromium", Browser::Chromium),
            (
                "/snap/chromium/2900/usr/lib/chromium-browser/chrome",
                Browser::Chromium,
            ),
            ("vivaldi.exe", Browser::Vivaldi),
            ("/opt/vivaldi/vivaldi-bin", Browser::Vivaldi),
        ] {
            assert_eq!(Browser::of_program(path), Some(browser), "{path}");
        }
        for path in [
            "cmd.exe",
            "explorer.exe",
            "/usr/bin/bash",
            "chromedriver.exe",
            "/opt/chrome/rdm",
            "",
        ] {
            assert_eq!(Browser::of_program(path), None, "{path}");
        }
    }

    #[test]
    fn each_browser_has_its_own_extensions_page() {
        assert_eq!(Browser::Chrome.extensions_page(), "chrome://extensions");
        assert_eq!(Browser::Edge.extensions_page(), "edge://extensions");
        assert_eq!(Browser::Brave.extensions_page(), "brave://extensions");
    }

    #[test]
    fn the_extension_is_found_where_rustdm_was_installed() {
        let home = tempfile::tempdir().unwrap();
        // A folder of the user's own choosing, with a space in it.
        let app = home.path().join("My Apps").join("rustdm");
        std::fs::create_dir_all(app.join("extension")).unwrap();
        let exe = app.join("rdm.exe");
        assert_eq!(
            extension_folder_of(&exe),
            None,
            "an empty folder is no extension"
        );
        std::fs::write(app.join("extension").join("manifest.json"), "{}").unwrap();
        assert_eq!(extension_folder_of(&exe), Some(app.join("extension")));
    }
}
