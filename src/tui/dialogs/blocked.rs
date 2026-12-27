//! "Windows is blocking this folder": opens over the box whose folder Windows
//! Security keeps rustdm out of, with the steps that allow rustdm. Esc goes
//! back to that box, which still holds what was typed.

use super::{dialog_area, draw_box, put, render_buttons, DialogResult, DialogTarget};
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::theme;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::{Path, PathBuf};

const WIDTH: u16 = 76;
/// The borders, the folder with its line, an empty line after each part, the
/// two lines that say why, the steps and the buttons.
const HEIGHT: u16 = 2 + 6 + STEPS.len() as u16 + 2;
const WHY: [&str; 2] = [
    "Its \"Controlled folder access\" keeps apps it doesn't know out of folders",
    "like Pictures, Documents, Videos and Music. You allow rustdm only once:",
];
/// The names are the ones Windows Security shows.
const STEPS: [&str; 5] = [
    "1  Press Enter: Windows Security opens.",
    "2  Click \"Allow an app through Controlled folder access\", then Yes.",
    "3  Click \"Add an allowed app\", then \"Recently blocked apps\".",
    "4  Click the + next to rdm.exe.",
    "5  Come back here, press Esc and try again.",
];

#[derive(Clone, Debug)]
pub struct BlockedDialog {
    folder: PathBuf,
}

impl BlockedDialog {
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
        }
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
            // It stays open: its steps are followed in the other window.
            KeyCode::Enter => DialogResult::Submit(Action::OpenWindowsSecurity),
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

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let area = dialog_area(area, WIDTH, HEIGHT);
        let inner = draw_box(frame, area, "Windows is blocking this folder");
        let folder = self.folder.display().to_string();
        let mut lines = vec![
            Line::from(" Windows Security doesn't let rustdm save in:"),
            Line::from(Span::styled(format!(" {}", shown(&folder)), theme::CURRENT)),
            Line::default(),
        ];
        lines.extend(WHY.map(|line| Line::from(Span::styled(format!(" {line}"), theme::MUTED))));
        lines.push(Line::default());
        lines.extend(STEPS.map(|step| Line::from(format!(" {step}"))));
        let buttons_row = lines.len() as u16 + 1;
        for (row, line) in lines.into_iter().enumerate() {
            put(frame, inner, row as u16, line);
        }
        let buttons = [
            (
                "[ Enter Open Windows Security ]",
                KeyCode::Enter,
                theme::BUTTON_ADD,
            ),
            ("[ Esc Back ]", KeyCode::Esc, theme::BUTTON),
        ];
        render_buttons(frame, inner, buttons_row, inner.x + 1, &buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::CODE_FOLDER_BLOCKED;
    use crate::tui::daemon_link::{ActionError, BlockedFolder};
    use crate::tui::dialogs::add::AddDialog;
    use crate::tui::dialogs::Dialog;
    use crate::tui::screens::{handle_event, render};
    use crate::tui::state::test_support::screen_text;
    use crate::tui::state::App;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    const FOLDER: &str = r"C:\Users\me\OneDrive\Pictures\Wallpapers";

    fn blocked() -> ActionError {
        ActionError {
            message: crate::folder_guard::blocked_message(Path::new(FOLDER)),
            code: Some(CODE_FOLDER_BLOCKED),
            blocked: Some(BlockedFolder {
                path: FOLDER.into(),
                restart: false,
            }),
            ..Default::default()
        }
    }

    fn press(app: &mut App, code: KeyCode) -> Option<Action> {
        handle_event(app, &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn drawn(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        screen_text(&terminal)
    }

    /// An Add box whose add was just turned down by Windows Security.
    fn app_after_a_block() -> App {
        let mut app = App::default();
        app.dialogs.push(Dialog::Add(Box::new(AddDialog::new(
            None,
            Some("https://example.com/a.jpg"),
        ))));
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            Some(Action::Add(_))
        ));
        app.apply_outcome(Err(blocked()));
        app
    }

    #[test]
    fn a_blocked_folder_opens_the_steps_that_allow_rustdm() {
        let mut app = app_after_a_block();
        let text = drawn(&mut app);
        assert!(text.contains("Windows is blocking this folder"), "{text}");
        assert!(text.contains(FOLDER), "{text}");
        for line in WHY.iter().chain(&STEPS) {
            assert!(text.contains(line), "{line:?} is not whole in\n{text}");
        }
        assert!(text.contains("[ Esc Back ]"), "{text}");
    }

    #[test]
    fn enter_opens_windows_security_and_the_steps_stay() {
        let mut app = app_after_a_block();
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Some(Action::OpenWindowsSecurity)
        );
        app.apply_outcome(Ok(Default::default()));
        assert!(matches!(app.dialogs.last(), Some(Dialog::Blocked(_))));
    }

    #[test]
    fn esc_goes_back_to_the_box_which_can_try_again() {
        let mut app = app_after_a_block();
        assert_eq!(press(&mut app, KeyCode::Esc), None);
        let text = drawn(&mut app);
        assert!(text.contains("Add a download"), "{text}");
        assert!(text.contains(crate::tui::state::BLOCKED_HERE), "{text}");
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            Some(Action::Add(_))
        ));
    }

    #[test]
    fn a_block_with_no_box_open_is_told_below_and_shows_the_steps() {
        let mut app = App::default();
        app.apply_outcome(Err(blocked()));
        assert!(matches!(app.dialogs.last(), Some(Dialog::Blocked(_))));
        let notice = app.notice.expect("told below too");
        assert!(notice.is_error && notice.text.contains("Windows Security"));
    }
}
