//! "Update available": opens by itself once a newer rustdm is out, and leads
//! to its download page. "Later" is remembered for that version; Settings
//! still shows it.

use super::{dialog_area, draw_box, put, render_buttons, DialogResult, DialogTarget};
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::theme;
use crate::update::Release;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::Frame;

const WIDTH: u16 = 64;
/// Lines of "what's new" at most; the release page has the rest.
const NOTE_LINES: usize = 5;
const HOW: &str = " Install it over this one. Your downloads and settings stay.";
const OPEN: &str = "[ Enter Open the download page ]";

#[derive(Clone, Debug)]
pub struct UpdateDialog {
    version: String,
    page: String,
    notes: Vec<String>,
    error: Option<String>,
    pending: bool,
}

impl UpdateDialog {
    pub fn new(newer: &Release) -> Self {
        Self {
            version: newer.version.clone(),
            page: newer.page(),
            notes: note_lines(&newer.notes, usize::from(WIDTH) - 4),
            error: None,
            pending: false,
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        let Event::Key(key) = event else {
            return DialogResult::Used;
        };
        if key.kind != KeyEventKind::Press {
            return DialogResult::Used;
        }
        match key.code {
            KeyCode::Esc => DialogResult::Close,
            KeyCode::Enter if !self.pending => {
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
        // The versions, what's new, how to install it, a line for an error,
        // and the buttons.
        let height = self.notes.len() as u16 + 6;
        let area = dialog_area(area, WIDTH, height);
        let inner = draw_box(frame, area, "Update available");
        let versions = format!(
            " rustdm {} is out. You have {}.",
            self.version,
            crate::VERSION
        );
        put(frame, inner, 0, Line::from(shown(&versions).into_owned()));
        let mut row = 1;
        for note in &self.notes {
            let note = Span::styled(format!(" {}", shown(note)), theme::MUTED);
            put(frame, inner, row, Line::from(note));
            row += 1;
        }
        put(frame, inner, row, Line::from(HOW));
        row += 1;
        if let Some(error) = &self.error {
            let error = Span::styled(format!(" {}", shown(error)), theme::ERROR);
            put(frame, inner, row, Line::from(error));
        }
        let buttons = [
            (OPEN, KeyCode::Enter, theme::ACCENT),
            ("[ Esc Later ]", KeyCode::Esc, theme::ACCENT),
        ];
        render_buttons(frame, inner, row + 1, inner.x + 1, &buttons)
    }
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

/// `text` in lines of at most `width` characters, broken between words. A
/// longer word stays whole and is cut where the window ends.
pub(super) fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::dialogs::Dialog;
    use crate::tui::screens::{handle_event, render};
    use crate::tui::state::test_support::screen_text;
    use crate::tui::state::App;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::Path;

    fn release(version: &str) -> Release {
        Release {
            version: version.to_string(),
            notes: "## What's new\n\n- Faster downloads\n* Small fixes\n".to_string(),
        }
    }

    /// A dashboard that has just started, with `version` out.
    fn started(prefs: &Path, version: &str) -> App {
        let mut app = App {
            newer_rustdm: Some(release(version)),
            ..App::with_prefs(prefs)
        };
        app.offer_update();
        app
    }

    fn press(app: &mut App, code: KeyCode) -> Option<Action> {
        handle_event(app, &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    #[test]
    fn a_newer_version_is_offered_with_what_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = started(&dir.path().join("p.json"), "9.0.0");
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let text = screen_text(&terminal);
        for part in [
            "Update available",
            &format!("rustdm 9.0.0 is out. You have {}.", crate::VERSION),
            "What's new",
            "Faster downloads",
            "Small fixes",
            HOW,
            OPEN,
            "[ Esc Later ]",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.contains("##"), "{text}");
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Some(Action::OpenPage(release("9.0.0").page()))
        );
        assert_eq!(press(&mut app, KeyCode::Enter), None, "only once");
    }

    #[test]
    fn later_is_remembered_for_this_version_only() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("p.json");
        let mut app = started(&prefs, "9.0.0");
        assert_eq!(press(&mut app, KeyCode::Esc), None);
        assert!(app.dialogs.is_empty());

        assert!(started(&prefs, "9.0.0").dialogs.is_empty(), "asked before");
        assert!(matches!(
            started(&prefs, "9.1.0").dialogs.last(),
            Some(Dialog::Update(_))
        ));
    }

    #[test]
    fn a_page_that_does_not_open_says_why_and_can_be_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = started(&dir.path().join("p.json"), "9.0.0");
        press(&mut app, KeyCode::Enter);
        app.apply_outcome(Err(ActionError {
            message: "Couldn't open the page: no".to_string(),
            ..Default::default()
        }));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(screen_text(&terminal).contains("Couldn't open the page: no"));
        assert!(press(&mut app, KeyCode::Enter).is_some());
    }

    fn draw(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        screen_text(&terminal)
    }

    fn click(app: &mut App, column: u16, row: u16) -> Option<Action> {
        use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        handle_event(app, &Event::Mouse(mouse))
    }

    #[test]
    fn an_open_dashboard_tells_a_new_version_in_the_footer_only() {
        let mut app = App::default();
        app.set_newer_rustdm(None);
        assert_eq!(app.notice, None);
        app.set_newer_rustdm(Some(release("9.0.0")));
        assert!(app.dialogs.is_empty(), "nothing opens over the user's work");
        assert!(draw(&mut app).contains("rustdm 9.0.0 is out: click here"));

        // Known now: a later message is not pushed aside by it again.
        app.notify("Added dl_1", false);
        app.set_newer_rustdm(Some(release("9.0.0")));
        assert_eq!(app.notice.as_ref().unwrap().text, "Added dl_1");
        app.set_newer_rustdm(Some(release("9.1.0")));
        assert!(draw(&mut app).contains("rustdm 9.1.0 is out"));
    }

    #[test]
    fn the_footer_message_moves_and_comes_back_on_the_right() {
        const TEXT: &str = "rustdm 9.0.0 is out: click here to get it, or see Settings (s).";
        let mut app = App::default();
        app.set_newer_rustdm(Some(release("9.0.0")));
        assert!(app.notice_moves());
        let footer = |app: &mut App, width: u16| {
            let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
            terminal.draw(|f| render(f, app)).unwrap();
            screen_text(&terminal).lines().nth(29).unwrap().to_string()
        };
        assert!(footer(&mut app, 100).starts_with(TEXT), "readable at once");
        app.notice_moved = 7;
        let moved = footer(&mut app, 100);
        assert!(moved.starts_with("9.0.0 is out"), "{moved}");
        assert!(moved.ends_with("rustdm "), "{moved}");
        app.notice_moved = 100;
        assert!(footer(&mut app, 100).starts_with(TEXT), "once around");

        // A window narrower than the message shows all of it in turn.
        app.notice_moved = 40;
        assert!(footer(&mut app, 40).starts_with("t, or see Settings (s)."));
    }

    #[test]
    fn the_footer_message_rests_behind_other_things_and_others_never_move() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::with_prefs(&dir.path().join("p.json"));
        app.set_newer_rustdm(Some(release("9.0.0")));
        app.help_open = true;
        assert!(!app.notice_moves(), "Help is open");
        app.help_open = false;
        app.offer_update();
        assert!(!app.notice_moves(), "a dialog is open");
        app.dialogs.clear();
        app.notice_moved = 5;
        app.notify("Added dl_1", false);
        assert!(!app.notice_moves());
        app.set_newer_rustdm(Some(release("9.1.0")));
        assert_eq!(app.notice_moved, 0, "a new message starts at the left");
    }

    #[test]
    fn a_click_on_the_footer_message_opens_the_page() {
        let mut app = App::default();
        app.set_newer_rustdm(Some(release("9.0.0")));
        draw(&mut app);
        let (area, page) = app.hits.notice.clone().unwrap();
        assert_eq!((area.y, page), (29, release("9.0.0").page()));
        let open = Some(Action::OpenPage(release("9.0.0").page()));
        assert_eq!(area.width, 100, "the words move, so all of the line");
        assert_eq!(click(&mut app, area.x, 29), open);
        assert_eq!(click(&mut app, area.right() - 1, 29), open);
        assert_eq!(click(&mut app, area.x, 28), None, "above the line");

        app.help_open = true;
        assert_eq!(click(&mut app, area.x, 29), None, "Help covers it");
        app.help_open = false;
        app.notify("Added dl_1", false);
        draw(&mut app);
        assert_eq!(click(&mut app, area.x, 29), None, "another message");
    }

    #[test]
    fn with_nothing_newer_there_is_no_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::with_prefs(&dir.path().join("p.json"));
        app.offer_update();
        assert!(app.dialogs.is_empty());
    }

    #[test]
    fn long_notes_are_cut() {
        let notes = "- one line of the notes\n".repeat(40);
        assert_eq!(note_lines(&notes, 60).len(), NOTE_LINES);
        assert!(note_lines("", 60).is_empty());
        assert_eq!(
            note_lines("downloads continue faster", 18),
            ["downloads continue", "faster"]
        );
    }
}
