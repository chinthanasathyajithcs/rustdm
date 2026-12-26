//! The welcome page: the first thing a new user sees. It fills the whole
//! window, lists the browsers and AI apps found on this computer, connects
//! the ticked ones, and says how each one went.

use super::update::wrap_words;
use super::{draw_box, render_buttons, DialogResult, DialogTarget};
use crate::browsers::Browser;
use crate::mcp::install::{AiApp, PlaceState};
use crate::tui::action::{Action, BrowserRequest};
use crate::tui::browsers::BrowserRow;
use crate::tui::console_text::shown;
use crate::tui::theme;
use crate::tui::widgets::logo;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

/// As wide as the logo.
const CONTENT_WIDTH: u16 = 81;
/// Empty columns kept beside the text, both sides together.
const MARGIN: u16 = 4;
const NAME_WIDTH: usize = 18;
/// Columns before the text under a row.
const TEXT_INDENT: usize = 8;
/// Lines of an app's answer at most, such as the steps left to do by hand.
const ANSWER_LINES: usize = 4;
/// Rows kept for the buttons and the empty line above them.
const BUTTON_ROWS: u16 = 2;
/// The logo and the empty lines under it.
const LOGO_ROWS: u16 = logo::ROWS + 2;
const SETTINGS_NOTE: &str = "You can change all of this at any time in Settings (s).";

/// Something rustdm can be connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Browser(Browser),
    Ai(AiApp),
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Browser(browser) => browser.name(),
            Part::Ai(app) => app.name(),
        }
    }
}

#[derive(Clone, Debug)]
struct Item {
    part: Part,
    connected: bool,
    ticked: bool,
    /// What setting this AI app up answered.
    answer: Option<String>,
    /// The steps for this browser were shown.
    shown_steps: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Choose,
    /// The AI apps are being set up.
    Connecting,
    /// Only the browsers are left: the user adds the extension there.
    Finish,
}

#[derive(Clone, Debug)]
pub struct WelcomeDialog {
    items: Vec<Item>,
    selected: usize,
    step: Step,
}

/// One line of the page, and the row it belongs to.
type PageLine = (Line<'static>, Option<usize>);

impl WelcomeDialog {
    /// Every AI app found is ticked, and one browser, unless a browser is
    /// connected already: each one is a step the user does there.
    pub fn new(browsers: &[BrowserRow], apps: &[(AiApp, PlaceState)]) -> Self {
        let some_connected = browsers.iter().any(|b| b.last_seen.is_some());
        let browsers = browsers.iter().enumerate().map(|(i, row)| Item {
            part: Part::Browser(row.browser),
            connected: row.last_seen.is_some(),
            ticked: i == 0 && !some_connected,
            answer: None,
            shown_steps: false,
        });
        let apps = apps.iter().map(|(app, state)| Item {
            part: Part::Ai(*app),
            connected: *state == PlaceState::SetUp,
            ticked: *state != PlaceState::SetUp,
            answer: None,
            shown_steps: false,
        });
        let items: Vec<Item> = browsers.chain(apps).collect();
        Self {
            selected: items.iter().position(|i| !i.connected).unwrap_or(0),
            items,
            step: Step::Choose,
        }
    }

    /// What is known now about each browser and AI app.
    pub fn update(&mut self, browsers: &[BrowserRow], apps: &[(AiApp, PlaceState)]) {
        for item in &mut self.items {
            item.connected = match item.part {
                Part::Browser(b) => browsers
                    .iter()
                    .any(|row| row.browser == b && row.last_seen.is_some()),
                Part::Ai(a) => apps.contains(&(a, PlaceState::SetUp)),
            };
        }
    }

    /// An AI app was set up, or not: `answer` says how it went.
    pub fn answered(&mut self, app: AiApp, answer: &str) {
        if let Some(item) = self.items.iter_mut().find(|i| i.part == Part::Ai(app)) {
            item.answer = Some(answer.replace(&format!("{}: ", app.name()), ""));
        }
        let waiting = |i: &Item| matches!(i.part, Part::Ai(_)) && i.ticked && i.answer.is_none();
        if !self.items.iter().any(waiting) {
            self.step = Step::Finish;
        }
    }

    /// The user chose to connect a browser here, so the reminder to finish
    /// it is welcome the next time.
    pub fn chose_a_browser(&self) -> bool {
        let browser = |i: &Item| matches!(i.part, Part::Browser(_)) && i.ticked;
        self.step != Step::Choose && self.items.iter().any(browser)
    }

    pub fn is_pending(&self) -> bool {
        self.step == Step::Connecting
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        let Event::Key(key) = event else {
            return DialogResult::Used;
        };
        if key.kind != KeyEventKind::Press {
            return DialogResult::Used;
        }
        match key.code {
            KeyCode::Esc => return DialogResult::Close,
            KeyCode::Enter => return self.go_on(),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                let last = self.items.len().saturating_sub(1);
                self.selected = (self.selected + 1).min(last);
            }
            KeyCode::Char(' ') => self.toggle(self.selected),
            _ => {}
        }
        DialogResult::Used
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            DialogTarget::Row(i) => {
                self.selected = i;
                self.toggle(i);
                DialogResult::Used
            }
            DialogTarget::Field(_) => DialogResult::Used,
        }
    }

    fn toggle(&mut self, i: usize) {
        if self.step != Step::Choose {
            return;
        }
        if let Some(item) = self.items.get_mut(i).filter(|i| !i.connected) {
            item.ticked = !item.ticked;
        }
    }

    fn picked(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.ticked && !i.connected)
    }

    /// The next browser whose steps were not shown yet.
    fn next_browser(&self) -> Option<Browser> {
        self.picked()
            .filter(|i| !i.shown_steps)
            .find_map(|i| match i.part {
                Part::Browser(browser) => Some(browser),
                Part::Ai(_) => None,
            })
    }

    /// Enter: set the AI apps up first, then go through the browsers one by
    /// one, then close.
    fn go_on(&mut self) -> DialogResult {
        if self.step == Step::Connecting {
            return DialogResult::Used;
        }
        if self.step == Step::Choose {
            let apps: Vec<AiApp> = self
                .picked()
                .filter_map(|i| match i.part {
                    Part::Ai(app) => Some(app),
                    Part::Browser(_) => None,
                })
                .collect();
            if !apps.is_empty() {
                self.step = Step::Connecting;
                return DialogResult::Submit(Action::ConnectApps(apps));
            }
        }
        let Some(browser) = self.next_browser() else {
            return DialogResult::Close;
        };
        self.step = Step::Finish;
        for item in &mut self.items {
            item.shown_steps |= item.part == Part::Browser(browser);
        }
        DialogResult::Submit(Action::Browser(BrowserRequest::Open(browser)))
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let inner = draw_box(frame, area, "Welcome");
        let width = CONTENT_WIDTH.min(inner.width.saturating_sub(MARGIN));
        let x = inner.x + (inner.width - width) / 2;
        let room = inner.height.saturating_sub(BUTTON_ROWS);
        let roomy = self.lines(usize::from(width), true);
        let lines = if roomy.len() <= usize::from(room) {
            roomy
        } else {
            self.lines(usize::from(width), false)
        };
        let used = (lines.len() as u16).min(room);
        let mut top = (room - used) / 2;
        // The logo goes above the text, where there is room for both.
        if used + LOGO_ROWS <= room {
            let above = Rect::new(x, inner.y + top - LOGO_ROWS / 2, width, logo::ROWS);
            if logo::render_logo(frame, above) {
                top += LOGO_ROWS - LOGO_ROWS / 2;
            }
        }
        let mut hits = Vec::new();
        for ((line, row), y) in lines.into_iter().zip(top..room) {
            let rect = Rect::new(x, inner.y + y, width, 1);
            frame.render_widget(Paragraph::new(line), rect);
            if let Some(row) = row {
                hits.push((rect, DialogTarget::Row(row)));
            }
        }
        let labels = self.button_labels();
        let buttons: Vec<_> = labels
            .iter()
            .map(|(label, code)| (label.as_str(), *code, theme::ACCENT))
            .collect();
        hits.extend(render_buttons(frame, inner, top + used + 1, x, &buttons));
        hits
    }

    fn button_labels(&self) -> Vec<(String, KeyCode)> {
        let button = |label: &str, code| (format!("[ {label} ]"), code);
        match self.step {
            Step::Choose if self.picked().next().is_some() => vec![
                button("Enter Connect", KeyCode::Enter),
                button("Space Select", KeyCode::Char(' ')),
                button("Esc Not now", KeyCode::Esc),
            ],
            Step::Connecting => Vec::new(),
            Step::Choose | Step::Finish => match self.next_browser() {
                Some(browser) => vec![
                    button(
                        &format!("Enter Continue with {}", browser.name()),
                        KeyCode::Enter,
                    ),
                    button("Esc Not now", KeyCode::Esc),
                ],
                None => vec![button("Enter Open rustdm", KeyCode::Enter)],
            },
        }
    }

    /// The page's text from top to bottom; `roomy` has empty lines between.
    fn lines(&self, width: usize, roomy: bool) -> Vec<PageLine> {
        let text = |text: &str, style| (Line::from(Span::styled(text.to_string(), style)), None);
        let empty = || (Line::default(), None);
        let mut lines = Vec::new();
        let intro = match self.step {
            Step::Choose => "Welcome to rustdm. Choose what to connect it to:",
            Step::Connecting => "Connecting your AI apps. This can take a few seconds.",
            Step::Finish => "Here is how it went:",
        };
        lines.push(text(intro, theme::CURRENT));
        let sections = [
            (
                "Browsers",
                "rustdm catches your downloads and saves videos.",
                "No browser found that rustdm works with.",
                true,
            ),
            (
                "AI apps",
                "Ask your AI for a file, and rustdm downloads it.",
                "No AI app found that rustdm knows.",
                false,
            ),
        ];
        for (title, use_of_it, none_found, browsers) in sections {
            if roomy {
                lines.push(empty());
            }
            let title = Span::styled(format!("{title}  "), theme::PANEL_TITLE);
            let use_of_it = Span::styled(use_of_it, theme::MUTED);
            lines.push((Line::from(vec![title, use_of_it]), None));
            let before = lines.len();
            for (i, item) in self.items.iter().enumerate() {
                if matches!(item.part, Part::Browser(_)) == browsers {
                    lines.extend(self.item_lines(i, item, width));
                }
            }
            if lines.len() == before {
                lines.push(text(&format!("  {none_found}"), theme::MUTED));
            }
        }
        lines.push(empty());
        lines.push(text(SETTINGS_NOTE, theme::MUTED));
        lines
    }

    /// A browser or AI app: its box, its name and its state, and under it
    /// what is left to do.
    fn item_lines(&self, i: usize, item: &Item, width: usize) -> Vec<PageLine> {
        let choosing = self.step == Step::Choose;
        let mark = match (choosing && !item.connected, item.ticked) {
            (true, true) => "[x]",
            (true, false) => "[ ]",
            (false, _) => "   ",
        };
        let style = if choosing && i == self.selected {
            theme::SELECTED_ROW
        } else {
            theme::MUTED
        };
        let name = format!("  {mark} {:<NAME_WIDTH$}", item.part.name());
        let (state, state_style) = self.state_of(item);
        let row = Line::from(vec![
            Span::styled(name, style),
            Span::styled(state, state_style),
        ]);
        let mut lines = vec![(row, Some(i))];
        let left_to_do = item.answer.as_deref().filter(|_| !item.connected);
        for line in wrap_words(left_to_do.unwrap_or(""), width.saturating_sub(TEXT_INDENT))
            .iter()
            .take(ANSWER_LINES)
        {
            let line = format!("{}{}", " ".repeat(TEXT_INDENT), shown(line));
            lines.push((Line::from(Span::styled(line, theme::PROMPT)), Some(i)));
        }
        lines
    }

    fn state_of(&self, item: &Item) -> (&'static str, ratatui::style::Style) {
        let is_app = matches!(item.part, Part::Ai(_));
        match self.step {
            // Claude Desktop loads its extensions without a restart.
            _ if item.connected
                && item.answer.is_some()
                && item.part != Part::Ai(AiApp::Desktop) =>
            {
                ("● Connected · restart it if it is open", theme::SUCCESS)
            }
            _ if item.connected => ("● Connected", theme::SUCCESS),
            Step::Choose => ("", theme::MUTED),
            _ if !item.ticked => ("Not connected", theme::DIM),
            Step::Connecting if is_app && item.answer.is_none() => ("Connecting…", theme::MUTED),
            _ if is_app => ("One step left:", theme::PROMPT),
            _ if item.shown_steps => ("Not connected yet", theme::MUTED),
            _ => ("Next: add the extension", theme::PROMPT),
        }
    }
}
