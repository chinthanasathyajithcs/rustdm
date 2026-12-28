//! The box a browser download opens in the dashboard (N5): what the file is,
//! where it goes (typed, or picked with Browse), its name, and Start, Later
//! or Cancel. Start closes it; the download goes on in the list.

use super::{
    dialog_area, draw_box, draw_tick, put, remember_text, render_buttons, tick_text, DialogResult,
    DialogTarget,
};
use crate::dirs::{full_folder, home_dir};
use crate::file_type::FileType;
use crate::ipc::protocol::{DownloadSummary, PlaceParams};
use crate::tui::action::Action;
use crate::tui::console_text::shown;
use crate::tui::daemon_link::ActionError;
use crate::tui::format::format_bytes;
use crate::tui::theme;
use crate::tui::widgets::text_field::TextField;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::path::PathBuf;

const NO_FOLDER: &str = "Type the folder to save it in, or Browse";
const NO_NAME: &str = "Type a name for the file";
/// The Browse button acts as this key; Ctrl+B does the same.
pub const BROWSE_KEY: KeyCode = KeyCode::F(4);
/// The Cancel button acts as this key; Ctrl+X does the same.
const CANCEL_KEY: KeyCode = KeyCode::F(8);
const BROWSE_LABEL: &str = "[ Browse… ]";
const DIALOG_WIDTH: u16 = 76;
/// Borders, message, name, size, gap, two rows per field, the two ticks and
/// their hint, a gap and the buttons.
const DIALOG_HEIGHT: u16 = 2 + 13;
const LABEL_WIDTH: u16 = 9;
const ROW_FOLDER: u16 = 4;
const ROW_NAME: u16 = 6;
const ROW_REMEMBER: u16 = 8;
const ROW_STOP_ASKING: u16 = 9;
const ROW_BUTTONS: u16 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveField {
    Folder,
    Name,
    Remember,
    StopAsking,
}

impl SaveField {
    const ALL: [SaveField; 4] = [
        SaveField::Folder,
        SaveField::Name,
        SaveField::Remember,
        SaveField::StopAsking,
    ];
}

#[derive(Clone, Debug)]
pub struct SaveDialog {
    id: String,
    name: String,
    /// "5.8 GiB · releases.ubuntu.com".
    about: String,
    folder: TextField,
    file_name: TextField,
    /// Offer this folder for the next files of the same type too.
    remember: bool,
    stop_asking: bool,
    focus: SaveField,
    folder_error: Option<String>,
    name_error: Option<String>,
    error: Option<String>,
    pending: bool,
    /// The folder picker is open.
    browsing: bool,
}

/// "5.8 GiB · releases.ubuntu.com", or just the site while the size is unknown.
fn about(d: &DownloadSummary) -> String {
    let site = url::Url::parse(&d.url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_default();
    match d.total_bytes {
        Some(size) if size > 0 => format!("{} · {site}", format_bytes(size)),
        _ => site,
    }
}

impl SaveDialog {
    /// The box for a browser download that waits for its folder: the folder
    /// and name it would get, the cursor on the folder.
    pub fn new(d: &DownloadSummary) -> Self {
        Self {
            id: d.id.clone(),
            name: d.filename.clone(),
            about: about(d),
            folder: TextField::new(&d.destination.display().to_string()),
            file_name: TextField::new(&d.filename),
            remember: true,
            stop_asking: false,
            focus: SaveField::Folder,
            folder_error: None,
            name_error: None,
            error: None,
            pending: false,
            browsing: false,
        }
    }

    /// The download this box is for.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn folder_text(&self) -> &str {
        self.folder.text()
    }

    /// The folder picker answered: a folder, nothing (cancelled), or why it
    /// couldn't open.
    pub fn picked(&mut self, answer: Result<Option<PathBuf>, String>) {
        self.browsing = false;
        match answer {
            Ok(Some(folder)) => {
                self.folder = TextField::new(&folder.display().to_string());
                self.folder_error = None;
            }
            Ok(None) => {}
            Err(why) => self.folder_error = Some(why),
        }
        self.focus = SaveField::Folder;
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if self.pending || self.browsing {
                    // Waiting for rdmd or the picker; Esc still steps away.
                    return if key.code == KeyCode::Esc && !self.browsing {
                        DialogResult::Close
                    } else {
                        DialogResult::Used
                    };
                }
                self.handle_key(key)
            }
            Event::Paste(text) if !self.pending => {
                match self.focus {
                    SaveField::Folder => self.folder.paste(text),
                    SaveField::Name => self.file_name.paste(text),
                    SaveField::Remember | SaveField::StopAsking => {}
                }
                DialogResult::Used
            }
            _ => DialogResult::Used,
        }
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Field(i) => {
                if let Some(field) = SaveField::ALL.get(i) {
                    self.focus = *field;
                    self.turn_tick();
                }
                DialogResult::Used
            }
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            DialogTarget::Row(_) => DialogResult::Used,
        }
    }

    fn handle_key(&mut self, key: &KeyEvent) -> DialogResult {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => return DialogResult::Close,
            KeyCode::Enter => return self.start(),
            BROWSE_KEY => return self.browse(),
            KeyCode::Char('b') if ctrl => return self.browse(),
            CANCEL_KEY => return self.cancel(),
            KeyCode::Char('x') if ctrl => return self.cancel(),
            KeyCode::Tab | KeyCode::Down => self.move_focus(1),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(SaveField::ALL.len() - 1),
            KeyCode::Char(' ') if self.turn_tick() => {}
            _ => {
                match self.focus {
                    SaveField::Folder => self.folder.handle_key(key),
                    SaveField::Name => self.file_name.handle_key(key),
                    SaveField::Remember | SaveField::StopAsking => false,
                };
            }
        }
        DialogResult::Used
    }

    /// Tick or untick the line the cursor is on; false when it is a field.
    fn turn_tick(&mut self) -> bool {
        match self.focus {
            SaveField::Remember => self.remember = !self.remember,
            SaveField::StopAsking => self.stop_asking = !self.stop_asking,
            SaveField::Folder | SaveField::Name => return false,
        }
        true
    }

    fn move_focus(&mut self, step: usize) {
        let at = SaveField::ALL
            .iter()
            .position(|f| *f == self.focus)
            .unwrap_or(0);
        self.focus = SaveField::ALL[(at + step) % SaveField::ALL.len()];
    }

    fn browse(&mut self) -> DialogResult {
        self.browsing = true;
        self.folder_error = None;
        let start = full_folder(self.folder.text().trim(), home_dir().as_deref())
            .unwrap_or_else(|_| home_dir().unwrap_or_default());
        DialogResult::Submit(Action::BrowseFolder(start))
    }

    fn cancel(&mut self) -> DialogResult {
        self.pending = true;
        DialogResult::Submit(Action::Remove(self.id.clone()))
    }

    fn start(&mut self) -> DialogResult {
        self.folder_error = None;
        self.name_error = None;
        self.error = None;
        let name = self.file_name.text().trim();
        if name.is_empty() {
            self.name_error = Some(NO_NAME.to_string());
            self.focus = SaveField::Name;
            return DialogResult::Used;
        }
        let folder = self.folder.text().trim();
        let folder = match folder {
            "" => Err(NO_FOLDER.to_string()),
            typed => full_folder(typed, home_dir().as_deref()),
        };
        let folder = match folder {
            Ok(folder) => folder,
            Err(why) => {
                self.folder_error = Some(why);
                self.focus = SaveField::Folder;
                return DialogResult::Used;
            }
        };
        self.pending = true;
        DialogResult::Submit(Action::Place {
            params: PlaceParams {
                id: self.id.clone(),
                folder,
                filename: Some(name.to_string()),
                remember: self.remember,
                ..PlaceParams::default()
            },
            stop_asking: self.stop_asking,
        })
    }

    pub fn set_error(&mut self, err: &ActionError) {
        self.pending = false;
        if err.is_about_folder() {
            self.folder_error = Some(err.message.clone());
            self.focus = SaveField::Folder;
        } else {
            self.error = Some(err.message.clone());
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let inner = draw_box(
            frame,
            dialog_area(area, DIALOG_WIDTH, DIALOG_HEIGHT),
            "Save this download",
        );
        let message = match (&self.error, self.pending, self.browsing) {
            (Some(err), ..) => Span::styled(shown(err).into_owned(), theme::ERROR),
            (None, _, true) => {
                Span::styled("Pick a folder in the window that opened…", theme::MUTED)
            }
            (None, true, _) => Span::styled("Working…", theme::MUTED),
            _ => Span::styled("From your browser · Tab moves between fields", theme::DIM),
        };
        put(frame, inner, 0, Line::from(message));
        put(
            frame,
            inner,
            1,
            Line::from(Span::styled(shown(&self.name).into_owned(), theme::CURRENT)),
        );
        put(
            frame,
            inner,
            2,
            Line::from(Span::styled(self.about.clone(), theme::MUTED)),
        );

        let mut hits = Vec::new();
        let browse_width = BROWSE_LABEL.chars().count() as u16;
        let folder_width = inner.width.saturating_sub(LABEL_WIDTH + browse_width + 1);
        if let Some(rect) = self.field(frame, inner, ROW_FOLDER, SaveField::Folder, folder_width) {
            hits.push((rect, DialogTarget::Field(0)));
            let button = Rect::new(rect.right() + 1, rect.y, browse_width, 1);
            if button.right() <= inner.right() {
                frame.render_widget(Paragraph::new(BROWSE_LABEL).style(theme::BUTTON), button);
                hits.push((button, DialogTarget::Key(BROWSE_KEY)));
            }
        }
        self.under(
            frame,
            inner,
            ROW_FOLDER + 1,
            self.folder_error.as_deref(),
            "Ctrl+B or F4 opens the folder picker",
        );
        let name_width = inner.width.saturating_sub(LABEL_WIDTH);
        if let Some(rect) = self.field(frame, inner, ROW_NAME, SaveField::Name, name_width) {
            hits.push((rect, DialogTarget::Field(1)));
        }
        self.under(frame, inner, ROW_NAME + 1, self.name_error.as_deref(), "");

        let kind = FileType::of_name(self.file_name.text().trim());
        let ticks = [
            (
                ROW_REMEMBER,
                SaveField::Remember,
                tick_text(self.remember, &remember_text(kind)),
            ),
            (
                ROW_STOP_ASKING,
                SaveField::StopAsking,
                tick_text(
                    self.stop_asking,
                    "Don't ask again: start browser downloads right away",
                ),
            ),
        ];
        for (at, (row, field, text)) in (2..).zip(ticks) {
            let focused = self.focus == field && !self.pending;
            if let Some(rect) = draw_tick(frame, inner, row, &text, focused) {
                hits.push((rect, DialogTarget::Field(at)));
            }
        }
        let hint = "    Space ticks it · Settings can turn asking back on";
        put(
            frame,
            inner,
            ROW_STOP_ASKING + 1,
            Line::from(Span::styled(hint, theme::DIM)),
        );

        hits.extend(render_buttons(
            frame,
            inner,
            ROW_BUTTONS,
            inner.x,
            &[
                ("[ Enter Start ]", KeyCode::Enter, theme::BUTTON_ADD),
                ("[ Esc Later ]", KeyCode::Esc, theme::BUTTON),
                ("[ Ctrl+X Cancel ]", CANCEL_KEY, theme::BUTTON),
            ],
        ));
        hits
    }

    /// One field's label and value, `width` wide; its area if it fits.
    fn field(
        &self,
        frame: &mut Frame,
        inner: Rect,
        row: u16,
        field: SaveField,
        width: u16,
    ) -> Option<Rect> {
        if row >= inner.height || width == 0 {
            return None;
        }
        let y = inner.y + row;
        let label = if field == SaveField::Folder {
            "Save to"
        } else {
            "Name"
        };
        frame.render_widget(
            Paragraph::new(label).style(theme::MUTED),
            Rect::new(inner.x, y, LABEL_WIDTH, 1),
        );
        let value = Rect::new(inner.x + LABEL_WIDTH, y, width, 1);
        let focused = self.focus == field && !self.pending && !self.browsing;
        let text = if field == SaveField::Folder {
            &self.folder
        } else {
            &self.file_name
        };
        text.render(frame, value, focused);
        Some(value)
    }

    /// The error under a field, or its hint.
    fn under(&self, frame: &mut Frame, inner: Rect, row: u16, error: Option<&str>, hint: &str) {
        let under = match error {
            Some(err) => Span::styled(err.to_string(), theme::ERROR),
            None => Span::styled(hint.to_string(), theme::DIM),
        };
        let indent = Span::raw(" ".repeat(LABEL_WIDTH as usize));
        put(frame, inner, row, Line::from(vec![indent, under]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{AddedBy, DownloadStatus, WaitReason};

    /// A full path on this system, as the box only takes full paths.
    const DIR: &str = if cfg!(windows) {
        r"C:\Users\me\Downloads"
    } else {
        "/home/me/Downloads"
    };

    fn waiting() -> DownloadSummary {
        DownloadSummary {
            id: "dl_7".into(),
            url: "https://www.releases.example/u.iso".into(),
            destination: PathBuf::from(DIR),
            filename: "u.iso".into(),
            status: DownloadStatus::Waiting,
            total_bytes: Some(6 << 30),
            added_by: Some(AddedBy::Browser),
            wait_reason: Some(WaitReason::ChooseFolder),
            ..Default::default()
        }
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    #[test]
    fn it_says_what_the_file_is() {
        let d = SaveDialog::new(&waiting());
        assert_eq!(d.about, "6.0 GiB · releases.example");
        let unknown = SaveDialog::new(&DownloadSummary {
            total_bytes: None,
            ..waiting()
        });
        assert_eq!(unknown.about, "releases.example");
    }

    #[test]
    fn start_places_it_with_the_folder_and_name() {
        let mut d = SaveDialog::new(&waiting());
        d.handle_event(&key(KeyCode::Tab));
        d.handle_event(&key(KeyCode::End));
        d.handle_event(&Event::Paste("-new".into()));
        match d.handle_event(&key(KeyCode::Enter)) {
            DialogResult::Submit(Action::Place {
                params,
                stop_asking,
            }) => {
                assert_eq!(params.id, "dl_7");
                assert_eq!(params.folder, PathBuf::from(DIR));
                assert_eq!(params.filename.as_deref(), Some("u.iso-new"));
                assert!(!stop_asking);
            }
            other => panic!("{other:?}"),
        }
        assert!(d.is_pending());
    }

    #[test]
    fn space_on_the_tick_stops_asking_for_the_next_ones() {
        let mut d = SaveDialog::new(&waiting());
        d.handle_event(&key(KeyCode::BackTab));
        d.handle_event(&key(KeyCode::Char(' ')));
        let DialogResult::Submit(Action::Place { stop_asking, .. }) =
            d.handle_event(&key(KeyCode::Enter))
        else {
            panic!("no start");
        };
        assert!(stop_asking);
    }

    #[test]
    fn the_folder_is_remembered_unless_unticked() {
        let remember_of = |d: &mut SaveDialog| match d.handle_event(&key(KeyCode::Enter)) {
            DialogResult::Submit(Action::Place { params, .. }) => params.remember,
            other => panic!("{other:?}"),
        };
        assert!(remember_of(&mut SaveDialog::new(&waiting())));

        let mut by_key = SaveDialog::new(&waiting());
        by_key.handle_event(&key(KeyCode::Tab));
        by_key.handle_event(&key(KeyCode::Tab));
        by_key.handle_event(&key(KeyCode::Char(' ')));
        assert!(!remember_of(&mut by_key));

        let mut by_click = SaveDialog::new(&waiting());
        by_click.click(DialogTarget::Field(2));
        assert!(!remember_of(&mut by_click));
    }

    #[test]
    fn browse_asks_for_the_picker_and_takes_its_answer() {
        let mut d = SaveDialog::new(&waiting());
        assert_eq!(
            d.handle_event(&ctrl('b')),
            DialogResult::Submit(Action::BrowseFolder(PathBuf::from(DIR)))
        );
        // Keys wait while the picker is open.
        assert_eq!(d.handle_event(&key(KeyCode::Enter)), DialogResult::Used);
        d.picked(Ok(Some(PathBuf::from("/data/isos"))));
        assert_eq!(d.folder_text(), "/data/isos");
        d.handle_event(&key(BROWSE_KEY));
        d.picked(Ok(None));
        assert_eq!(d.folder_text(), "/data/isos");
        d.handle_event(&key(BROWSE_KEY));
        d.picked(Err("no picker".into()));
        assert_eq!(d.folder_error.as_deref(), Some("no picker"));
    }

    #[test]
    fn cancel_removes_the_download_and_esc_leaves_it_for_later() {
        let mut d = SaveDialog::new(&waiting());
        assert_eq!(
            d.handle_event(&ctrl('x')),
            DialogResult::Submit(Action::Remove("dl_7".into()))
        );
        let mut d = SaveDialog::new(&waiting());
        assert_eq!(d.handle_event(&key(KeyCode::Esc)), DialogResult::Close);
    }

    #[test]
    fn empty_fields_are_named() {
        let mut d = SaveDialog::new(&waiting());
        d.handle_event(&ctrl('u'));
        assert_eq!(d.handle_event(&key(KeyCode::Enter)), DialogResult::Used);
        assert_eq!(d.folder_error.as_deref(), Some(NO_FOLDER));
    }

    #[test]
    fn it_draws_the_file_the_fields_browse_and_the_buttons() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let d = SaveDialog::new(&waiting());
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut hits = Vec::new();
        terminal
            .draw(|f| hits = d.render(f, Rect::new(0, 0, 100, 24)))
            .unwrap();
        let text = crate::tui::state::test_support::screen_text(&terminal);
        for want in [
            "Save this download",
            "u.iso",
            "6.0 GiB · releases.example",
            "Save to",
            "[ Browse… ]",
            "[x] Remember this folder for this file type: Program",
            "[ ] Don't ask again",
            "[ Enter Start ]",
            "[ Esc Later ]",
            "[ Ctrl+X Cancel ]",
        ] {
            assert!(text.contains(want), "{want} missing:\n{text}");
        }
        assert!(hits
            .iter()
            .any(|(_, t)| *t == DialogTarget::Key(BROWSE_KEY)));
        for tick in [2, 3] {
            assert!(hits.iter().any(|(_, t)| *t == DialogTarget::Field(tick)));
        }
    }
}
