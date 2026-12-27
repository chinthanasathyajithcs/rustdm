//! Dialogs: boxes drawn over the current screen. Only the top one of the
//! stack gets keys.

pub mod add;
pub mod blocked;
pub mod confirm;
pub mod connect;
pub mod files;
pub mod guide;
pub mod quality;
pub mod save;
pub mod speed;
pub mod update;
pub mod welcome;

use crate::file_type::FileType;
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::theme;
use add::AddDialog;
use blocked::BlockedDialog;
use confirm::ConfirmDialog;
use connect::ConnectDialog;
use files::FilesDialog;
use guide::GuideDialog;
use quality::QualityDialog;
use ratatui::crossterm::event::{Event, KeyCode};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use save::SaveDialog;
use speed::SpeedDialog;
use update::UpdateDialog;
use welcome::WelcomeDialog;

/// What a dialog did with an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogResult {
    /// The dialog handled it and stays open.
    Used,
    /// Close the dialog without doing anything.
    Close,
    /// Carry out this action; the dialog waits for the result.
    Submit(Action),
}

/// A clickable part of a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogTarget {
    /// The field at this position, top to bottom.
    Field(usize),
    /// The row at this position in a list of choices, top to bottom.
    Row(usize),
    /// A button, which acts as its key.
    Key(KeyCode),
}

#[derive(Clone, Debug)]
pub enum Dialog {
    // Boxed: the Add dialog is several times the size of the others.
    Add(Box<AddDialog>),
    // Boxed: it holds the whole list of qualities.
    Quality(Box<QualityDialog>),
    Confirm(ConfirmDialog),
    // Boxed: it holds the list of browsers.
    Connect(Box<ConnectDialog>),
    Speed(SpeedDialog),
    // Boxed: it holds the whole list of files.
    Files(Box<FilesDialog>),
    // Boxed: two text fields and the file's details.
    Save(Box<SaveDialog>),
    Update(UpdateDialog),
    // Boxed: it holds the lists of browsers and AI apps.
    Welcome(Box<WelcomeDialog>),
    Guide(GuideDialog),
    Blocked(BlockedDialog),
}

impl Dialog {
    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        match self {
            Dialog::Add(d) => d.handle_event(event),
            Dialog::Quality(d) => d.handle_event(event),
            Dialog::Confirm(d) => d.handle_event(event),
            Dialog::Connect(d) => d.handle_event(event),
            Dialog::Speed(d) => d.handle_event(event),
            Dialog::Files(d) => d.handle_event(event),
            Dialog::Save(d) => d.handle_event(event),
            Dialog::Update(d) => d.handle_event(event),
            Dialog::Welcome(d) => d.handle_event(event),
            Dialog::Guide(d) => d.handle_event(event),
            Dialog::Blocked(d) => d.handle_event(event),
        }
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match self {
            Dialog::Add(d) => d.click(target),
            Dialog::Quality(d) => d.click(target),
            Dialog::Confirm(d) => d.click(target),
            Dialog::Connect(d) => d.click(target),
            Dialog::Speed(d) => d.click(target),
            Dialog::Files(d) => d.click(target),
            Dialog::Save(d) => d.click(target),
            Dialog::Update(d) => d.click(target),
            Dialog::Welcome(d) => d.click(target),
            Dialog::Guide(d) => d.click(target),
            Dialog::Blocked(d) => d.click(target),
        }
    }

    /// Draw the dialog over `area` and return its click targets.
    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        match self {
            Dialog::Add(d) => d.render(frame, area),
            Dialog::Quality(d) => d.render(frame, area),
            Dialog::Confirm(d) => d.render(frame, area),
            Dialog::Connect(d) => d.render(frame, area),
            Dialog::Speed(d) => d.render(frame, area),
            Dialog::Files(d) => d.render(frame, area),
            Dialog::Save(d) => d.render(frame, area),
            Dialog::Update(d) => d.render(frame, area),
            Dialog::Welcome(d) => d.render(frame, area),
            Dialog::Guide(d) => d.render(frame, area),
            Dialog::Blocked(d) => d.render(frame, area),
        }
    }

    /// Show why the submitted action failed, and wait for the user again.
    pub fn set_error(&mut self, err: &ActionError) {
        match self {
            Dialog::Add(d) => d.set_error(err),
            Dialog::Quality(d) => d.set_error(err),
            Dialog::Confirm(d) => d.set_error(err),
            Dialog::Connect(d) => d.set_error(err),
            Dialog::Speed(d) => d.set_error(err),
            Dialog::Files(d) => d.set_error(err),
            Dialog::Save(d) => d.set_error(err),
            Dialog::Update(d) => d.set_error(err),
            // Each app's answer is shown on its own row.
            Dialog::Welcome(_) | Dialog::Guide(_) | Dialog::Blocked(_) => {}
        }
    }

    /// True between a submit and its result.
    pub fn is_pending(&self) -> bool {
        match self {
            Dialog::Add(d) => d.is_pending(),
            Dialog::Quality(d) => d.is_pending(),
            Dialog::Confirm(d) => d.is_pending(),
            Dialog::Connect(d) => d.is_pending(),
            Dialog::Speed(d) => d.is_pending(),
            Dialog::Files(d) => d.is_pending(),
            Dialog::Save(d) => d.is_pending(),
            Dialog::Update(d) => d.is_pending(),
            Dialog::Welcome(d) => d.is_pending(),
            Dialog::Guide(_) | Dialog::Blocked(_) => false,
        }
    }
}

/// A box of the wanted size centred on `screen`, clamped to fit it.
pub fn dialog_area(screen: Rect, wanted_width: u16, wanted_height: u16) -> Rect {
    let width = wanted_width.min(screen.width);
    let height = wanted_height.min(screen.height);
    Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    )
}

/// Clear `area` and draw a bordered box titled `title`; returns the inside.
pub(crate) fn draw_box(frame: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::new()
        .borders(Borders::ALL)
        .title(format!(" {} ", shown(title)))
        .border_style(theme::ACCENT);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    inner
}

/// Draw `line` on `row` of `inner`, if that row exists.
pub(crate) fn put(frame: &mut Frame, inner: Rect, row: u16, line: Line) {
    if row < inner.height {
        let rect = Rect::new(inner.x, inner.y + row, inner.width, 1);
        frame.render_widget(Paragraph::new(line), rect);
    }
}

/// "Remember this folder for this file type: Image", beside a tick.
pub(crate) fn remember_text(kind: FileType) -> String {
    format!("Remember this folder for this file type: {}", kind.label())
}

/// A line with its tick: "[x] …" or "[ ] …".
pub(crate) fn tick_text(ticked: bool, text: &str) -> String {
    let tick = if ticked { "[x]" } else { "[ ]" };
    format!("{tick} {text}")
}

/// Draw a line with a tick on `row` of `inner`; its area if it fits.
pub(crate) fn draw_tick(
    frame: &mut Frame,
    inner: Rect,
    row: u16,
    text: &str,
    focused: bool,
) -> Option<Rect> {
    if row >= inner.height {
        return None;
    }
    let style = if focused {
        theme::FIELD_FOCUSED
    } else {
        theme::ACCENT
    };
    let width = (text.chars().count() as u16).min(inner.width);
    let rect = Rect::new(inner.x, inner.y + row, width, 1);
    frame.render_widget(Paragraph::new(text).style(style), rect);
    Some(rect)
}

/// Buttons side by side on `row` of `inner` from column `x`, two cells apart.
/// Each acts as its key when clicked; those that don't fit are left out.
pub(crate) fn render_buttons(
    frame: &mut Frame,
    inner: Rect,
    row: u16,
    x: u16,
    buttons: &[(&str, KeyCode, Style)],
) -> Vec<(Rect, DialogTarget)> {
    let mut hits = Vec::new();
    if row >= inner.height {
        return hits;
    }
    let mut x = x;
    for (label, code, style) in buttons {
        let width = label.chars().count() as u16;
        if x + width > inner.right() {
            break;
        }
        let rect = Rect::new(x, inner.y + row, width, 1);
        frame.render_widget(Paragraph::new(*label).style(*style), rect);
        hits.push((rect, DialogTarget::Key(*code)));
        x += width + 2;
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::add::AddDialog;
    use super::confirm::ConfirmDialog;
    use super::speed::SpeedDialog;
    use super::*;
    use crate::tui::state::test_support::{choosing_summary, sample_app};
    use crate::tui::state::App;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn tiny_files() -> files::FilesDialog {
        let file = |n: usize| crate::find::FoundFile {
            url: format!("https://a.example/{n}.zip"),
            name: format!("{n}.zip"),
            size_bytes: Some(10),
            host: "a.example".to_string(),
            link_text: String::new(),
            mirrors: Vec::new(),
            suggested: false,
            why: None,
            sha256: None,
            via: None,
        };
        let found = crate::find::FoundFiles {
            page: "https://a.example/".to_string(),
            title: Some("A page with a long title that will not fit".to_string()),
            sets: Vec::new(),
            files: (0..20).map(file).collect(),
            host_pages: Vec::new(),
            skipped: Default::default(),
            release: None,
            more_in_browser: false,
        };
        files::FilesDialog::new(&found, None).unwrap()
    }

    #[test]
    fn dialog_area_is_centred_and_clamped_to_the_screen() {
        let screen = Rect::new(0, 0, 100, 30);
        assert_eq!(dialog_area(screen, 60, 10), Rect::new(20, 10, 60, 10));
        let tiny = Rect::new(0, 0, 30, 8);
        assert_eq!(dialog_area(tiny, 60, 12), tiny);
        assert_eq!(dialog_area(Rect::new(0, 0, 0, 0), 60, 12).area(), 0);
    }

    #[test]
    fn dialogs_fit_tiny_terminals_without_panicking() {
        let base = sample_app();
        let d = base.downloads[0].clone();
        let dialogs = [
            Dialog::Add(Box::new(AddDialog::new(
                None,
                Some("https://example.com/a"),
            ))),
            Dialog::Confirm(ConfirmDialog::cancel(&d)),
            Dialog::Confirm(ConfirmDialog::stop_daemon(2)),
            Dialog::Speed(SpeedDialog::new(&d)),
            Dialog::Quality(Box::new(
                quality::QualityDialog::new(&choosing_summary("dl_9"), None).unwrap(),
            )),
            Dialog::Files(Box::new(tiny_files())),
        ];
        for (width, height) in [(30, 8), (10, 3), (1, 1)] {
            for dialog in &dialogs {
                let mut app = sample_app();
                app.dialogs.push(dialog.clone());
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|f| crate::tui::screens::render(f, &mut app))
                    .unwrap();
                for (rect, _) in &app.hits.dialog {
                    assert!(
                        rect.right() <= width && rect.bottom() <= height,
                        "{rect:?} outside {width}x{height}"
                    );
                }
            }
            let mut app = App {
                help_open: true,
                ..sample_app()
            };
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| crate::tui::screens::render(f, &mut app))
                .unwrap();
        }
    }
}
