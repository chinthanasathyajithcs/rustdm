//! The Settings screen: the daemon's limits and the defaults for new
//! downloads, each field edited in place and saved straight to the daemon.

use crate::browsers::Browser;
use crate::daemon::core::MAX_ACTIVE_LIMIT;
use crate::dirs::{full_folder, home_dir};
use crate::engine::MAX_CONNECTIONS;
use crate::ipc::protocol::{SetDefaultsParams, SetLimitsParams, ToolName};
use crate::mcp::install::AiApp;
use crate::tools::release::now_unix;
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::dialogs::connect::state_text;
use crate::tui::format::format_speed_cap;
use crate::tui::screens::hit;
use crate::tui::state::App;
use crate::tui::theme;
use crate::tui::widgets::text_field::TextField;
use crate::units::{parse_count, parse_speed};
pub(crate) use claude_rows::claude_state;
use claude_rows::{claude_key, claude_value, render_claude_notes};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tool_rows::{render_tool_notes, tool_value};

mod claude_rows;
mod tool_rows;

/// Columns before a field's label, and the label column's width.
const INDENT: u16 = 2;
const LABEL_WIDTH: u16 = 26;
const SPEED_HINT: &str = "500K, 2M, or off";

/// The fields, in the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsField {
    MaxActive,
    TotalSpeed,
    Folder,
    Connections,
    Speed,
    /// A browser download waits for the user to pick its folder; Enter turns it on or off.
    AskWhereToSave,
    /// New downloads go into a folder for their type; Enter turns it on or off.
    SortByType,
    /// Finished archives are unpacked; Enter turns it on or off.
    UnpackFinished,
    /// The computer stays awake for downloads; Enter turns it on or off.
    KeepAwake,
    /// Whether each browser has the extension; Enter connects it.
    Chrome,
    Edge,
    Brave,
    Chromium,
    Vivaldi,
    /// rustdm itself: `u` updates it, or opens the download page when there
    /// is nothing newer.
    Rustdm,
    /// The helper tools; these rows are not edited, they take `u` and `b`.
    YtDlp,
    Ffmpeg,
    Deno,
    /// Open the dashboard when Claude starts a download; Enter turns it on or off.
    ShowClaudeDownloads,
    /// Ask-me: every AI download waits for the user's OK; Enter turns it on or off.
    AskBeforeAiDownloads,
    /// An AI app may slow the user's own downloads; Enter turns it on or off.
    AiSlowsAnyDownload,
    /// Whether each AI app is set up to use rustdm; these rows take `i`, `u` and `x`.
    ClaudeDesktop,
    ClaudeCode,
    Codex,
    Cursor,
    Antigravity,
    /// The files that connect any other AI app by hand; `o` shows them.
    OtherAiApps,
}

/// The groups of fields, in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Limits,
    NewDownloads,
    Browsers,
    Tools,
    Ai,
}

/// Always shown under "Other AI apps", which says little by itself.
const OTHER_APPS_NOTE: &str = "For any app that supports MCP, or if a setup above fails";

const GROUPS: [(&str, Group); 5] = [
    ("Limits", Group::Limits),
    ("New downloads", Group::NewDownloads),
    ("Browsers", Group::Browsers),
    ("Tools", Group::Tools),
    ("AI apps", Group::Ai),
];

impl SettingsField {
    pub const ALL: [SettingsField; 27] = [
        SettingsField::MaxActive,
        SettingsField::TotalSpeed,
        SettingsField::Folder,
        SettingsField::Connections,
        SettingsField::Speed,
        SettingsField::AskWhereToSave,
        SettingsField::SortByType,
        SettingsField::UnpackFinished,
        SettingsField::KeepAwake,
        SettingsField::Chrome,
        SettingsField::Edge,
        SettingsField::Brave,
        SettingsField::Chromium,
        SettingsField::Vivaldi,
        SettingsField::Rustdm,
        SettingsField::YtDlp,
        SettingsField::Ffmpeg,
        SettingsField::Deno,
        SettingsField::ShowClaudeDownloads,
        SettingsField::AskBeforeAiDownloads,
        SettingsField::AiSlowsAnyDownload,
        SettingsField::ClaudeDesktop,
        SettingsField::ClaudeCode,
        SettingsField::Codex,
        SettingsField::Cursor,
        SettingsField::Antigravity,
        SettingsField::OtherAiApps,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsField::MaxActive => "Downloads at once",
            SettingsField::TotalSpeed => "Total speed cap",
            SettingsField::Folder => "Folder",
            SettingsField::Connections => "Connections",
            SettingsField::Speed => "Speed cap per download",
            SettingsField::AskWhereToSave => "Ask where to save",
            SettingsField::SortByType => "Sort by file type",
            SettingsField::UnpackFinished => "Unpack by itself",
            SettingsField::KeepAwake => "Keep the PC awake",
            SettingsField::Chrome => Browser::Chrome.name(),
            SettingsField::Edge => Browser::Edge.name(),
            SettingsField::Brave => Browser::Brave.name(),
            SettingsField::Chromium => Browser::Chromium.name(),
            SettingsField::Vivaldi => Browser::Vivaldi.name(),
            SettingsField::Rustdm => "rustdm",
            SettingsField::YtDlp => "yt-dlp",
            SettingsField::Ffmpeg => "ffmpeg",
            SettingsField::Deno => "deno",
            SettingsField::ShowClaudeDownloads => "Show AI downloads",
            SettingsField::AskBeforeAiDownloads => "Ask before AI downloads",
            SettingsField::AiSlowsAnyDownload => "AI can slow any download",
            SettingsField::ClaudeDesktop => "Claude Desktop",
            SettingsField::ClaudeCode => "Claude Code",
            SettingsField::Codex => "Codex",
            SettingsField::Cursor => "Cursor",
            SettingsField::Antigravity => "Antigravity",
            SettingsField::OtherAiApps => "Other AI apps",
        }
    }

    fn hint(self) -> String {
        match self {
            SettingsField::MaxActive => format!("1 to {MAX_ACTIVE_LIMIT}"),
            SettingsField::Connections => format!("1 to {MAX_CONNECTIONS}"),
            SettingsField::Folder => "A full path; created when a download needs it".into(),
            SettingsField::TotalSpeed | SettingsField::Speed => SPEED_HINT.into(),
            SettingsField::Chrome
            | SettingsField::Edge
            | SettingsField::Brave
            | SettingsField::Chromium
            | SettingsField::Vivaldi
            | SettingsField::Rustdm
            | SettingsField::YtDlp
            | SettingsField::Ffmpeg
            | SettingsField::Deno
            | SettingsField::AskWhereToSave
            | SettingsField::SortByType
            | SettingsField::UnpackFinished
            | SettingsField::KeepAwake
            | SettingsField::ShowClaudeDownloads
            | SettingsField::AskBeforeAiDownloads
            | SettingsField::AiSlowsAnyDownload
            | SettingsField::ClaudeDesktop
            | SettingsField::ClaudeCode
            | SettingsField::Codex
            | SettingsField::Cursor
            | SettingsField::Antigravity
            | SettingsField::OtherAiApps => String::new(),
        }
    }

    fn group(self) -> Group {
        match self {
            SettingsField::MaxActive | SettingsField::TotalSpeed => Group::Limits,
            SettingsField::Folder
            | SettingsField::Connections
            | SettingsField::Speed
            | SettingsField::AskWhereToSave
            | SettingsField::SortByType
            | SettingsField::UnpackFinished
            | SettingsField::KeepAwake => Group::NewDownloads,
            SettingsField::Chrome
            | SettingsField::Edge
            | SettingsField::Brave
            | SettingsField::Chromium
            | SettingsField::Vivaldi => Group::Browsers,
            SettingsField::Rustdm
            | SettingsField::YtDlp
            | SettingsField::Ffmpeg
            | SettingsField::Deno => Group::Tools,
            SettingsField::ShowClaudeDownloads
            | SettingsField::AskBeforeAiDownloads
            | SettingsField::AiSlowsAnyDownload
            | SettingsField::ClaudeDesktop
            | SettingsField::ClaudeCode
            | SettingsField::Codex
            | SettingsField::Cursor
            | SettingsField::Antigravity
            | SettingsField::OtherAiApps => Group::Ai,
        }
    }

    /// The AI app this row is about, for the app rows.
    pub fn claude(self) -> Option<AiApp> {
        match self {
            SettingsField::ClaudeDesktop => Some(AiApp::Desktop),
            SettingsField::ClaudeCode => Some(AiApp::Code),
            SettingsField::Codex => Some(AiApp::Codex),
            SettingsField::Cursor => Some(AiApp::Cursor),
            SettingsField::Antigravity => Some(AiApp::Antigravity),
            _ => None,
        }
    }

    /// The browser this row is about, for the browser rows.
    pub fn browser(self) -> Option<Browser> {
        match self {
            SettingsField::Chrome => Some(Browser::Chrome),
            SettingsField::Edge => Some(Browser::Edge),
            SettingsField::Brave => Some(Browser::Brave),
            SettingsField::Chromium => Some(Browser::Chromium),
            SettingsField::Vivaldi => Some(Browser::Vivaldi),
            _ => None,
        }
    }

    /// The rows there are: only the browsers on this computer have one.
    fn shown(app: &App) -> Vec<SettingsField> {
        Self::ALL
            .into_iter()
            .filter(|f| {
                f.browser()
                    .is_none_or(|b| app.browsers.iter().any(|row| row.browser == b))
            })
            .collect()
    }

    /// Rows that are not values to type: the tools, Claude, the browsers and
    /// the switches.
    fn is_editable(self) -> bool {
        self.tool().is_none()
            && self.claude().is_none()
            && self.browser().is_none()
            && !self.is_switch()
            && self != SettingsField::Rustdm
            && self != SettingsField::OtherAiApps
    }

    /// Rows that Enter turns on or off.
    fn is_switch(self) -> bool {
        matches!(
            self,
            SettingsField::ShowClaudeDownloads
                | SettingsField::AskBeforeAiDownloads
                | SettingsField::AiSlowsAnyDownload
                | SettingsField::AskWhereToSave
                | SettingsField::SortByType
                | SettingsField::UnpackFinished
                | SettingsField::KeepAwake
        )
    }

    /// The tool this row is about, for the three tool rows.
    pub fn tool(self) -> Option<ToolName> {
        match self {
            SettingsField::YtDlp => Some(ToolName::YtDlp),
            SettingsField::Ffmpeg => Some(ToolName::Ffmpeg),
            SettingsField::Deno => Some(ToolName::Deno),
            _ => None,
        }
    }
}

/// What the Settings screen is doing: the selected field, and the edit in progress.
#[derive(Clone, Debug)]
pub struct SettingsState {
    pub selected: SettingsField,
    /// The field being typed in, if one is.
    pub editing: Option<TextField>,
    /// Why the last save failed, shown under the field.
    pub error: Option<String>,
    /// A save was sent and the daemon has not answered yet.
    pub pending: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            selected: SettingsField::MaxActive,
            editing: None,
            error: None,
            pending: false,
        }
    }
}

impl SettingsState {
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// The daemon took the save: stop editing.
    pub fn saved(&mut self) {
        self.stop_editing();
    }

    /// The daemon refused the save: keep editing and show why.
    pub fn set_error(&mut self, err: &ActionError) {
        self.pending = false;
        self.error = Some(err.message.clone());
    }

    fn stop_editing(&mut self) {
        self.editing = None;
        self.error = None;
        self.pending = false;
    }
}

/// The current value of `field` as text, or `None` while the daemon hasn't reported it.
fn current_value(app: &App, field: SettingsField) -> Option<String> {
    let limits = app.limits.as_ref();
    let defaults = app.defaults.as_ref();
    match field {
        SettingsField::MaxActive => limits.map(|l| l.max_active.to_string()),
        SettingsField::TotalSpeed => limits.map(|l| format_speed_cap(l.max_bytes_per_sec)),
        SettingsField::Folder => defaults.map(|d| d.folder.display().to_string()),
        SettingsField::Connections => defaults.map(|d| d.connections.to_string()),
        SettingsField::Speed => defaults.map(|d| format_speed_cap(d.max_bytes_per_sec)),
        SettingsField::YtDlp | SettingsField::Ffmpeg | SettingsField::Deno => None,
        SettingsField::Rustdm => Some(rustdm_value(app)),
        SettingsField::ShowClaudeDownloads => defaults.map(|d| on_off(d.show_claude_downloads)),
        SettingsField::AskBeforeAiDownloads => defaults.map(|d| on_off(d.ask_before_ai_downloads)),
        SettingsField::AiSlowsAnyDownload => defaults.map(|d| on_off(d.ai_slows_any_download)),
        SettingsField::AskWhereToSave => defaults.map(|d| on_off(d.ask_where_to_save)),
        SettingsField::SortByType => defaults.map(|d| on_off(d.sort_by_type)),
        SettingsField::UnpackFinished => defaults.map(|d| on_off(d.unpack_finished)),
        SettingsField::KeepAwake => defaults.map(|d| on_off(d.keep_awake)),
        SettingsField::ClaudeDesktop
        | SettingsField::ClaudeCode
        | SettingsField::Codex
        | SettingsField::Cursor
        | SettingsField::Antigravity => field.claude().map(|which| claude_value(app, which)),
        SettingsField::OtherAiApps => Some("Connect by hand".to_string()),
        SettingsField::Chrome
        | SettingsField::Edge
        | SettingsField::Brave
        | SettingsField::Chromium
        | SettingsField::Vivaldi => {
            let row = app
                .browsers
                .iter()
                .find(|row| Some(row.browser) == field.browser())?;
            Some(state_text(row.last_seen, now_unix()))
        }
    }
}

/// "0.1.0", or "0.1.0 · 0.2.0 is out".
fn rustdm_value(app: &App) -> String {
    match &app.newer_rustdm {
        Some(newer) => format!("{} · {} is out", crate::VERSION, newer.version),
        None => crate::VERSION.to_string(),
    }
}

fn on_off(on: bool) -> String {
    if on { "On" } else { "Off" }.to_string()
}

/// Enter on "Show AI downloads": save the other way round.
/// Enter on a switch row: save it the other way round.
fn toggle_switch(app: &mut App) -> Option<Action> {
    let defaults = app.defaults.as_ref()?;
    let params = match app.settings.selected {
        SettingsField::ShowClaudeDownloads => SetDefaultsParams {
            show_claude_downloads: Some(!defaults.show_claude_downloads),
            ..Default::default()
        },
        SettingsField::AskBeforeAiDownloads => SetDefaultsParams {
            ask_before_ai_downloads: Some(!defaults.ask_before_ai_downloads),
            ..Default::default()
        },
        SettingsField::AiSlowsAnyDownload => SetDefaultsParams {
            ai_slows_any_download: Some(!defaults.ai_slows_any_download),
            ..Default::default()
        },
        SettingsField::AskWhereToSave => SetDefaultsParams {
            ask_where_to_save: Some(!defaults.ask_where_to_save),
            ..Default::default()
        },
        SettingsField::SortByType => SetDefaultsParams {
            sort_by_type: Some(!defaults.sort_by_type),
            ..Default::default()
        },
        SettingsField::UnpackFinished => SetDefaultsParams {
            unpack_finished: Some(!defaults.unpack_finished),
            ..Default::default()
        },
        SettingsField::KeepAwake => SetDefaultsParams {
            keep_awake: Some(!defaults.keep_awake),
            ..Default::default()
        },
        _ => return None,
    };
    app.settings.pending = true;
    Some(Action::SetDefaults(params))
}

/// Keys, pastes and clicks on the Settings screen. While a field is being
/// edited, every key but Ctrl+C comes here first, so letters are typed.
pub fn handle_event(app: &mut App, event: &Event) -> Option<Action> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => on_key(app, key),
        Event::Paste(text) => {
            if let Some(field) = app.settings.editing.as_mut() {
                if !app.settings.pending {
                    field.paste(text);
                }
            }
            None
        }
        Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
            let at = Position::new(mouse.column, mouse.row);
            let field = hit(&app.hits.settings, at)?;
            if field == app.settings.selected {
                if !app.settings.is_editing() {
                    start_editing(app);
                }
            } else {
                app.settings.stop_editing();
                app.settings.selected = field;
            }
            None
        }
        _ => None,
    }
}

fn on_key(app: &mut App, key: &KeyEvent) -> Option<Action> {
    if app.settings.pending {
        return None;
    }
    if let Some(field) = app.settings.editing.as_mut() {
        match key.code {
            KeyCode::Esc => app.settings.stop_editing(),
            KeyCode::Enter => return submit(app),
            _ => {
                field.handle_key(key);
            }
        }
        return None;
    }
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => select(app, -1),
        KeyCode::Down | KeyCode::Char('j') => select(app, 1),
        KeyCode::Enter if app.settings.selected.is_switch() => return toggle_switch(app),
        KeyCode::Enter | KeyCode::Char('o')
            if app.settings.selected == SettingsField::OtherAiApps =>
        {
            return Some(Action::OpenConnectFiles);
        }
        KeyCode::Enter if app.settings.selected.browser().is_some() => {
            let browser = app.settings.selected.browser()?;
            return app.connect_from_settings(browser);
        }
        KeyCode::Char('c') if app.settings.selected.browser().is_some() => {
            let browser = app.settings.selected.browser()?;
            return Some(app.check_from_settings(browser));
        }
        KeyCode::Enter => start_editing(app),
        KeyCode::Char(c @ ('i' | 'u' | 'x')) if app.settings.selected.claude().is_some() => {
            let which = app.settings.selected.claude()?;
            return claude_key(app, which, c);
        }
        KeyCode::Char('u') if app.settings.selected == SettingsField::Rustdm => {
            if app.newer_rustdm.is_none() {
                return Some(Action::OpenPage(crate::update::newest_page()));
            }
            app.show_update();
        }
        KeyCode::Char('u') => return app.settings.selected.tool().map(Action::UpdateTool),
        KeyCode::Char('b') => return app.settings.selected.tool().map(Action::RollbackTool),
        _ => {}
    }
    None
}

fn select(app: &mut App, delta: isize) {
    let fields = SettingsField::shown(app);
    let at = fields
        .iter()
        .position(|f| *f == app.settings.selected)
        .unwrap_or(0);
    let last = fields.len() as isize - 1;
    let next = (at as isize + delta).clamp(0, last);
    app.settings.selected = fields[next as usize];
}

fn start_editing(app: &mut App) {
    // A tool or Claude row is not a value to type.
    if !app.settings.selected.is_editable() {
        return;
    }
    let value = current_value(app, app.settings.selected).unwrap_or_default();
    app.settings.editing = Some(TextField::new(&value));
    app.settings.error = None;
}

/// Check the edited value; send it as one-field params when it is good.
fn submit(app: &mut App) -> Option<Action> {
    let text = app.settings.editing.as_ref()?.text().trim().to_string();
    match parse_field(app.settings.selected, &text) {
        Ok(action) => {
            app.settings.error = None;
            app.settings.pending = true;
            Some(action)
        }
        Err(e) => {
            app.settings.error = Some(e);
            None
        }
    }
}

fn parse_field(field: SettingsField, text: &str) -> Result<Action, String> {
    let limits = |max_active, max_bytes_per_sec| {
        Action::SetLimits(SetLimitsParams {
            max_active,
            max_bytes_per_sec,
            ..Default::default()
        })
    };
    let defaults = |params: SetDefaultsParams| Action::SetDefaults(params);
    Ok(match field {
        SettingsField::MaxActive => {
            let n = parse_count(text, 1, MAX_ACTIVE_LIMIT as u32)?;
            limits(Some(n as usize), None)
        }
        SettingsField::TotalSpeed => limits(None, Some(parse_speed(text)?)),
        SettingsField::Folder => {
            let folder = full_folder(text, home_dir().as_deref())?;
            defaults(SetDefaultsParams {
                folder: Some(folder),
                ..Default::default()
            })
        }
        SettingsField::Connections => defaults(SetDefaultsParams {
            connections: Some(parse_count(text, 1, MAX_CONNECTIONS)?),
            ..Default::default()
        }),
        SettingsField::Speed => defaults(SetDefaultsParams {
            max_bytes_per_sec: Some(parse_speed(text)?),
            ..Default::default()
        }),
        SettingsField::Chrome
        | SettingsField::Edge
        | SettingsField::Brave
        | SettingsField::Chromium
        | SettingsField::Vivaldi => return Err("Enter connects a browser".to_string()),
        SettingsField::Rustdm
        | SettingsField::YtDlp
        | SettingsField::Ffmpeg
        | SettingsField::Deno => return Err("Tools are updated with u, not edited".to_string()),
        SettingsField::AskWhereToSave
        | SettingsField::SortByType
        | SettingsField::UnpackFinished
        | SettingsField::KeepAwake => return Err("Enter turns this on or off".to_string()),
        SettingsField::ShowClaudeDownloads
        | SettingsField::AskBeforeAiDownloads
        | SettingsField::AiSlowsAnyDownload
        | SettingsField::ClaudeDesktop
        | SettingsField::ClaudeCode
        | SettingsField::Codex
        | SettingsField::Cursor
        | SettingsField::Antigravity
        | SettingsField::OtherAiApps => {
            return Err("The AI rows take a key, not typing".to_string())
        }
    })
}

/// The screen's lines, counted from the top of the list: only those from
/// `skip` on that fit in `inner` are drawn, so the list scrolls.
pub(super) struct Rows {
    inner: Rect,
    line: u16,
    skip: u16,
}

impl Rows {
    /// Where the next line goes on screen, if it is shown.
    fn next(&mut self) -> Option<Rect> {
        let line = self.line;
        self.line += 1;
        let y = self.inner.y + line.checked_sub(self.skip)?;
        (y < self.inner.bottom()).then(|| Rect::new(self.inner.x, y, self.inner.width, 1))
    }
}

/// Draw the groups, scrolled so the selected field and its notes show, and
/// record each shown field's row in `app.hits.settings`.
pub fn render(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::new().borders(Borders::ALL).title(" Settings ");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // First counted without drawing, to find where the selected field ends.
    let mut count = Rows {
        inner,
        line: 0,
        skip: u16::MAX,
    };
    let (_, end) = render_groups(frame, app, &mut count);
    let skip = (end + 1).saturating_sub(inner.height);
    let mut rows = Rows {
        inner,
        line: 0,
        skip,
    };
    let (hits, _) = render_groups(frame, app, &mut rows);
    app.hits.settings = hits;
}

/// The groups; returns the shown fields' rows and the line the selected field ends on.
fn render_groups(
    frame: &mut Frame,
    app: &App,
    rows: &mut Rows,
) -> (Vec<(Rect, SettingsField)>, u16) {
    let mut hits = Vec::new();
    let mut end = 0;
    let shown_fields = SettingsField::shown(app);
    for (title, group) in GROUPS {
        if !shown_fields.iter().any(|f| f.group() == group) {
            continue;
        }
        if rows.line > 0 {
            rows.line += 1;
        }
        put_line(
            frame,
            rows,
            Line::styled(format!(" {title}"), theme::TABLE_HEADER),
        );
        for field in shown_fields.iter().copied().filter(|f| f.group() == group) {
            if let Some(row) = render_field_block(frame, app, field, rows) {
                hits.push((row, field));
            }
            if field == app.settings.selected {
                end = rows.line.saturating_sub(1);
            }
        }
    }
    (hits, end)
}

/// One field's row, with what sits under it: a tool's notes, or the edit
/// hint. Returns the row when it is shown.
fn render_field_block(
    frame: &mut Frame,
    app: &App,
    field: SettingsField,
    rows: &mut Rows,
) -> Option<Rect> {
    let row = rows.next();
    if let Some(row) = row {
        render_field(frame, app, field, row);
    }
    let selected = field == app.settings.selected;
    if let Some(tool) = field.tool() {
        render_tool_notes(frame, app, tool, selected, rows);
    }
    if let Some(which) = field.claude() {
        render_claude_notes(frame, app, which, selected, rows);
    }
    if selected && field.browser().is_some() {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let hint = Span::styled("Enter Connect it · c Check the connection", theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, hint]));
    }
    if selected && field == SettingsField::Rustdm {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let hint = match &app.newer_rustdm {
            Some(newer) => format!("u Update to {}", newer.version),
            None => "u Open the download page".to_string(),
        };
        let hint = Span::styled(hint, theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, hint]));
    }
    if field == SettingsField::OtherAiApps {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let note = Span::styled(OTHER_APPS_NOTE, theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, note]));
    }
    if selected && field == SettingsField::OtherAiApps {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let hint = Span::styled("o Open the files and steps", theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, hint]));
    }
    if selected && field.is_switch() {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let what = match field {
            SettingsField::AskBeforeAiDownloads => "every AI download waits for your OK",
            SettingsField::AiSlowsAnyDownload => "only the speed, never pause or cancel",
            SettingsField::AskWhereToSave => "browser downloads wait for you to pick a folder",
            SettingsField::SortByType => "into Images, Video, Music and other folders",
            SettingsField::UnpackFinished => "archives, into a new folder beside them",
            SettingsField::KeepAwake => "for downloads running or due in 12 hours",
            _ => "opens rustdm when an AI app adds a download",
        };
        let hint = Span::styled(format!("Enter Turn on or off · {what}"), theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, hint]));
    }
    if selected && app.settings.is_editing() {
        let under = match &app.settings.error {
            Some(err) => Span::styled(err.clone(), theme::ERROR),
            None => Span::styled(
                format!("{} · Enter Save · Esc Cancel", field.hint()),
                theme::DIM,
            ),
        };
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        put_line(frame, rows, Line::from(vec![indent, under]));
    }
    row
}

/// Draw `line` on the next line, if it is shown.
pub(super) fn put_line(frame: &mut Frame, rows: &mut Rows, line: Line) {
    if let Some(row) = rows.next() {
        frame.render_widget(Paragraph::new(line), row);
    }
}

fn render_field(frame: &mut Frame, app: &App, field: SettingsField, row: Rect) {
    let selected = field == app.settings.selected;
    let editing = selected && app.settings.is_editing();
    let label = format!(
        "{}{:<width$}",
        " ".repeat(INDENT as usize),
        field.label(),
        width = LABEL_WIDTH as usize
    );
    let label_style = if selected {
        theme::CURRENT
    } else {
        theme::MUTED
    };
    let value_x = (row.x + INDENT + LABEL_WIDTH).min(row.right());
    let value_area = Rect::new(value_x, row.y, row.right() - value_x, 1);
    frame.render_widget(Paragraph::new(Span::styled(label, label_style)), row);
    match (&app.settings.editing, editing) {
        (Some(text), true) => text.render(frame, value_area, !app.settings.pending),
        _ if field.tool().is_some() => {
            let style = if selected {
                theme::SELECTED_ROW
            } else {
                Style::new()
            };
            let line = tool_value(app, field.tool().unwrap_or(ToolName::YtDlp), style);
            frame.render_widget(Paragraph::new(line), value_area);
        }
        _ => {
            let value = current_value(app, field).unwrap_or_else(|| "—".into());
            let style = if selected {
                theme::SELECTED_ROW
            } else {
                Style::new()
            };
            let value = shown(&value).into_owned();
            frame.render_widget(Paragraph::new(Span::styled(value, style)), value_area);
        }
    }
}

#[cfg(test)]
mod tests;
