//! The dashboard's side of connecting a browser: what it knows about each
//! one, when "Connect your browser" opens by itself, and what its keys do.

use crate::browsers::{self, connect, find, seen, Browser};
use crate::tools::release::now_unix;
use crate::tui::action::{Action, BrowserRequest};
use crate::tui::copy::copy_text;
use crate::tui::dialogs::connect::ConnectDialog;
use crate::tui::dialogs::Dialog;
use crate::tui::state::{App, Screen};
use std::path::{Path, PathBuf};

/// A browser on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserRow {
    pub browser: Browser,
    pub program: PathBuf,
    /// When its extension last talked to rustdm (Unix seconds).
    pub last_seen: Option<u64>,
}

impl App {
    /// Look for the browsers and the extension's files, once at the start.
    pub fn find_browsers(&mut self, data_dir: &Path) {
        self.browsers = find::installed()
            .into_iter()
            .map(|(browser, program)| BrowserRow {
                browser,
                program,
                last_seen: None,
            })
            .collect();
        self.extension_folder = browsers::extension_folder();
        self.refresh_browsers(data_dir, now_unix());
    }

    /// Read again when each browser was last heard.
    pub fn refresh_browsers(&mut self, data_dir: &Path, now: u64) {
        for row in &mut self.browsers {
            row.last_seen = seen::load(data_dir, row.browser).map(|s| s.last_seen);
        }
        for dialog in &mut self.dialogs {
            if let Dialog::Connect(d) = dialog {
                d.update(&self.browsers, now);
            }
        }
    }

    /// Whether what is shown now says which browsers are connected.
    pub fn shows_browsers(&self) -> bool {
        self.screen == Screen::Settings
            || self.dialogs.iter().any(|d| matches!(d, Dialog::Connect(_)))
    }

    /// Open "Connect your browser" by itself: while no browser was ever heard
    /// and the user hasn't said to stop. Only a dashboard that can remember
    /// that answer asks.
    pub fn offer_browsers(&mut self, now: u64) {
        let useful = self.extension_folder.is_some()
            && !self.browsers.is_empty()
            && self.browsers.iter().all(|b| b.last_seen.is_none());
        let asked_not_to = self.browsers_not_offered || self.prefs_path.is_none();
        if useful && !asked_not_to && self.dialogs.is_empty() {
            let dialog = self.connect_dialog(now).offered();
            self.dialogs.push(Dialog::Connect(Box::new(dialog)));
        }
    }

    fn connect_dialog(&self, now: u64) -> ConnectDialog {
        ConnectDialog::new(self.browsers.clone(), self.extension_folder.clone(), now)
    }

    /// Enter on a browser in Settings: open the window on it and connect it.
    pub fn connect_from_settings(&mut self, browser: Browser) -> Option<Action> {
        let can_connect = self.extension_folder.is_some();
        let dialog = self.connect_dialog(now_unix());
        self.dialogs.push(Dialog::Connect(Box::new(dialog)));
        can_connect.then_some(Action::Browser(BrowserRequest::Connect(browser)))
    }

    /// Do what the window asked for.
    pub fn carry_out(&mut self, request: BrowserRequest) {
        match request {
            BrowserRequest::Connect(browser) => {
                let result = self.start_connecting(browser);
                if let Some(d) = self.connect_window() {
                    d.started(browser, now_unix(), result);
                }
            }
            BrowserRequest::Copy { text, what } => {
                let result = copy_text(&text)
                    .map(|()| what)
                    .map_err(|e| format!("Couldn't copy the {what}: {e}"));
                if let Some(d) = self.connect_window() {
                    d.copied(result);
                }
            }
            BrowserRequest::StopOffering => {
                self.browsers_not_offered = true;
                self.dialogs.pop();
                self.notify("You can connect a browser in Settings (s).", false);
                self.save_prefs("choice");
            }
        }
    }

    fn connect_window(&mut self) -> Option<&mut ConnectDialog> {
        self.dialogs.iter_mut().find_map(|d| match d {
            Dialog::Connect(d) => Some(d.as_mut()),
            _ => None,
        })
    }

    fn start_connecting(&self, browser: Browser) -> Result<(), String> {
        connect::register(browser)?;
        let row = self.browsers.iter().find(|b| b.browser == browser);
        let program = row.map(|b| b.program.as_path()).unwrap_or(Path::new(""));
        connect::open(program).map_err(|e| format!("Open {} yourself: {e}", browser.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{DownloadStatus, WaitReason};
    use crate::tui::state::test_support::summary;

    const NOW: u64 = 1_000_000;

    /// A dashboard that found Chrome and Edge and the extension's files.
    fn app(dir: &Path) -> App {
        let row = |browser| BrowserRow {
            browser,
            program: PathBuf::from("browser"),
            last_seen: None,
        };
        App {
            browsers: vec![row(Browser::Chrome), row(Browser::Edge)],
            extension_folder: Some(dir.join("extension")),
            ..App::with_prefs(&dir.join("dashboard.json"))
        }
    }

    fn is_offered(mut app: App) -> bool {
        app.offer_browsers(NOW);
        !app.dialogs.is_empty()
    }

    #[test]
    fn the_window_opens_by_itself_only_while_it_is_of_use() {
        let dir = tempfile::tempdir().unwrap();
        let new = || app(dir.path());
        assert!(is_offered(new()));
        assert!(!is_offered(App {
            browsers: Vec::new(),
            ..new()
        }));
        assert!(!is_offered(App {
            extension_folder: None,
            ..new()
        }));
        assert!(!is_offered(App {
            prefs_path: None,
            ..new()
        }));

        seen::mark(dir.path(), Browser::Edge, "aaaa", NOW).unwrap();
        let mut heard = new();
        heard.refresh_browsers(dir.path(), NOW);
        assert_eq!(heard.browsers[1].last_seen, Some(NOW));
        assert!(!is_offered(heard), "one connected browser is enough");
    }

    #[test]
    fn dont_ask_again_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = app(dir.path());
        first.offer_browsers(NOW);
        first.carry_out(BrowserRequest::StopOffering);
        assert!(first.dialogs.is_empty());
        assert!(!is_offered(app(dir.path())), "the next start too");
    }

    #[test]
    fn the_first_download_is_asked_about_over_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.offer_browsers(NOW);
        let mut d = summary("dl_1", DownloadStatus::Waiting);
        d.wait_reason = Some(WaitReason::ChooseFolder);
        app.refresh_downloads(vec![d]);
        assert!(matches!(app.dialogs.last(), Some(Dialog::Save(_))));
        assert_eq!(app.dialogs.len(), 2, "the window is still under it");
    }
}
