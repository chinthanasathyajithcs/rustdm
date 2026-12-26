//! The dashboard's side of the welcome page: when it opens by itself, and
//! what it does with the browsers and AI apps the user picked.

use crate::mcp::install::{AiApp, PlaceState};
use crate::tui::dialogs::welcome::WelcomeDialog;
use crate::tui::dialogs::Dialog;
use crate::tui::screens::settings::claude_state;
use crate::tui::state::App;

impl App {
    /// Open the welcome page the first time this user opens the dashboard.
    pub fn offer_welcome(&mut self) {
        if !self.welcomed && self.prefs_path.is_some() && self.dialogs.is_empty() {
            let page = WelcomeDialog::new(&self.browsers, &self.ai_apps_here());
            self.dialogs.push(Dialog::Welcome(Box::new(page)));
        }
    }

    pub fn shows_welcome(&self) -> bool {
        self.dialogs.iter().any(|d| matches!(d, Dialog::Welcome(_)))
    }

    /// The user went on from the page: it doesn't open by itself again.
    pub fn welcome_answered(&mut self) {
        if !self.welcomed && self.shows_welcome() {
            self.welcomed = true;
            self.save_prefs("choice");
        }
    }

    /// The page was closed. "Connect your browser" opens by itself only for
    /// a user who wanted a browser connected.
    pub fn welcome_closed(&mut self, page: &WelcomeDialog) {
        self.welcomed = true;
        self.browsers_not_offered |= !page.chose_a_browser();
        self.save_prefs("choice");
    }

    /// Show on the page what is connected now.
    pub fn update_welcome(&mut self) {
        let apps = self.ai_apps_here();
        for dialog in &mut self.dialogs {
            if let Dialog::Welcome(page) = dialog {
                page.update(&self.browsers, &apps);
            }
        }
    }

    /// `which` was set up in the background; `answer` says how it went.
    pub fn app_connected(&mut self, which: AiApp, answer: &str) {
        for dialog in &mut self.dialogs {
            if let Dialog::Welcome(page) = dialog {
                page.answered(which, answer);
            }
        }
        self.update_welcome();
    }

    /// The AI apps on this computer, each with its state.
    fn ai_apps_here(&self) -> Vec<(AiApp, PlaceState)> {
        AiApp::ALL
            .into_iter()
            .filter(|app| {
                self.claude
                    .iter()
                    .any(|report| report.app == *app && report.app_is_here())
            })
            .map(|app| (app, claude_state(self, app)))
            .collect()
    }
}

#[cfg(test)]
mod tests;
