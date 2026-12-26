//! What the dashboard remembers between runs: the height of the details
//! panel and its own window's size and place. Kept in `dashboard.json` in
//! rustdm's data folder.

use crate::tui::window::WindowPlace;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// The file name, inside rustdm's data folder.
pub const FILE_NAME: &str = "dashboard.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardPrefs {
    /// Rows of the details panel, borders included; `None` means the default.
    #[serde(default)]
    pub details_rows: Option<u16>,
    /// The dashboard's own window (opened by a shortcut), if it was ever moved
    /// or resized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowPlace>,
    /// "Don't ask again" was chosen: "Connect your browser" no longer opens
    /// by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub browsers_not_offered: bool,
    /// The newer rustdm the user answered "Later" to: it isn't offered again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_later: Option<String>,
    /// The welcome page was shown and answered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub welcomed: bool,
    /// The guide was shown and closed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guided: bool,
}

/// The saved prefs; a missing or unreadable file means the defaults.
pub fn load(path: &Path) -> DashboardPrefs {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Save `prefs`, creating the folder; written to a temporary file first so a
/// crash never leaves half a file.
pub fn save(path: &Path, prefs: &DashboardPrefs) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec(prefs).map_err(io::Error::other)?;
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_means_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join(FILE_NAME)), DashboardPrefs::default());
    }

    #[test]
    fn a_broken_file_means_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load(&path), DashboardPrefs::default());
        std::fs::write(&path, r#"{"details_rows": "tall"}"#).unwrap();
        assert_eq!(load(&path), DashboardPrefs::default());
    }

    #[test]
    fn saved_prefs_load_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let prefs = DashboardPrefs {
            details_rows: Some(9),
            ..Default::default()
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"details_rows":9}"#
        );
    }

    #[test]
    fn the_window_place_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let prefs = DashboardPrefs {
            details_rows: Some(9),
            window: Some(WindowPlace {
                left: -1600,
                top: 20,
                width: 1400,
                height: 820,
                maximized: true,
            }),
            browsers_not_offered: true,
            update_later: Some("9.0.0".to_string()),
            welcomed: true,
            guided: true,
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path), prefs);
    }

    #[test]
    fn a_file_from_before_the_window_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, r#"{"details_rows":12}"#).unwrap();
        let prefs = load(&path);
        assert_eq!(prefs.details_rows, Some(12));
        assert_eq!(prefs.window, None);
    }

    #[test]
    fn save_creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join(FILE_NAME);
        save(&path, &DashboardPrefs::default()).unwrap();
        assert!(path.exists());
    }
}
