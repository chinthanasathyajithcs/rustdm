//! "Connect your browser": which browsers have the rustdm extension, and the
//! steps that add it to one, from the store or by hand. It sees by itself when
//! the extension is there.

use super::{dialog_area, draw_box, put, render_buttons, DialogResult, DialogTarget};
use crate::browsers::check::Finding;
use crate::browsers::{store, Browser};
use crate::tools::display::age_text;
use crate::tui::action::{Action, BrowserRequest};
use crate::tui::browsers::BrowserRow;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::theme;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::PathBuf;

const WIDTH: u16 = 84;
/// Columns before a step's text (its number is in them).
const STEP_INDENT: u16 = 3;
const NAME_WIDTH: usize = 12;
const COPY_ADDRESS: &str = "[ 1 Copy ]";
const COPY_FOLDER: &str = "[ 3 Copy ]";
const FILES_MISSING: &str =
    "The extension's files are missing. Install rustdm again to get them back.";
/// Two extensions in one browser would each catch every download.
const BOTH_CATCH: &str = "or both catch your downloads.";
const NO_BROWSER: &str =
    "rustdm found no browser it can connect: Chrome, Edge, Brave, Chromium or Vivaldi.";

/// Where the extension comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The Chrome Web Store.
    Store,
    /// The folder that comes with rustdm: the full version, loaded unpacked.
    ByHand,
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    /// The browsers; `done` is the one that was just connected.
    Browsers { done: Option<Browser> },
    /// The steps for one browser, waiting to hear from it since `since`.
    Steps {
        browser: Browser,
        way: Way,
        since: u64,
    },
    /// What a check of one browser found.
    Checked {
        browser: Browser,
        findings: Vec<Finding>,
    },
}

/// A line under the rest: what a key just did, or why it could not.
#[derive(Clone, Debug)]
struct Note {
    text: String,
    is_error: bool,
}

#[derive(Clone, Debug)]
pub struct ConnectDialog {
    rows: Vec<BrowserRow>,
    selected: usize,
    page: Page,
    /// The extension's folder in this install; `None` when it is not there.
    folder: Option<PathBuf>,
    /// The window opened by itself, so it can be told not to.
    offered: bool,
    note: Option<Note>,
    /// Unix seconds, for "last active".
    now: u64,
}

/// "● Connected · last active 3 h ago", or "Not connected".
pub(crate) fn state_text(last_seen: Option<u64>, now: u64) -> String {
    match last_seen {
        Some(_) => format!("● Connected · last active {}", age_text(last_seen, now)),
        None => "Not connected".to_string(),
    }
}

impl ConnectDialog {
    pub fn new(rows: Vec<BrowserRow>, folder: Option<PathBuf>, now: u64) -> Self {
        let mut dialog = Self {
            rows,
            selected: 0,
            page: Page::Browsers { done: None },
            folder,
            offered: false,
            note: None,
            now,
        };
        dialog.select_next_to_do();
        dialog
    }

    /// The window opened by itself: it can say "Later" and "Don't ask again".
    pub fn offered(mut self) -> Self {
        self.offered = true;
        self
    }

    /// The first browser not connected yet, if there is one.
    fn select_next_to_do(&mut self) {
        if let Some(i) = self.rows.iter().position(|r| r.last_seen.is_none()) {
            self.selected = i;
        }
    }

    fn selected_browser(&self) -> Option<Browser> {
        self.rows.get(self.selected).map(|r| r.browser)
    }

    /// What is known now; moves on when the browser waited for was heard.
    pub fn update(&mut self, rows: &[BrowserRow], now: u64) {
        self.rows = rows.to_vec();
        self.now = now;
        let Page::Steps {
            browser,
            way,
            since,
        } = self.page
        else {
            return;
        };
        let heard = self.rows.iter().any(|r| {
            r.browser == browser
                && r.bundled == (way == Way::ByHand)
                && r.last_seen.is_some_and(|at| at >= since)
        });
        if heard {
            self.page = Page::Browsers {
                done: Some(browser),
            };
            self.note = None;
            self.select_next_to_do();
        }
    }

    /// `browser` was told about rustdm and opened, or why not. The steps show
    /// either way: they can be done in a browser the user opens.
    pub fn started(&mut self, browser: Browser, way: Way, now: u64, result: Result<(), String>) {
        if !matches!(self.page, Page::Steps { browser: b, way: w, .. } if b == browser && w == way)
        {
            self.page = Page::Steps {
                browser,
                way,
                since: now,
            };
        }
        self.note = result.err().map(|text| Note {
            text,
            is_error: true,
        });
    }

    /// `browser` was checked: show what was found.
    pub fn checked(&mut self, browser: Browser, findings: Vec<Finding>) {
        if let Some(i) = self.rows.iter().position(|r| r.browser == browser) {
            self.selected = i;
        }
        self.page = Page::Checked { browser, findings };
        self.note = None;
    }

    /// The address or the folder was put on the clipboard, or why not.
    pub fn copied(&mut self, result: Result<&'static str, String>) {
        self.note = Some(match result {
            Ok(what) => Note {
                text: format!("The {what} is copied."),
                is_error: false,
            },
            Err(text) => Note {
                text,
                is_error: true,
            },
        });
    }

    pub fn set_error(&mut self, err: &ActionError) {
        self.note = Some(Note {
            text: err.message.clone(),
            is_error: true,
        });
    }

    pub fn is_pending(&self) -> bool {
        false
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        let Event::Key(key) = event else {
            return DialogResult::Used;
        };
        if key.kind != KeyEventKind::Press {
            return DialogResult::Used;
        }
        let request = match self.page {
            Page::Browsers { done } => match key.code {
                KeyCode::Esc => return DialogResult::Close,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.selected = self.selected.saturating_sub(1);
                    None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let last = self.rows.len().saturating_sub(1);
                    self.selected = (self.selected + 1).min(last);
                    None
                }
                KeyCode::Enter => self
                    .rows
                    .get(self.selected)
                    .map(BrowserRow::connect_request),
                KeyCode::Char('c') => self.selected_browser().map(BrowserRequest::Check),
                KeyCode::Char('n') if self.can_stop_offering(done) => {
                    Some(BrowserRequest::StopOffering)
                }
                _ => None,
            },
            Page::Checked { browser, .. } => match key.code {
                KeyCode::Esc => {
                    self.page = Page::Browsers { done: None };
                    None
                }
                KeyCode::Char('c') => Some(BrowserRequest::Check(browser)),
                KeyCode::Enter => self
                    .rows
                    .get(self.selected)
                    .map(BrowserRow::connect_request),
                _ => None,
            },
            Page::Steps { browser, way, .. } => match (key.code, way) {
                (KeyCode::Esc, _) => {
                    self.page = Page::Browsers { done: None };
                    self.note = None;
                    None
                }
                (KeyCode::Char('1'), _) => Some(BrowserRequest::Copy {
                    text: match way {
                        Way::Store => store::page(),
                        Way::ByHand => browser.extensions_page().to_string(),
                    },
                    what: "address",
                }),
                (KeyCode::Char('3'), Way::ByHand) => {
                    self.folder.as_ref().map(|folder| BrowserRequest::Copy {
                        text: folder.display().to_string(),
                        what: "folder",
                    })
                }
                (KeyCode::Char('o'), Way::Store) | (KeyCode::Char('s'), Way::ByHand) => {
                    Some(BrowserRequest::Connect(browser))
                }
                (KeyCode::Char('o'), Way::ByHand) => Some(BrowserRequest::ByHand(browser)),
                (KeyCode::Char('h'), Way::Store) if self.folder.is_some() => {
                    Some(BrowserRequest::ByHand(browser))
                }
                _ => None,
            },
        };
        request.map_or(DialogResult::Used, |r| {
            DialogResult::Submit(Action::Browser(r))
        })
    }

    fn can_stop_offering(&self, done: Option<Browser>) -> bool {
        self.offered && done.is_none()
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            DialogTarget::Row(i) if i < self.rows.len() => {
                self.selected = i;
                DialogResult::Used
            }
            DialogTarget::Row(_) | DialogTarget::Field(_) => DialogResult::Used,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        match self.page {
            Page::Browsers { done } => self.render_browsers(frame, area, done),
            Page::Checked {
                browser,
                ref findings,
            } => self.render_check(frame, area, browser, findings),
            Page::Steps {
                browser,
                way: Way::Store,
                ..
            } => self.render_store(frame, area, browser),
            Page::Steps { browser, .. } => self.render_steps(frame, area, browser),
        }
    }

    fn render_browsers(
        &self,
        frame: &mut Frame,
        area: Rect,
        done: Option<Browser>,
    ) -> Vec<(Rect, DialogTarget)> {
        let top = match done {
            Some(browser) => [
                Line::styled(format!("● {} is connected", browser.name()), theme::CURRENT),
                Line::raw(format!(
                    "In the rustdm page that opened in {}, press Allow on all sites.",
                    browser.name()
                )),
            ],
            None => [
                Line::raw("Let rustdm catch the downloads you start in your browser."),
                Line::raw("rustdm opens its page in the extension store there, and you add it."),
            ],
        };
        let listed = (self.rows.len() as u16).max(1);
        let height = listed + 9;
        let inner = draw_box(
            frame,
            dialog_area(area, WIDTH, height),
            "Connect your browser",
        );
        let mut hits = Vec::new();
        let mut line = 1;
        for text in top {
            put(frame, inner, line, text);
            line += 1;
        }
        line += 1;
        if self.rows.is_empty() {
            put(frame, inner, line, Line::styled(NO_BROWSER, theme::MUTED));
        }
        for (i, row) in self.rows.iter().enumerate() {
            let style = if i == self.selected {
                theme::SELECTED_ROW
            } else {
                Style::new()
            };
            let text = format!(
                " {:<NAME_WIDTH$}{}",
                row.browser.name(),
                state_text(row.last_seen, self.now)
            );
            let at = line + i as u16;
            let padded = format!("{text:<width$}", width = inner.width as usize);
            put(frame, inner, at, Line::styled(padded, style));
            if at < inner.height {
                let rect = Rect::new(inner.x, inner.y + at, inner.width, 1);
                hits.push((rect, DialogTarget::Row(i)));
            }
        }
        line += listed + 1;
        self.put_note(frame, inner, line);

        let connect = self
            .selected_browser()
            .map(|b| format!("[ Enter Connect {} ]", b.name()));
        let leave = match done {
            Some(_) => "[ Esc Done ]",
            None if self.offered => "[ Esc Later ]",
            None => "[ Esc Close ]",
        };
        let mut buttons: Vec<(&str, KeyCode, Style)> = Vec::new();
        if let Some(label) = &connect {
            buttons.push((label, KeyCode::Enter, theme::BUTTON_ADD));
        }
        if !self.rows.is_empty() {
            buttons.push(("[ c Check ]", KeyCode::Char('c'), theme::BUTTON));
        }
        buttons.push((leave, KeyCode::Esc, theme::BUTTON));
        if self.can_stop_offering(done) {
            buttons.push(("[ n Don't ask again ]", KeyCode::Char('n'), theme::BUTTON));
        }
        hits.extend(render_buttons(frame, inner, line + 1, inner.x, &buttons));
        hits
    }

    fn render_steps(
        &self,
        frame: &mut Frame,
        area: Rect,
        browser: Browser,
    ) -> Vec<(Rect, DialogTarget)> {
        let name = browser.name();
        let box_width = WIDTH.min(area.width);
        let room = box_width.saturating_sub(2 + STEP_INDENT).max(1) as usize;
        let folder = self.folder.as_ref().map(|f| f.display().to_string());
        let folder_lines = wrap(&shown(folder.as_deref().unwrap_or(FILES_MISSING)), room);
        // The button goes beside the folder when both fit on its line.
        let beside = folder_lines.len() == 1
            && folder_lines[0].chars().count() + 2 + COPY_FOLDER.len() <= room;
        let folder_rows = folder_lines.len() as u16 + u16::from(!beside);

        let title = format!("Connect {name}");
        let inner = draw_box(frame, dialog_area(area, WIDTH, folder_rows + 15), &title);
        let x = inner.x + STEP_INDENT.min(inner.width);
        let mut hits = Vec::new();
        let step = |frame: &mut Frame, line: u16, number: u8, text: String| {
            put_step(frame, inner, line, number, text)
        };
        let value = |frame: &mut Frame, line: u16, text: &str| {
            put_under(frame, inner, line, text, theme::FIELD_FOCUSED)
        };

        step(
            frame,
            0,
            1,
            format!("Paste this into {name}'s address bar and press Enter"),
        );
        let address = browser.extensions_page();
        value(frame, 1, address);
        hits.extend(render_buttons(
            frame,
            inner,
            1,
            x + address.len() as u16 + 2,
            &[(COPY_ADDRESS, KeyCode::Char('1'), theme::BUTTON)],
        ));
        step(
            frame,
            3,
            2,
            format!("Turn on Developer mode, {}", browser.developer_switch()),
        );
        step(
            frame,
            5,
            3,
            "Press Load unpacked, paste this folder and select it".to_string(),
        );
        for (i, text) in folder_lines.iter().enumerate() {
            value(frame, 6 + i as u16, text);
        }
        let (copy_line, copy_x) = if beside {
            (6, x + folder_lines[0].chars().count() as u16 + 2)
        } else {
            (6 + folder_lines.len() as u16, x)
        };
        if self.folder.is_some() {
            hits.extend(render_buttons(
                frame,
                inner,
                copy_line,
                copy_x,
                &[(COPY_FOLDER, KeyCode::Char('3'), theme::BUTTON)],
            ));
        }
        let mut line = 6 + folder_rows + 1;
        step(
            frame,
            line,
            4,
            "Press Allow on all sites, in the rustdm page that opens".to_string(),
        );
        line += 2;
        put_waiting(frame, inner, line, name);
        self.put_note(frame, inner, line + 1);
        if self.last_heard_with(browser, Way::Store) {
            let text = format!("If {name} still has the store's rustdm, remove it, {BOTH_CATCH}");
            put(frame, inner, line + 2, Line::styled(text, theme::ERROR));
        }
        let open = format!("[ o Open {name} again ]");
        hits.extend(render_buttons(
            frame,
            inner,
            line + 3,
            inner.x,
            &[
                ("[ Esc Back ]", KeyCode::Esc, theme::BUTTON),
                (&open, KeyCode::Char('o'), theme::BUTTON),
                ("[ s Use the store ]", KeyCode::Char('s'), theme::BUTTON),
            ],
        ));
        hits
    }

    /// Whether `browser` was last heard with the extension that came this `way`.
    fn last_heard_with(&self, browser: Browser, way: Way) -> bool {
        self.rows.iter().any(|r| {
            r.browser == browser && r.last_seen.is_some() && r.bundled == (way == Way::ByHand)
        })
    }

    fn put_note(&self, frame: &mut Frame, inner: Rect, line: u16) {
        if let Some(note) = &self.note {
            let style = if note.is_error {
                theme::ERROR
            } else {
                theme::SUCCESS
            };
            put(
                frame,
                inner,
                line,
                Line::styled(shown(&note.text).into_owned(), style),
            );
        }
    }
}

/// The heading of step `number`.
fn put_step(frame: &mut Frame, inner: Rect, line: u16, number: u8, text: String) {
    let number = Span::styled(format!("{number}  "), theme::CURRENT);
    let text = Span::styled(text, theme::CURRENT);
    put(frame, inner, line, Line::from(vec![number, text]));
}

/// `text` under a step's heading.
fn put_under(frame: &mut Frame, inner: Rect, line: u16, text: &str, style: Style) {
    let indent = Span::raw(" ".repeat(STEP_INDENT as usize));
    let text = Span::styled(text.to_string(), style);
    put(frame, inner, line, Line::from(vec![indent, text]));
}

fn put_waiting(frame: &mut Frame, inner: Rect, line: u16, name: &str) {
    let waiting = format!("◌ Waiting for {name}… this changes by itself");
    put(frame, inner, line, Line::styled(waiting, theme::MUTED));
}

/// `text` in lines of at most `width` characters, none of it left out.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

mod check_page;
mod store_steps;
#[cfg(test)]
mod tests;
