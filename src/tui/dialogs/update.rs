//! "Update available": opens by itself once a newer rustdm is out, and from
//! the header's button and Settings. It installs the new version and shows how
//! that goes. A copy that was built or copied by hand gets the download page
//! instead. "Later" is remembered for that version; the button stays.

use super::{dialog_area, draw_box, put, render_buttons, DialogResult, DialogTarget};
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::format::format_bytes;
use crate::tui::theme;
use crate::tui::widgets::table::progress_spans;
use crate::update::install::{Kind, Step};
use crate::update::Release;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::Frame;

const WIDTH: u16 = 64;
/// Columns for text, with one kept free on each side inside the frame.
const TEXT_WIDTH: usize = WIDTH as usize - 4;
/// Lines of "what's new" at most; the release page has the rest.
const NOTE_LINES: usize = 5;
/// An error can name a file's whole path.
const ERROR_LINES: usize = 3;
const BAR_WIDTH: usize = 30;
const HOW: [&str; 2] = [
    "rustdm closes, updates itself and opens again.",
    "Your list and settings stay, and running downloads go on.",
];
const HOW_BY_HAND: [&str; 1] = ["Install it over this one. Your downloads and settings stay."];
const UPDATE: &str = "[ Enter Update now ]";
const OPEN: &str = "[ Enter Open the download page ]";
const PAGE: &str = "[ o Download page ]";

#[derive(Clone, Debug)]
pub struct UpdateDialog {
    version: String,
    page: String,
    notes: Vec<String>,
    error: Option<String>,
    /// The browser is being asked to show the page.
    pending: bool,
    /// How this copy is updated; `None` when the user has to do it.
    kind: Option<Kind>,
    /// Where the update stands, once it was started.
    step: Option<Step>,
}

impl UpdateDialog {
    pub fn new(newer: &Release, kind: Option<Kind>) -> Self {
        Self {
            version: newer.version.clone(),
            page: newer.page(),
            notes: note_lines(&newer.notes, TEXT_WIDTH),
            error: None,
            pending: false,
            kind,
            step: None,
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// What the update does now. A failure leads back to the start, where it
    /// can be tried again.
    pub fn set_step(&mut self, step: Step) {
        match step {
            Step::Failed(why) => {
                self.step = None;
                self.error = Some(first_letter_up(&why));
            }
            step => self.step = Some(step),
        }
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        let Event::Key(key) = event else {
            return DialogResult::Used;
        };
        if key.kind != KeyEventKind::Press {
            return DialogResult::Used;
        }
        match &self.step {
            None => self.offer_key(key.code),
            Some(Step::Downloading { .. }) if key.code == KeyCode::Esc => {
                DialogResult::Submit(Action::StopUpdate)
            }
            // The setup or the package manager is at work.
            Some(_) => DialogResult::Used,
        }
    }

    fn offer_key(&mut self, code: KeyCode) -> DialogResult {
        match (code, self.kind) {
            (KeyCode::Esc, _) => DialogResult::Close,
            (KeyCode::Enter, Some(kind)) => {
                self.error = None;
                self.step = Some(Step::Downloading {
                    done: 0,
                    total: None,
                });
                DialogResult::Submit(Action::InstallUpdate {
                    kind,
                    version: self.version.clone(),
                })
            }
            (KeyCode::Enter, None) | (KeyCode::Char('o'), Some(_)) if !self.pending => {
                self.pending = true;
                DialogResult::Submit(Action::OpenPage(self.page.clone()))
            }
            _ => DialogResult::Used,
        }
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            DialogTarget::Field(_) | DialogTarget::Row(_) => DialogResult::Used,
        }
    }

    pub fn set_error(&mut self, err: &ActionError) {
        self.pending = false;
        self.error = Some(err.message.clone());
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let (lines, buttons) = match &self.step {
            None => self.offer(),
            Some(Step::Downloading { done, total }) => self.downloading(*done, *total),
            Some(_) => self.installing(),
        };
        // The lines, an empty one, the buttons, and the frame.
        let height = lines.len() as u16 + 4;
        let inner = draw_box(frame, dialog_area(area, WIDTH, height), "Update available");
        let row = lines.len() as u16 + 1;
        for (at, line) in lines.into_iter().enumerate() {
            put(frame, inner, at as u16, line);
        }
        render_buttons(frame, inner, row, inner.x + 1, &buttons)
    }

    fn offer(&self) -> (Vec<Line<'static>>, Buttons) {
        let versions = format!(
            "rustdm {} is out. You have {}.",
            self.version,
            crate::VERSION
        );
        let how: &[&str] = match self.kind {
            Some(_) => &HOW,
            None => &HOW_BY_HAND,
        };
        let error = self.error.as_deref().unwrap_or_default();
        let lines = std::iter::once(text(&versions, Style::new()))
            .chain(self.notes.iter().map(|note| text(note, theme::MUTED)))
            .chain(std::iter::once(Line::default()))
            .chain(how.iter().map(|line| text(line, Style::new())))
            .chain(
                wrap_words(error, TEXT_WIDTH)
                    .iter()
                    .take(ERROR_LINES)
                    .map(|line| text(line, theme::ERROR)),
            )
            .collect();
        let later = ("[ Esc Later ]", KeyCode::Esc, theme::ACCENT);
        let buttons = match self.kind {
            Some(_) => vec![
                (UPDATE, KeyCode::Enter, theme::BUTTON_ADD),
                (PAGE, KeyCode::Char('o'), theme::ACCENT),
                later,
            ],
            None => vec![(OPEN, KeyCode::Enter, theme::ACCENT), later],
        };
        (lines, buttons)
    }

    fn downloading(&self, done: u64, total: Option<u64>) -> (Vec<Line<'static>>, Buttons) {
        let size = match total {
            Some(total) => format!("   {} of {}", format_bytes(done), format_bytes(total)),
            None => format!("   {}", format_bytes(done)),
        };
        let fraction = total
            .filter(|&total| total > 0)
            .map(|total| (done as f64 / total as f64).min(1.0));
        let bar: Vec<Span> = std::iter::once(Span::raw(" "))
            .chain(progress_spans(fraction, BAR_WIDTH, theme::BAR))
            .chain([Span::styled(size, theme::MUTED)])
            .collect();
        let title = format!("Downloading rustdm {}", self.version);
        let lines = vec![text(&title, Style::new()), Line::from(bar)];
        (lines, vec![("[ Esc Cancel ]", KeyCode::Esc, theme::ACCENT)])
    }

    fn installing(&self) -> (Vec<Line<'static>>, Buttons) {
        let asks = match self.kind {
            Some(Kind::Setup) => "If Windows asks for permission, choose Yes.",
            _ => "Your system may ask for your password.",
        };
        let title = format!("Installing rustdm {}", self.version);
        let lines = vec![
            text(&title, Style::new()),
            text(asks, Style::new()),
            text(
                "rustdm then closes and opens again by itself.",
                theme::MUTED,
            ),
        ];
        (lines, Vec::new())
    }
}

type Buttons = Vec<(&'static str, KeyCode, Style)>;

/// A line of the window, one column from its frame.
fn text(line: &str, style: Style) -> Line<'static> {
    Line::from(Span::styled(format!(" {}", shown(line)), style))
}

fn first_letter_up(sentence: &str) -> String {
    let mut letters = sentence.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The first lines of a release's notes as plain text, without the signs
/// GitHub uses for headings and lists.
fn note_lines(notes: &str, width: usize) -> Vec<String> {
    notes
        .lines()
        .map(|line| line.trim().trim_start_matches(['#', '*', '-', ' ']))
        .filter(|line| !line.is_empty())
        .flat_map(|line| wrap_words(line, width))
        .take(NOTE_LINES)
        .collect()
}

/// `text` in lines of at most `width` characters, broken between words, and
/// inside a word only if it is longer than a line (a file's path).
pub(super) fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace().flat_map(|word| pieces(word, width)) {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(&word);
            }
            _ => lines.push(word),
        }
    }
    lines
}

/// `word`, in pieces of at most `width` characters.
fn pieces(word: &str, width: usize) -> Vec<String> {
    let letters: Vec<char> = word.chars().collect();
    letters
        .chunks(width.max(1))
        .map(|piece| piece.iter().collect())
        .collect()
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
