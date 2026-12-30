//! The TUI's state: what the daemon reported, what the user selected, and
//! what the last frame drew.

use crate::find::page::BROWSER_STEPS;
use crate::find::FoundFiles;
use crate::ipc::protocol::{
    DaemonLimits, DownloadDefaults, DownloadStatus, DownloadSummary, TelemetryTick, ToolInfo,
};
use crate::tui::action::Action;
use crate::tui::daemon_link::{ActionError, Outcome};
use crate::tui::dialogs::add::AddDialog;
use crate::tui::dialogs::blocked::BlockedDialog;
use crate::tui::dialogs::files::{note_text, FilesDialog};
use crate::tui::dialogs::quality::QualityDialog;
use crate::tui::dialogs::save::SaveDialog;
use crate::tui::dialogs::{Dialog, DialogTarget};
use crate::tui::screens::logs::LogsState;
use crate::tui::screens::settings::{SettingsField, SettingsState};
use ratatui::layout::Rect;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

/// Shown when an open quality list closes because its download is no longer listed.
const LIST_GONE: &str = "That download is gone.";
/// Shown when an open quality list closes because the quality was chosen elsewhere.
const LIST_CHOSEN: &str = "That video's quality was already chosen.";
/// "Find files" read the page and found nothing to download.
const NO_FILES_ON_PAGE: &str = "No downloadable files found on this page.";
/// Shown by the folder that Windows Security blocks, once its steps are closed.
pub(crate) const BLOCKED_HERE: &str =
    "Windows blocks this folder. Once allowed, press Enter again.";
/// Speed samples kept per download for the speed graph: about 30 s at 4 ticks a second.
pub const SPEED_HISTORY_LEN: usize = 120;
/// Notices kept for the Logs screen.
pub const NOTICE_HISTORY: usize = 200;

/// Status filters shown as tabs above the downloads table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    All,
    Active,
    Queued,
    Completed,
    Stopped,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::All,
        Tab::Active,
        Tab::Queued,
        Tab::Completed,
        Tab::Stopped,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Active => "Downloading",
            Tab::Queued => "Queued",
            Tab::Completed => "Completed",
            Tab::Stopped => "Stopped",
        }
    }

    pub fn includes(self, status: DownloadStatus) -> bool {
        match self {
            Tab::All => true,
            Tab::Active => matches!(
                status,
                DownloadStatus::Active
                    | DownloadStatus::Pausing
                    | DownloadStatus::Retrying
                    | DownloadStatus::Choosing
                    | DownloadStatus::Waiting
            ),
            Tab::Queued => status == DownloadStatus::Queued,
            Tab::Completed => status == DownloadStatus::Completed,
            Tab::Stopped => matches!(
                status,
                DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled
            ),
        }
    }

    pub(crate) fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub(crate) fn offset(self, delta: isize) -> Tab {
        let len = Tab::ALL.len() as isize;
        let next = (self.index() as isize + delta).rem_euclid(len);
        Tab::ALL[next as usize]
    }
}

/// The TUI's screens, in the order the header lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Downloads,
    Settings,
    Logs,
}

impl Screen {
    pub const ALL: [Screen; 3] = [Screen::Downloads, Screen::Settings, Screen::Logs];

    pub fn title(self) -> &'static str {
        match self {
            Screen::Downloads => "Downloads",
            Screen::Settings => "Settings",
            Screen::Logs => "Logs",
        }
    }
}

/// Toolbar buttons, in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Add,
    Pause,
    Resume,
    Cancel,
    Remove,
    Speed,
    Quit,
}

impl Button {
    pub const ALL: [Button; 7] = [
        Button::Add,
        Button::Pause,
        Button::Resume,
        Button::Cancel,
        Button::Remove,
        Button::Speed,
        Button::Quit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Button::Add => "+ Add",
            Button::Pause => "|| Pause",
            Button::Resume => "> Resume",
            Button::Cancel => "x Cancel",
            Button::Remove => "- Remove",
            Button::Speed => "~ Speed",
            Button::Quit => "Quit",
        }
    }
}

/// Screen areas the last frame drew, so a mouse click can find what it hit.
#[derive(Clone, Debug, Default)]
pub struct HitMap {
    /// The screen names in the header.
    pub screens: Vec<(Rect, Screen)>,
    pub buttons: Vec<(Rect, Button)>,
    pub tabs: Vec<(Rect, Tab)>,
    /// One entry per table row on screen, with that row's download id.
    pub rows: Vec<(Rect, String)>,
    /// Fields and buttons of the top dialog.
    pub dialog: Vec<(Rect, DialogTarget)>,
    /// One row per field on the Settings screen.
    pub settings: Vec<(Rect, SettingsField)>,
    /// The notice in the footer and the page it opens, when it has one.
    pub notice: Option<(Rect, String)>,
    /// The Downloads screen's details panel, when it is shown.
    pub details: Option<DetailsLayout>,
}

/// Where the details panel was drawn, so it can be resized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetailsLayout {
    /// The panel's top border: drag it to resize the panel.
    pub line: Rect,
    /// The panel's height, borders included.
    pub shown: u16,
    /// The most rows it may take, leaving the list its smallest height.
    pub max: u16,
    /// The row just below the panel.
    pub bottom: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
    /// The web page a click on it opens.
    pub page: Option<String>,
}

pub struct App {
    /// Every download the daemon knows, in queue order.
    pub downloads: Vec<DownloadSummary>,
    /// Latest telemetry per download id.
    pub ticks: HashMap<String, TelemetryTick>,
    pub speed_history: HashMap<String, VecDeque<u64>>,
    pub limits: Option<DaemonLimits>,
    /// What new downloads start with, as the daemon reports it.
    pub defaults: Option<DownloadDefaults>,
    /// The helper tools' state, as last read while Settings was open.
    pub tools: Vec<ToolInfo>,
    pub connected: bool,
    pub screen: Screen,
    /// The Help overlay is drawn over the current screen.
    pub help_open: bool,
    /// Open dialogs; the last one is on top and gets the keys.
    pub dialogs: Vec<Dialog>,
    pub settings: SettingsState,
    pub logs: LogsState,
    /// rdmd's log file, as its `ping` reports it.
    pub log_path: Option<PathBuf>,
    /// What AI apps did, newest first; fetched while the Logs screen is open.
    pub activity: Option<Vec<crate::ipc::protocol::ActivityEntry>>,
    pub tab: Tab,
    pub selected: Option<String>,
    /// Ids of the downloads this dashboard added. The first time one of them
    /// waits for a quality, its quality list opens by itself.
    pub own_adds: HashSet<String>,
    /// Own adds that turned out to be web pages (no video): their files are
    /// read next, one at a time, as Ctrl+F in Add would. (id, link)
    pub pages_to_read: Vec<(String, String)>,
    /// The page to read now, for the event loop: (link, failed download's id).
    pub page_read: Option<(String, String)>,
    /// Pages already read this way: one that fails again stays failed.
    pub pages_read: HashSet<String>,
    /// Browser downloads whose "where to save" dialog has opened by itself
    /// once; Enter on the row opens it again.
    pub asked_folders: HashSet<String>,
    /// Those the window already came forward for.
    pub came_forward_for: HashSet<String>,
    /// The window should come forward: a browser download waits for the user.
    pub wants_front: bool,
    /// A page the browser's panel asked to find files on, not yet shown.
    pub page_ask: Option<String>,
    /// Index of the first visible table row.
    pub table_offset: usize,
    pub notice: Option<Notice>,
    /// How many columns a notice that opens a web page has moved.
    pub notice_moved: usize,
    /// Where Claude is set up to use rustdm (the Settings screen's Claude rows).
    pub claude: Vec<crate::mcp::install::PlaceReport>,
    /// The browsers on this computer, and when each one's extension was heard.
    pub browsers: Vec<crate::tui::browsers::BrowserRow>,
    /// The extension's folder in this install, when its files are there.
    pub extension_folder: Option<PathBuf>,
    /// "Connect your browser" no longer opens by itself.
    pub browsers_not_offered: bool,
    /// A newer rustdm, as rdmd's daily check last found.
    pub newer_rustdm: Option<crate::update::Release>,
    /// The version "Later" was said to (see `prefs`).
    pub update_later: Option<String>,
    /// The welcome page was answered (see `prefs`).
    pub welcomed: bool,
    /// The guide was closed once (see `prefs`).
    pub guided: bool,
    /// Every notice shown, oldest first, up to `NOTICE_HISTORY`.
    pub history: VecDeque<Notice>,
    pub hits: HitMap,
    /// The height the user chose for the details panel, borders included.
    pub details_rows: u16,
    /// The details panel's top line is being dragged.
    pub dragging_split: bool,
    /// Where the dashboard's prefs are saved; `None` saves nothing (tests).
    pub prefs_path: Option<PathBuf>,
    /// The dashboard's own window, as last saved.
    pub window: Option<crate::tui::window::WindowPlace>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            downloads: Vec::new(),
            ticks: HashMap::new(),
            speed_history: HashMap::new(),
            limits: None,
            defaults: None,
            tools: Vec::new(),
            connected: false,
            screen: Screen::Downloads,
            help_open: false,
            dialogs: Vec::new(),
            settings: SettingsState::default(),
            logs: LogsState::default(),
            log_path: None,
            activity: None,
            tab: Tab::All,
            selected: None,
            own_adds: HashSet::new(),
            pages_to_read: Vec::new(),
            page_read: None,
            pages_read: HashSet::new(),
            asked_folders: HashSet::new(),
            came_forward_for: HashSet::new(),
            wants_front: false,
            page_ask: None,
            table_offset: 0,
            notice: None,
            notice_moved: 0,
            claude: Vec::new(),
            browsers: Vec::new(),
            extension_folder: None,
            browsers_not_offered: false,
            newer_rustdm: None,
            update_later: None,
            welcomed: false,
            guided: false,
            history: VecDeque::new(),
            hits: HitMap::default(),
            details_rows: crate::tui::screens::downloads::DETAILS_HEIGHT,
            dragging_split: false,
            prefs_path: None,
            window: None,
        }
    }
}

impl App {
    /// A fresh dashboard that keeps its prefs in `path`, starting from what
    /// was saved there.
    pub fn with_prefs(path: &std::path::Path) -> Self {
        let saved = crate::tui::prefs::load(path);
        Self {
            details_rows: saved
                .details_rows
                .unwrap_or(crate::tui::screens::downloads::DETAILS_HEIGHT),
            prefs_path: Some(path.to_path_buf()),
            window: saved.window,
            browsers_not_offered: saved.browsers_not_offered,
            update_later: saved.update_later,
            welcomed: saved.welcomed,
            guided: saved.guided,
            ..Self::default()
        }
    }

    /// What the dashboard remembers, as it stands now.
    pub fn prefs(&self) -> crate::tui::prefs::DashboardPrefs {
        crate::tui::prefs::DashboardPrefs {
            details_rows: Some(self.details_rows),
            window: self.window,
            browsers_not_offered: self.browsers_not_offered,
            update_later: self.update_later.clone(),
            welcomed: self.welcomed,
            guided: self.guided,
        }
    }

    /// What rdmd's daily check says now. A version that is news here is told
    /// in the footer. No window opens by itself: the user may be in the middle
    /// of something; it comes when the dashboard is opened next.
    pub fn set_newer_rustdm(&mut self, newer: Option<crate::update::Release>) {
        let known = self.newer_rustdm.as_ref().map(|r| r.version.clone());
        if let Some(newer) = newer
            .as_ref()
            .filter(|r| Some(&r.version) != known.as_ref())
        {
            self.show_notice(Notice {
                text: format!(
                    "rustdm {} is out: click here to get it, or see Settings (s).",
                    newer.version
                ),
                is_error: false,
                page: Some(newer.page()),
            });
        }
        self.newer_rustdm = newer;
    }

    /// Open "Update available" if a newer rustdm is out and "Later" wasn't
    /// said to it.
    pub fn offer_update(&mut self) {
        let Some(newer) = &self.newer_rustdm else {
            return;
        };
        let said_later = self.update_later.as_ref() == Some(&newer.version);
        if !said_later && self.prefs_path.is_some() && self.dialogs.is_empty() {
            let dialog = crate::tui::dialogs::update::UpdateDialog::new(newer);
            self.dialogs.push(Dialog::Update(dialog));
        }
    }

    /// The top dialog was closed without doing anything.
    pub fn close_dialog(&mut self) {
        match self.dialogs.pop() {
            Some(Dialog::Update(d)) => {
                self.update_later = Some(d.version().to_string());
                self.save_prefs("choice");
            }
            Some(Dialog::Welcome(page)) => self.welcome_closed(&page),
            Some(Dialog::Guide(_)) => self.guide_closed(),
            _ => {}
        }
    }

    /// Save what the dashboard remembers (nothing without a prefs path); a
    /// failure says which `thing` could not be saved.
    pub fn save_prefs(&mut self, thing: &str) {
        let Some(path) = self.prefs_path.clone() else {
            return;
        };
        if let Err(e) = crate::tui::prefs::save(&path, &self.prefs()) {
            self.notify(format!("Couldn't save the {thing}: {e}"), true);
        }
    }

    /// Downloads in the current tab, in queue order.
    pub fn visible(&self) -> Vec<&DownloadSummary> {
        self.downloads
            .iter()
            .filter(|d| self.tab.includes(d.status))
            .collect()
    }

    pub fn count(&self, tab: Tab) -> usize {
        self.downloads
            .iter()
            .filter(|d| tab.includes(d.status))
            .count()
    }

    pub fn selected_summary(&self) -> Option<&DownloadSummary> {
        let id = self.selected.as_ref()?;
        self.visible().into_iter().find(|d| &d.id == id)
    }

    /// Why `d` has had no new data for a while, while it is active.
    pub fn stall_of(&self, d: &DownloadSummary) -> Option<&str> {
        if d.status != DownloadStatus::Active {
            return None;
        }
        self.ticks.get(&d.id)?.stall.as_deref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.visible().iter().position(|d| &d.id == id)
    }

    /// Take the daemon's latest list. The first one opens the dashboard on the
    /// newest download, the one the user (or Claude) just added.
    pub fn refresh_downloads(&mut self, downloads: Vec<DownloadSummary>) {
        let opening = self.downloads.is_empty();
        self.set_downloads(downloads);
        if opening {
            self.select_newest();
        }
    }

    /// Select the download added last, wherever it is in the queue.
    fn select_newest(&mut self) {
        let number =
            |d: &&DownloadSummary| d.id.strip_prefix("dl_").and_then(|n| n.parse::<u64>().ok());
        if let Some(newest) = self.visible().into_iter().max_by_key(number) {
            self.selected = Some(newest.id.clone());
        }
    }

    /// Replace the list with the daemon's, which comes in queue order.
    pub fn set_downloads(&mut self, downloads: Vec<DownloadSummary>) {
        self.ticks
            .retain(|id, _| downloads.iter().any(|d| &d.id == id));
        self.speed_history
            .retain(|id, _| downloads.iter().any(|d| &d.id == id));
        let next_best = self.around_selection();
        self.downloads = downloads;
        self.keep_place(&next_best);
        self.close_stale_quality_lists();
        self.note_own_pages();
        self.open_own_quality_list();
        self.read_next_page();
        self.ask_where_to_save();
    }

    /// Whether a dialog is open that must not be covered. "Connect your
    /// browser" may be: the first download after connecting is how people try it.
    fn dialog_in_use(&self) -> bool {
        self.dialogs
            .iter()
            .any(|d| !matches!(d, Dialog::Connect(_)))
    }

    /// Whether a dialog may open by itself: never over a dialog in use or
    /// another screen.
    fn free_for_a_dialog(&self) -> bool {
        !self.dialog_in_use() && self.screen == Screen::Downloads && !self.help_open
    }

    /// Open the "where to save" dialog for a browser download that waits for
    /// its folder, select it, and ask for the window to come forward. Each
    /// opens by itself once, on the Downloads screen, and never over a dialog
    /// in use or a setting being typed: the window still comes forward then.
    fn ask_where_to_save(&mut self) {
        let downloads = &self.downloads;
        self.asked_folders
            .retain(|id| downloads.iter().any(|d| &d.id == id));
        self.came_forward_for
            .retain(|id| downloads.iter().any(|d| &d.id == id));
        for d in downloads.iter().filter(|d| waits_for_folder(d)) {
            self.wants_front |= self.came_forward_for.insert(d.id.clone());
        }
        if self.dialog_in_use() || self.help_open || self.settings.is_editing() {
            return;
        }
        let Some(d) = self
            .downloads
            .iter()
            .find(|d| waits_for_folder(d) && !self.asked_folders.contains(&d.id))
        else {
            return;
        };
        let dialog = SaveDialog::new(d);
        self.asked_folders.insert(d.id.clone());
        self.selected = Some(d.id.clone());
        self.screen = Screen::Downloads;
        self.dialogs.push(Dialog::Save(Box::new(dialog)));
    }

    /// The browser's panel asked for a page's files: open Add already
    /// reading it, once no other dialog is open. Returns the page to read.
    pub fn start_page_ask(&mut self) -> Option<String> {
        if !self.dialogs.is_empty() || self.help_open || self.page_ask.is_none() {
            return None;
        }
        let url = self.page_ask.take()?;
        self.screen = Screen::Downloads;
        let dialog = AddDialog::reading(&url, self.defaults.as_ref());
        self.dialogs.push(Dialog::Add(Box::new(dialog)));
        crate::tui::window::bring_to_front();
        Some(url)
    }

    /// The folder picker answered: it goes to the "Save this download" box
    /// that asked, if that is still open.
    pub fn apply_picked(&mut self, answer: Picked) {
        let open = self.dialogs.iter_mut().rev().find_map(|d| match d {
            Dialog::Save(save) => Some(save),
            _ => None,
        });
        match open {
            Some(save) => save.picked(answer),
            None => {
                if let Err(why) = answer {
                    self.notify(why, true);
                }
            }
        }
    }

    /// An own add that failed because its link is a web page with no video
    /// in it is read for files instead: listed here, read by `read_next_page`.
    fn note_own_pages(&mut self) {
        let web_page = crate::error::Error::WebPage.to_string();
        let pages: Vec<(String, String)> = self
            .downloads
            .iter()
            .filter(|d| self.own_adds.contains(&d.id) && d.status == DownloadStatus::Failed)
            .filter(|d| {
                d.error_message
                    .as_deref()
                    .is_some_and(|m| m.starts_with(&web_page))
            })
            .filter(|d| !self.pages_read.contains(&d.url))
            .map(|d| (d.id.clone(), d.url.clone()))
            .collect();
        for (id, _) in &pages {
            self.own_adds.remove(id);
        }
        self.pages_to_read.extend(pages);
    }

    /// Open Add, reading the next page, when nothing else is open. The event
    /// loop takes `page_read`, removes the failed download and reads the page.
    fn read_next_page(&mut self) {
        if !self.free_for_a_dialog() || self.page_read.is_some() || self.pages_to_read.is_empty() {
            return;
        }
        let (id, url) = self.pages_to_read.remove(0);
        self.pages_read.insert(url.clone());
        let dialog = AddDialog::reading(&url, self.defaults.as_ref());
        self.dialogs.push(Dialog::Add(Box::new(dialog)));
        self.page_read = Some((url, id));
    }

    /// Close a quality list whose download no longer waits for one, saying why.
    /// A list that has sent its choice stays: its own answer closes it.
    fn close_stale_quality_lists(&mut self) {
        let mut notice = None;
        let downloads = &self.downloads;
        self.dialogs.retain(|dialog| {
            let Dialog::Quality(list) = dialog else {
                return true;
            };
            if list.is_pending() {
                return true;
            }
            match downloads.iter().find(|d| d.id == list.id()) {
                None => notice = Some(LIST_GONE),
                Some(d) if d.status != DownloadStatus::Choosing => notice = Some(LIST_CHOSEN),
                Some(_) => return true,
            }
            false
        });
        if let Some(text) = notice {
            self.notify(text, false);
        }
    }

    /// Open the quality list for a download added here that now waits for
    /// one, unless a dialog is already open; it opens on a later refresh then.
    /// An id is used up once its list opens, so Esc never brings it back.
    fn open_own_quality_list(&mut self) {
        let finished = |status| {
            matches!(
                status,
                DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
            )
        };
        let downloads = &self.downloads;
        self.own_adds.retain(|id| {
            downloads
                .iter()
                .find(|d| &d.id == id)
                .is_some_and(|d| !finished(d.status))
        });
        // Not over a dialog, and not while the user is on another screen or
        // reading Help, where Enter and typing mean something else.
        if !self.free_for_a_dialog() {
            return;
        }
        let waiting = self.downloads.iter().find_map(|d| {
            let own = d.status == DownloadStatus::Choosing && self.own_adds.contains(&d.id);
            own.then(|| QualityDialog::new(d, self.defaults.as_ref()))?
        });
        if let Some(dialog) = waiting {
            self.own_adds.remove(dialog.id());
            self.dialogs.push(Dialog::Quality(Box::new(dialog)));
        }
    }

    pub fn apply_tick(&mut self, tick: TelemetryTick) {
        let history = self.speed_history.entry(tick.id.clone()).or_default();
        if history.len() == SPEED_HISTORY_LEN {
            history.pop_front();
        }
        history.push_back(tick.speed_bps);
        self.ticks.insert(tick.id.clone(), tick);
    }

    /// Read again where Claude is set up to use this rdm (Settings → Claude).
    pub fn refresh_claude(&mut self) {
        use crate::mcp::install::{self, Places};
        if let Ok(exe) = install::this_rdm() {
            self.claude = install::status(&Places::from_env(), &exe);
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, is_error: bool) {
        self.show_notice(Notice {
            text: text.into(),
            is_error,
            page: None,
        });
    }

    fn show_notice(&mut self, notice: Notice) {
        if self.history.len() == NOTICE_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(notice.clone());
        self.notice = Some(notice);
        self.notice_moved = 0;
    }

    /// Whether the footer's message moves: one that opens a web page does, to
    /// be noticed. It rests while Help or a dialog is in front of it.
    pub fn notice_moves(&self) -> bool {
        let opens_page = self.notice.as_ref().is_some_and(|n| n.page.is_some());
        opens_page && !self.help_open && self.dialogs.is_empty()
    }

    pub fn select_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.table_offset = 0;
        self.ensure_selection();
    }

    /// The downloads to select instead should the selected one go: those
    /// after it, then those before it, nearest first.
    fn around_selection(&self) -> Vec<String> {
        let Some(at) = self.selected_index() else {
            return Vec::new();
        };
        let visible = self.visible();
        let (before, after) = (&visible[..at], &visible[at + 1..]);
        after
            .iter()
            .chain(before.iter().rev())
            .map(|d| d.id.clone())
            .collect()
    }

    /// Stay where the user was when the selected download was removed or left
    /// the tab: select the first of `next_best` that is still there.
    fn keep_place(&mut self, next_best: &[String]) {
        if self.selected_index().is_none() {
            let visible = self.visible();
            let next = next_best
                .iter()
                .find(|id| visible.iter().any(|d| d.id == **id));
            if let Some(next) = next {
                self.selected = Some(next.clone());
            }
        }
        self.ensure_selection();
    }

    /// Keep the selection on a download in the current tab, falling back to the first one.
    fn ensure_selection(&mut self) {
        if self.selected_index().is_none() {
            self.selected = self.visible().first().map(|d| d.id.clone());
        }
    }

    pub(crate) fn move_selection(&mut self, delta: isize) {
        let visible = self.visible();
        if visible.is_empty() {
            return;
        }
        let current = self.selected_index().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, visible.len() as isize - 1) as usize;
        self.selected = Some(visible[next].id.clone());
    }

    /// Show what "Find files" found: the list in place of the Add dialog
    /// that asked, or why there is none. An Add dialog closed meanwhile, or
    /// now asking about another page, gets nothing.
    /// Show what finding files on `url` gave. A page whose only finds are
    /// pages for the browser closes the Add box and gives the action that
    /// gets them ready to open as tabs.
    pub fn apply_found(&mut self, url: &str, answer: Result<FoundFiles, String>) -> Option<Action> {
        let Some(Dialog::Add(add)) = self.dialogs.last_mut() else {
            return None;
        };
        if add.finding() != Some(url) {
            return None;
        }
        let found = match answer {
            Ok(found) => found,
            Err(why) => {
                add.set_find_error(why);
                return None;
            }
        };
        match FilesDialog::new(&found, self.defaults.as_ref()) {
            Some(list) => {
                self.dialogs.pop();
                self.dialogs.push(Dialog::Files(Box::new(list)));
            }
            None if !found.host_pages.is_empty() => {
                self.dialogs.pop();
                return Some(Action::OpenParts(url.to_string()));
            }
            None => {
                if found.more_in_browser {
                    add.set_find_error(format!("{NO_FILES_ON_PAGE} {BROWSER_STEPS}"));
                    return None;
                }
                let mut why = NO_FILES_ON_PAGE.to_string();
                let note = note_text(&found);
                if !note.is_empty() {
                    why = format!("{why} {note}");
                }
                if crate::probe::names_a_page(url) {
                    why.push_str(" Press Enter again to save the page itself.");
                }
                add.set_find_error(why);
            }
        }
        None
    }

    /// Show the result of an action: select what it names and report it.
    /// A dialog waiting on the action closes when it worked, and shows the
    /// error and stays open when it didn't. A Settings save works the same way.
    /// A folder Windows Security blocks also opens the steps that allow
    /// rustdm, over the dialog that asked for it.
    pub fn apply_outcome(&mut self, result: Result<Outcome, ActionError>) {
        let blocked = result.as_ref().err().and_then(|e| e.blocked.clone());
        self.show_outcome(result);
        if let Some(blocked) = blocked {
            let steps = BlockedDialog::new(&blocked.path);
            self.dialogs.push(Dialog::Blocked(steps));
        }
    }

    fn show_outcome(&mut self, result: Result<Outcome, ActionError>) {
        let waiting = self.dialogs.last().is_some_and(Dialog::is_pending);
        // Where the folder was typed, the long text has no room; the steps say it.
        let in_place = |e: ActionError| match e.blocked {
            Some(_) => ActionError {
                message: BLOCKED_HERE.to_string(),
                ..e
            },
            None => e,
        };
        match result {
            Err(e) if waiting => {
                if let Some(dialog) = self.dialogs.last_mut() {
                    dialog.set_error(&in_place(e));
                }
            }
            Err(e) if self.settings.pending => self.settings.set_error(&in_place(e)),
            Ok(outcome) => {
                self.own_adds.extend(outcome.added);
                if waiting {
                    self.dialogs.pop();
                } else if self.settings.pending {
                    self.settings.saved();
                }
                if let Some(id) = outcome.select {
                    self.selected = Some(id);
                }
                if !outcome.message.is_empty() {
                    self.notify(outcome.message, false);
                }
            }
            Err(e) => self.notify(e.message, true),
        }
    }
}

/// Builders shared by the TUI's unit tests.
/// The start-up notice when Claude still points to an old rdm (spec MCP1, 6.3).
pub fn claude_notice(reports: &[crate::mcp::install::PlaceReport]) -> Option<&'static str> {
    use crate::mcp::install::PlaceState;
    reports
        .iter()
        .any(|r| matches!(r.state, PlaceState::Stale { .. }))
        .then_some(
            "An AI app's rustdm setup points to an old rdm. Fix it in Settings (s), under AI apps.",
        )
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::ipc::protocol::{SegmentProgress, VideoSummary};
    use crate::video::{Container, VideoChoice};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    pub(crate) fn summary(id: &str, status: DownloadStatus) -> DownloadSummary {
        DownloadSummary {
            id: id.to_string(),
            url: format!("http://example.com/{id}.bin"),
            destination: PathBuf::from("/downloads"),
            filename: format!("{id}.bin"),
            status,
            downloaded_bytes: 0,
            total_bytes: None,
            speed_bps: 0,
            eta_secs: None,
            error_message: None,
            max_bytes_per_sec: 0,
            video: None,
            step: None,
            added_by: None,
            wait_reason: None,
            ..Default::default()
        }
    }

    fn choice(
        id: &str,
        label: &str,
        container: Container,
        height: Option<u32>,
        size: Option<u64>,
        estimate: bool,
    ) -> VideoChoice {
        VideoChoice {
            id: id.to_string(),
            label: label.to_string(),
            container,
            height,
            size_bytes: size,
            size_is_estimate: estimate,
            streams: Vec::new(),
        }
    }

    /// A video page waiting for a quality: seven rows, the default on 1080p.
    pub(crate) fn choosing_summary(id: &str) -> DownloadSummary {
        const MIB: u64 = 1024 * 1024;
        let choices = vec![
            choice(
                "2160-webm",
                "2160p",
                Container::Webm,
                Some(2160),
                Some(57 * MIB),
                true,
            ),
            choice(
                "1440-webm",
                "1440p",
                Container::Webm,
                Some(1440),
                Some(22 * MIB),
                false,
            ),
            choice(
                "1080-mp4",
                "1080p",
                Container::Mp4,
                Some(1080),
                Some(8 * MIB),
                false,
            ),
            choice(
                "720-mp4",
                "720p",
                Container::Mp4,
                Some(720),
                Some(5 * MIB),
                false,
            ),
            choice(
                "480-mp4",
                "480p",
                Container::Mp4,
                Some(480),
                Some(4 * MIB),
                false,
            ),
            choice("360-mp4", "360p", Container::Mp4, Some(360), None, false),
            choice(
                "audio-m4a",
                "Audio only",
                Container::M4a,
                None,
                Some(2 * MIB),
                false,
            ),
        ];
        DownloadSummary {
            filename: "Rust in 100 Seconds.mp4".to_string(),
            video: Some(VideoSummary {
                title: "Rust in 100 Seconds".to_string(),
                duration_secs: Some(149),
                choices,
                default: Some(2),
                chosen: None,
                size_is_estimate: false,
            }),
            ..summary(id, DownloadStatus::Choosing)
        }
    }

    pub(crate) fn app_with(statuses: &[DownloadStatus]) -> App {
        let mut app = App::default();
        let downloads = statuses
            .iter()
            .enumerate()
            .map(|(i, s)| summary(&format!("dl_{}", i + 1), *s))
            .collect();
        app.set_downloads(downloads);
        app
    }

    pub(crate) fn sample_app() -> App {
        let mut app = App {
            connected: true,
            ..App::default()
        };
        app.set_downloads(vec![DownloadSummary {
            id: "dl_1".to_string(),
            url: "http://example.com/ubuntu.iso".to_string(),
            destination: PathBuf::from("/downloads/ubuntu.iso"),
            filename: "ubuntu.iso".to_string(),
            status: DownloadStatus::Active,
            downloaded_bytes: 40 * 1024 * 1024,
            total_bytes: Some(100 * 1024 * 1024),
            speed_bps: 2 * 1024 * 1024,
            eta_secs: Some(30),
            error_message: None,
            max_bytes_per_sec: 0,
            video: None,
            step: None,
            added_by: None,
            wait_reason: None,
            ..Default::default()
        }]);
        app.apply_tick(TelemetryTick {
            id: "dl_1".to_string(),
            downloaded_bytes: 40 * 1024 * 1024,
            total_bytes: Some(100 * 1024 * 1024),
            speed_bps: 2 * 1024 * 1024,
            active_connections: 2,
            segments: vec![SegmentProgress {
                start: 0,
                end: 40 * 1024 * 1024,
                downloaded_bytes: 40 * 1024 * 1024,
                state: "completed".to_string(),
            }],
            lanes: vec![
                SegmentProgress {
                    start: 0,
                    end: 50 * 1024 * 1024,
                    downloaded_bytes: 40 * 1024 * 1024,
                    state: "active".to_string(),
                },
                SegmentProgress {
                    start: 50 * 1024 * 1024,
                    end: 100 * 1024 * 1024,
                    downloaded_bytes: 0,
                    state: "active".to_string(),
                },
            ],
            stall: None,
            step: None,
            pieces: None,
        });
        app
    }

    pub(crate) fn screen_text(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn a_page_from_the_browser_opens_add_reading_it_when_nothing_else_is_open() {
        let mut app = App::default();
        assert_eq!(app.start_page_ask(), None);
        app.page_ask = Some("https://a.example/post".into());
        app.dialogs
            .push(Dialog::Add(Box::new(AddDialog::new(None, None))));
        // Not over another dialog: it waits.
        assert_eq!(app.start_page_ask(), None);
        app.dialogs.clear();
        app.screen = Screen::Settings;
        assert_eq!(
            app.start_page_ask().as_deref(),
            Some("https://a.example/post")
        );
        assert_eq!(app.screen, Screen::Downloads);
        match app.dialogs.as_slice() {
            [Dialog::Add(d)] => assert_eq!(d.finding(), Some("https://a.example/post")),
            other => panic!("expected Add reading the page, got {}", other.len()),
        }
        assert_eq!(app.page_ask, None);
    }

    #[test]
    fn downloads_keep_the_daemon_queue_order_and_the_first_is_selected() {
        let mut app = App::default();
        app.set_downloads(vec![
            summary("dl_10", DownloadStatus::Queued),
            summary("dl_2", DownloadStatus::Active),
        ]);
        let ids: Vec<_> = app.downloads.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["dl_10", "dl_2"]);
        assert_eq!(app.selected.as_deref(), Some("dl_10"));
    }

    #[test]
    fn the_dashboard_opens_on_the_newest_download_and_then_stays_put() {
        let mut app = App::default();
        // The user moved dl_10 up the queue; it is still the newest.
        app.refresh_downloads(vec![
            summary("dl_2", DownloadStatus::Completed),
            summary("dl_10", DownloadStatus::Queued),
            summary("dl_9", DownloadStatus::Queued),
        ]);
        assert_eq!(app.selected.as_deref(), Some("dl_10"));

        app.selected = Some("dl_2".to_string());
        app.refresh_downloads(vec![
            summary("dl_2", DownloadStatus::Completed),
            summary("dl_10", DownloadStatus::Queued),
            summary("dl_11", DownloadStatus::Queued),
        ]);
        assert_eq!(app.selected.as_deref(), Some("dl_2"));
    }

    /// The list as the daemon sends it: `ids`, all with `status`.
    fn list(ids: &[&str], status: DownloadStatus) -> Vec<DownloadSummary> {
        ids.iter().map(|id| summary(id, status)).collect()
    }

    #[test]
    fn after_a_removal_the_next_download_is_selected() {
        let done = DownloadStatus::Completed;
        let mut app = App::default();
        app.refresh_downloads(list(&["dl_1", "dl_2", "dl_3", "dl_4"], done));
        app.selected = Some("dl_2".to_string());
        app.refresh_downloads(list(&["dl_1", "dl_3", "dl_4"], done));
        assert_eq!(app.selected.as_deref(), Some("dl_3"));
        // The last one: the one above it.
        app.selected = Some("dl_4".to_string());
        app.refresh_downloads(list(&["dl_1", "dl_3"], done));
        assert_eq!(app.selected.as_deref(), Some("dl_3"));
        // Several gone at once, also the next one.
        app.refresh_downloads(list(&["dl_1", "dl_3", "dl_5", "dl_6"], done));
        app.refresh_downloads(list(&["dl_1", "dl_6"], done));
        assert_eq!(app.selected.as_deref(), Some("dl_6"));
        app.refresh_downloads(Vec::new());
        assert_eq!(app.selected, None);
    }

    #[test]
    fn a_download_that_leaves_the_tab_gives_its_place_to_the_next() {
        let mut app = App::default();
        let mut all = list(&["dl_1", "dl_2", "dl_3"], DownloadStatus::Active);
        app.refresh_downloads(all.clone());
        app.select_tab(Tab::Active);
        app.selected = Some("dl_2".to_string());
        all[1].status = DownloadStatus::Paused;
        app.refresh_downloads(all);
        assert_eq!(app.selected.as_deref(), Some("dl_3"));
    }

    #[test]
    fn a_long_list_stays_where_it_was_scrolled_after_a_removal() {
        let ids: Vec<String> = (1..=85).map(|n| format!("dl_{n}")).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut app = App::default();
        app.refresh_downloads(list(&ids, DownloadStatus::Completed));
        app.selected = Some("dl_60".to_string());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        let mut offset_drawn = |app: &mut App| {
            terminal
                .draw(|f| {
                    crate::tui::screens::render(f, app);
                })
                .unwrap();
            app.table_offset
        };
        let before = offset_drawn(&mut app);
        assert!(before > 0);
        let left: Vec<&str> = ids.into_iter().filter(|id| *id != "dl_60").collect();
        app.refresh_downloads(list(&left, DownloadStatus::Completed));
        assert_eq!(app.selected.as_deref(), Some("dl_61"));
        assert_eq!(offset_drawn(&mut app), before);
    }

    #[test]
    fn removing_from_the_end_leaves_no_empty_rows() {
        let done = DownloadStatus::Completed;
        let ids: Vec<String> = (1..=40).map(|n| format!("dl_{n}")).collect();
        let mut ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut app = App::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        let mut rows_drawn = |app: &mut App| {
            terminal
                .draw(|f| {
                    crate::tui::screens::render(f, app);
                })
                .unwrap();
            screen_text(&terminal).matches(".bin ").count()
        };
        app.refresh_downloads(list(&ids, done));
        app.selected = Some("dl_40".to_string());
        let full = rows_drawn(&mut app);
        for _ in 0..5 {
            ids.pop();
            app.refresh_downloads(list(&ids, done));
            assert_eq!(app.selected.as_deref(), ids.last().copied());
            assert_eq!(rows_drawn(&mut app), full);
        }
    }

    #[test]
    fn choosing_rows_show_choose_quality_in_the_active_tab() {
        let mut app = App::default();
        app.set_downloads(vec![
            summary("dl_1", DownloadStatus::Choosing),
            summary("dl_2", DownloadStatus::Queued),
        ]);
        assert!(Tab::Active.includes(DownloadStatus::Choosing));
        assert!(Tab::Active.includes(DownloadStatus::Waiting));
        assert!(!Tab::Stopped.includes(DownloadStatus::Waiting));
        assert!(!Tab::Queued.includes(DownloadStatus::Choosing));
        assert!(!Tab::Stopped.includes(DownloadStatus::Choosing));
        assert_eq!(app.count(Tab::Active), 1);
        app.select_tab(Tab::Active);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|f| crate::tui::screens::render(f, &mut app))
            .unwrap();
        let text = screen_text(&terminal);
        assert!(text.contains("choose "), "{text}");
    }

    fn added(id: &str) -> Result<Outcome, ActionError> {
        Ok(Outcome {
            message: format!("Added {id}"),
            select: Some(id.into()),
            added: vec![id.into()],
        })
    }

    fn waiting_for_folder(id: &str) -> DownloadSummary {
        DownloadSummary {
            wait_reason: Some(crate::ipc::protocol::WaitReason::ChooseFolder),
            ..summary(id, DownloadStatus::Waiting)
        }
    }

    #[test]
    fn a_browser_file_opens_where_to_save_once_and_asks_to_come_forward() {
        let mut app = App::default();
        app.refresh_downloads(vec![
            summary("dl_1", DownloadStatus::Active),
            waiting_for_folder("dl_2"),
        ]);
        assert_eq!(app.selected.as_deref(), Some("dl_2"));
        assert!(app.wants_front);
        match app.dialogs.as_slice() {
            [Dialog::Save(d)] => assert_eq!(d.id(), "dl_2"),
            other => panic!("expected the where-to-save dialog, got {}", other.len()),
        }
        // Esc leaves it waiting; it does not open again by itself.
        app.dialogs.clear();
        app.wants_front = false;
        app.refresh_downloads(vec![waiting_for_folder("dl_2")]);
        assert!(app.dialogs.is_empty());
        assert!(!app.wants_front);
    }

    #[test]
    fn where_to_save_waits_while_another_dialog_is_open() {
        let mut app = App::default();
        app.dialogs
            .push(Dialog::Add(Box::new(AddDialog::new(None, None))));
        app.refresh_downloads(vec![waiting_for_folder("dl_3")]);
        assert_eq!(app.dialogs.len(), 1);
        app.dialogs.clear();
        app.refresh_downloads(vec![waiting_for_folder("dl_3")]);
        assert_eq!(app.dialogs.len(), 1, "opens once the other closes");
    }

    #[test]
    fn a_browser_file_is_asked_about_from_any_screen() {
        for screen in [Screen::Settings, Screen::Logs] {
            let mut app = App {
                screen,
                ..App::default()
            };
            app.refresh_downloads(vec![waiting_for_folder("dl_1")]);
            assert!(matches!(app.dialogs.last(), Some(Dialog::Save(_))));
            assert_eq!(app.screen, Screen::Downloads);
            assert!(app.wants_front);
        }
    }

    #[test]
    fn a_second_browser_file_comes_forward_behind_the_open_dialog() {
        let mut app = App::default();
        app.refresh_downloads(vec![waiting_for_folder("dl_1")]);
        app.wants_front = false;
        let both = || vec![waiting_for_folder("dl_1"), waiting_for_folder("dl_2")];
        app.refresh_downloads(both());
        assert_eq!(app.dialogs.len(), 1);
        assert!(app.wants_front, "the user just clicked a download");
        app.wants_front = false;
        app.refresh_downloads(both());
        assert!(!app.wants_front, "once for each");
    }

    #[test]
    fn a_link_added_here_opens_its_quality_list_once() {
        use crate::tui::dialogs::DialogResult;
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        // While the page is looked up, nothing opens.
        app.set_downloads(vec![summary("dl_1", DownloadStatus::Active)]);
        assert!(app.dialogs.is_empty());

        app.set_downloads(vec![choosing_summary("dl_1")]);
        let Some(Dialog::Quality(dialog)) = app.dialogs.last_mut() else {
            panic!("the quality list did not open");
        };
        assert_eq!(dialog.id(), "dl_1");
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(dialog.handle_event(&esc), DialogResult::Close);
        app.dialogs.pop();

        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(app.dialogs.is_empty(), "Esc must not bring it back");
    }

    #[test]
    fn a_waiting_quality_list_does_not_open_over_another_dialog() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.dialogs.push(Dialog::Add(Box::new(
            crate::tui::dialogs::add::AddDialog::new(None, None),
        )));
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert_eq!(app.dialogs.len(), 1);

        app.dialogs.clear();
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(matches!(app.dialogs.last(), Some(Dialog::Quality(_))));
    }

    #[test]
    fn a_quality_list_waits_for_the_downloads_screen_with_no_help_or_edit() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));

        app.screen = Screen::Settings;
        let enter =
            ratatui::crossterm::event::Event::Key(ratatui::crossterm::event::KeyEvent::new(
                ratatui::crossterm::event::KeyCode::Enter,
                ratatui::crossterm::event::KeyModifiers::NONE,
            ));
        crate::tui::screens::handle_event(&mut app, &enter);
        assert!(app.settings.is_editing());
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(app.dialogs.is_empty(), "Settings is being edited");

        app.screen = Screen::Logs;
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(app.dialogs.is_empty(), "Logs is showing");

        app.screen = Screen::Downloads;
        app.help_open = true;
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(app.dialogs.is_empty(), "Help is open");

        app.help_open = false;
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(matches!(app.dialogs.last(), Some(Dialog::Quality(_))));
    }

    fn open_list(app: &mut App) {
        app.apply_outcome(added("dl_1"));
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(matches!(app.dialogs.last(), Some(Dialog::Quality(_))));
    }

    #[test]
    fn an_open_list_closes_when_the_quality_was_chosen_elsewhere() {
        let mut app = App::default();
        open_list(&mut app);
        app.set_downloads(vec![summary("dl_1", DownloadStatus::Queued)]);
        assert!(app.dialogs.is_empty());
        assert_eq!(
            app.notice.map(|n| n.text).as_deref(),
            Some("That video's quality was already chosen.")
        );
    }

    #[test]
    fn an_open_list_closes_when_its_download_is_gone() {
        let mut app = App::default();
        open_list(&mut app);
        app.set_downloads(Vec::new());
        assert!(app.dialogs.is_empty());
        assert_eq!(
            app.notice.map(|n| n.text).as_deref(),
            Some("That download is gone.")
        );
    }

    #[test]
    fn a_list_waiting_for_the_daemon_stays_for_its_own_answer() {
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::default();
        open_list(&mut app);
        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.dialogs.last_mut().unwrap().handle_event(&enter);
        app.set_downloads(vec![summary("dl_1", DownloadStatus::Queued)]);
        assert_eq!(app.dialogs.len(), 1);
    }

    #[test]
    fn own_adds_forget_downloads_that_are_no_longer_listed() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.set_downloads(vec![summary("dl_1", DownloadStatus::Active)]);
        assert!(app.own_adds.contains("dl_1"));
        app.set_downloads(Vec::new());
        assert!(app.own_adds.is_empty());
    }

    fn web_page(id: &str) -> DownloadSummary {
        DownloadSummary {
            error_message: Some(crate::error::Error::WebPage.to_string()),
            url: "https://example.com/big-game".to_string(),
            ..summary(id, DownloadStatus::Failed)
        }
    }

    #[test]
    fn an_own_page_link_with_no_video_is_read_for_its_files() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.set_downloads(vec![web_page("dl_1")]);
        let Some(Dialog::Add(add)) = app.dialogs.last() else {
            panic!("Add opens, reading the page");
        };
        assert_eq!(add.finding(), Some("https://example.com/big-game"));
        assert!(add.is_pending());
        assert_eq!(
            app.page_read,
            Some((
                "https://example.com/big-game".to_string(),
                "dl_1".to_string()
            ))
        );
        assert!(app.own_adds.is_empty(), "read once");
    }

    #[test]
    fn a_page_is_read_once_and_a_second_failure_stays_in_the_list() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.set_downloads(vec![web_page("dl_1")]);
        app.page_read = None;
        app.dialogs.clear();
        app.apply_outcome(added("dl_2"));
        app.set_downloads(vec![web_page("dl_2")]);
        assert_eq!(app.page_read, None);
        assert!(app.dialogs.is_empty());
    }

    #[test]
    fn a_page_waits_for_a_free_screen_and_other_failures_are_left_alone() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.apply_outcome(added("dl_2"));
        app.dialogs
            .push(Dialog::Add(Box::new(AddDialog::new(None, None))));
        let other = DownloadSummary {
            error_message: Some("link expired or removed (HTTP 404)".to_string()),
            ..summary("dl_2", DownloadStatus::Failed)
        };
        app.set_downloads(vec![web_page("dl_1"), other]);
        assert_eq!(app.page_read, None, "a dialog is open");
        app.dialogs.clear();
        app.set_downloads(vec![web_page("dl_1")]);
        assert_eq!(app.page_read.as_ref().map(|p| p.1.as_str()), Some("dl_1"));

        let mut theirs = App::default();
        theirs.set_downloads(vec![web_page("dl_7")]);
        assert!(theirs.dialogs.is_empty(), "not added here");
    }

    #[test]
    fn a_video_added_elsewhere_waits_for_enter() {
        let mut app = App::default();
        app.set_downloads(vec![choosing_summary("dl_1")]);
        assert!(app.dialogs.is_empty());
    }

    #[test]
    fn a_finished_own_add_is_forgotten() {
        let mut app = App::default();
        app.apply_outcome(added("dl_1"));
        app.set_downloads(vec![summary("dl_1", DownloadStatus::Completed)]);
        assert!(app.own_adds.is_empty());
    }

    #[test]
    fn only_an_active_download_reports_a_stall() {
        let mut app = sample_app();
        let reason = "no data for 42s: server busy (HTTP 503), retrying in 8s";
        app.ticks.get_mut("dl_1").unwrap().stall = Some(reason.to_string());
        assert_eq!(app.stall_of(&app.downloads[0]), Some(reason));

        let mut paused = app.downloads[0].clone();
        paused.status = DownloadStatus::Paused;
        app.downloads = vec![paused];
        assert_eq!(
            app.stall_of(&app.downloads[0]),
            None,
            "an old tick is ignored"
        );
    }

    #[test]
    fn speed_history_is_capped() {
        let mut app = App::default();
        for i in 0..(SPEED_HISTORY_LEN as u64 + 5) {
            app.apply_tick(TelemetryTick {
                id: "dl_1".to_string(),
                downloaded_bytes: 0,
                total_bytes: None,
                speed_bps: i,
                active_connections: 1,
                segments: Vec::new(),
                lanes: Vec::new(),
                stall: None,
                step: None,
                pieces: None,
            });
        }
        let history = &app.speed_history["dl_1"];
        assert_eq!(history.len(), SPEED_HISTORY_LEN);
        assert_eq!(history.front(), Some(&5));
    }

    #[test]
    fn an_outcome_selects_the_new_download_and_an_error_becomes_a_notice() {
        let mut app = App::default();
        app.apply_outcome(Ok(Outcome {
            message: "Added dl_1 (queued)".into(),
            select: Some("dl_1".into()),
            ..Default::default()
        }));
        assert_eq!(app.selected.as_deref(), Some("dl_1"));
        app.apply_outcome(Err(ActionError {
            message: "boom".into(),
            ..Default::default()
        }));
        assert_eq!(
            app.notice,
            Some(Notice {
                text: "boom".into(),
                is_error: true,
                page: None,
            })
        );
    }

    #[test]
    fn the_saved_panel_size_comes_back_and_a_missing_file_means_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(crate::tui::prefs::FILE_NAME);
        let app = App::with_prefs(&path);
        assert_eq!(
            app.details_rows,
            crate::tui::screens::downloads::DETAILS_HEIGHT
        );
        assert_eq!(app.prefs_path.as_deref(), Some(path.as_path()));

        let window = crate::tui::window::WindowPlace {
            left: 100,
            top: 50,
            width: 1300,
            height: 760,
            maximized: false,
        };
        crate::tui::prefs::save(
            &path,
            &crate::tui::prefs::DashboardPrefs {
                details_rows: Some(9),
                window: Some(window),
                ..Default::default()
            },
        )
        .unwrap();
        let app = App::with_prefs(&path);
        assert_eq!(app.details_rows, 9);
        assert_eq!(app.window, Some(window));
    }

    #[test]
    fn saving_keeps_both_the_panel_and_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(crate::tui::prefs::FILE_NAME);
        let mut app = App::with_prefs(&path);
        app.details_rows = 7;
        app.window = Some(crate::tui::window::WindowPlace {
            left: 0,
            top: 0,
            width: 900,
            height: 600,
            maximized: true,
        });
        app.save_prefs("window size");
        assert_eq!(crate::tui::prefs::load(&path), app.prefs());
        assert!(app.notice.is_none());
    }
}

/// What the folder picker gave: a folder, nothing (cancelled), or why it
/// couldn't open.
pub type Picked = Result<Option<std::path::PathBuf>, String>;

/// A browser download that waits for the user to pick its folder.
pub fn waits_for_folder(d: &DownloadSummary) -> bool {
    d.status == DownloadStatus::Waiting
        && d.wait_reason == Some(crate::ipc::protocol::WaitReason::ChooseFolder)
}
