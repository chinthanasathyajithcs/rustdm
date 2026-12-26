//! The files on a page (N1): what "Find files" in the Add dialog found, each
//! with a tick box, and the folder they all go in. Numbered parts are one
//! row, so a set is added whole.

use super::{dialog_area, draw_box, put, render_buttons, DialogResult, DialogTarget};
use crate::dirs::{full_folder, home_dir};
use crate::find::{FileSet, FoundFile, FoundFiles, Skipped};
use crate::ipc::protocol::{
    AddDownloadParams, DownloadDefaults, CODE_DESTINATION_EXISTS, CODE_INVALID_PATH,
    CODE_PERMISSION_DENIED,
};
use crate::mcp::batch::batch_folder;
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
use std::path::Path;

const DIALOG_WIDTH: u16 = 76;
/// Most file rows shown at once; more scroll.
const MAX_ROWS: u16 = 12;
/// Rows that are not file rows: the title, Folder, two notes and the buttons.
const FIXED_ROWS: u16 = 5;
const LABEL_WIDTH: u16 = 8;
const NONE_TICKED: &str = "Tick at least one file (Space)";

/// One row: a file, or every part of a set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub text: String,
    pub urls: Vec<String>,
    pub ticked: bool,
    /// The SHA-256 the project publishes, for a single file.
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesFocus {
    List,
    Folder,
}

#[derive(Clone, Debug)]
pub struct FilesDialog {
    title: String,
    rows: Vec<FileRow>,
    cursor: usize,
    focus: FilesFocus,
    folder: TextField,
    /// File-host pages and what was left out, in words.
    note: String,
    error: Option<String>,
    pending: bool,
}

impl FilesDialog {
    /// The list for `found`, going into a new folder named after the page
    /// inside the default folder: sets and suggested files first and
    /// ticked, the rest after them, each with its reason. `None` when it
    /// found no file.
    pub fn new(found: &FoundFiles, defaults: Option<&DownloadDefaults>) -> Option<Self> {
        let suggested = found.files.iter().filter(|f| f.suggested);
        let others = found.files.iter().filter(|f| !f.suggested);
        let rows: Vec<FileRow> = found
            .sets
            .iter()
            .map(set_row)
            .chain(suggested.chain(others).map(file_row))
            .collect();
        if rows.is_empty() {
            return None;
        }
        let folder = defaults
            .map(|d| batch_folder(&d.folder, found.title.as_deref(), Path::exists))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Some(Self {
            title: found.title.clone().unwrap_or_else(|| found.page.clone()),
            rows,
            cursor: 0,
            focus: FilesFocus::List,
            folder: TextField::new(&folder),
            note: note_text(found),
            error: None,
            pending: false,
        })
    }

    pub fn rows(&self) -> &[FileRow] {
        &self.rows
    }

    pub fn folder_text(&self) -> &str {
        self.folder.text()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn handle_event(&mut self, event: &Event) -> DialogResult {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if self.pending {
                    return if key.code == KeyCode::Esc {
                        DialogResult::Close
                    } else {
                        DialogResult::Used
                    };
                }
                self.handle_key(key)
            }
            Event::Paste(text) if !self.pending && self.focus == FilesFocus::Folder => {
                self.folder.paste(text);
                DialogResult::Used
            }
            _ => DialogResult::Used,
        }
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            _ if self.pending => DialogResult::Used,
            DialogTarget::Row(i) if i < self.rows.len() => {
                self.cursor = i;
                self.focus = FilesFocus::List;
                self.rows[i].ticked = !self.rows[i].ticked;
                DialogResult::Used
            }
            DialogTarget::Field(_) => {
                self.focus = FilesFocus::Folder;
                DialogResult::Used
            }
            _ => DialogResult::Used,
        }
    }

    fn handle_key(&mut self, key: &KeyEvent) -> DialogResult {
        let last = self.rows.len() - 1;
        let on_list = self.focus == FilesFocus::List;
        match key.code {
            KeyCode::Esc => return DialogResult::Close,
            KeyCode::Enter => return self.submit(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if on_list {
                    FilesFocus::Folder
                } else {
                    FilesFocus::List
                };
            }
            KeyCode::Up if on_list => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down if on_list => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Home if on_list => self.cursor = 0,
            KeyCode::End if on_list => self.cursor = last,
            KeyCode::Char(' ') if on_list => {
                let row = &mut self.rows[self.cursor];
                row.ticked = !row.ticked;
            }
            KeyCode::Char('a') if on_list => {
                let tick = !self.rows.iter().all(|r| r.ticked);
                self.rows.iter_mut().for_each(|r| r.ticked = tick);
            }
            _ if on_list => {}
            _ => {
                self.folder.handle_key(key);
            }
        }
        DialogResult::Used
    }

    fn submit(&mut self) -> DialogResult {
        self.error = None;
        match self.params() {
            Ok(params) => {
                self.pending = true;
                DialogResult::Submit(Action::Add(params))
            }
            Err((focus, message)) => {
                self.error = Some(message);
                self.focus = focus;
                DialogResult::Used
            }
        }
    }

    /// One `download.add` per ticked file, all into the folder.
    fn params(&self) -> Result<Vec<AddDownloadParams>, (FilesFocus, String)> {
        let home = home_dir();
        let folder = full_folder(self.folder.text(), home.as_deref())
            .map_err(|e| (FilesFocus::Folder, e))?;
        let params: Vec<AddDownloadParams> = self
            .rows
            .iter()
            .filter(|r| r.ticked)
            .flat_map(|r| r.urls.iter().map(|url| (url, r.sha256.clone())))
            .map(|(url, sha256)| AddDownloadParams {
                url: url.clone(),
                destination: Some(folder.clone()),
                sha256,
                ..Default::default()
            })
            .collect();
        if params.is_empty() {
            return Err((FilesFocus::List, NONE_TICKED.to_string()));
        }
        Ok(params)
    }

    /// Show why adding failed. Rows that were all added are unticked, so
    /// Enter again adds only the rest.
    pub fn set_error(&mut self, err: &ActionError) {
        self.pending = false;
        self.error = Some(err.message.clone());
        if !err.not_added.is_empty() {
            for row in &mut self.rows {
                row.ticked = row.urls.iter().any(|u| err.not_added.contains(u));
            }
        }
        let folder_problem = matches!(
            err.code,
            Some(CODE_INVALID_PATH | CODE_PERMISSION_DENIED | CODE_DESTINATION_EXISTS)
        );
        if folder_problem {
            self.focus = FilesFocus::Folder;
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let list_rows = (self.rows.len() as u16).min(MAX_ROWS);
        let inner = draw_box(
            frame,
            dialog_area(area, DIALOG_WIDTH, 2 + FIXED_ROWS + list_rows),
            "Files on this page",
        );
        let mut hits = Vec::new();
        put(
            frame,
            inner,
            0,
            Line::from(Span::styled(
                shown(&self.title).into_owned(),
                theme::PANEL_TITLE,
            )),
        );
        let list_rows = self.render_rows(frame, inner, &mut hits);
        let folder_row = 1 + list_rows;
        if let Some(rect) = self.render_folder(frame, inner, folder_row) {
            hits.push((rect, DialogTarget::Field(0)));
        }
        put(
            frame,
            inner,
            folder_row + 1,
            Line::from(Span::styled(self.note.clone(), theme::DIM)),
        );
        let ticked = self.rows.iter().filter(|r| r.ticked).count();
        let message = match (&self.error, self.pending) {
            (Some(err), _) => Span::styled(shown(err).into_owned(), theme::ERROR),
            (None, true) => Span::styled("Adding…", theme::MUTED),
            (None, false) => Span::styled(
                format!(
                    "{ticked} of {} ticked · Space ticks · a ticks all · Tab: folder",
                    self.rows.len()
                ),
                theme::DIM,
            ),
        };
        put(frame, inner, folder_row + 2, Line::from(message));
        hits.extend(render_buttons(
            frame,
            inner,
            folder_row + 3,
            inner.x,
            &[
                ("[ Enter Add ]", KeyCode::Enter, theme::BUTTON_ADD),
                ("[ Esc Cancel ]", KeyCode::Esc, theme::BUTTON),
            ],
        ));
        hits
    }

    /// Draw as many rows as fit, scrolled so the cursor's row shows.
    fn render_rows(
        &self,
        frame: &mut Frame,
        inner: Rect,
        hits: &mut Vec<(Rect, DialogTarget)>,
    ) -> u16 {
        let room = inner.height.saturating_sub(FIXED_ROWS).min(MAX_ROWS) as usize;
        let start = (self.cursor + 1).saturating_sub(room);
        let mut count = 0;
        for (i, row) in self.rows.iter().enumerate().skip(start).take(room) {
            let on_cursor = i == self.cursor && self.focus == FilesFocus::List;
            let style = if on_cursor {
                theme::SELECTED_ROW
            } else {
                theme::MUTED
            };
            let tick = if row.ticked { "[x]" } else { "[ ]" };
            let text = format!("{tick} {}", shown(&row.text));
            let rect = Rect::new(inner.x, inner.y + 1 + count, inner.width, 1);
            frame.render_widget(Paragraph::new(text).style(style), rect);
            hits.push((rect, DialogTarget::Row(i)));
            count += 1;
        }
        count
    }

    fn render_folder(&self, frame: &mut Frame, inner: Rect, row: u16) -> Option<Rect> {
        if row >= inner.height || inner.width <= LABEL_WIDTH {
            return None;
        }
        let y = inner.y + row;
        let label = Rect::new(inner.x, y, LABEL_WIDTH, 1);
        frame.render_widget(Paragraph::new("Folder").style(theme::MUTED), label);
        let value = Rect::new(inner.x + LABEL_WIDTH, y, inner.width - LABEL_WIDTH, 1);
        let focused = self.focus == FilesFocus::Folder && !self.pending;
        let style = if focused {
            theme::FIELD_FOCUSED
        } else {
            theme::FIELD
        };
        frame.render_widget(Paragraph::new("").style(style), value);
        self.folder.render(frame, value, focused);
        Some(value)
    }
}

fn size_or_blank(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "size not known".to_string(), format_bytes)
}

/// "game.part*.rar · 4 parts · 3.9 GiB · part 3 missing"
fn set_row(set: &FileSet) -> FileRow {
    let mut text = format!(
        "{} · {} parts · {}",
        set.name,
        set.files.len(),
        size_or_blank(set.size_bytes)
    );
    match set.missing.as_slice() {
        [] => text.push_str(" · the whole set"),
        [one] => text.push_str(&format!(" · part {one} missing")),
        many => text.push_str(&format!(" · {} parts missing", many.len())),
    }
    FileRow {
        text,
        urls: set.files.iter().map(|f| f.url.clone()).collect(),
        ticked: true,
        sha256: None,
    }
}

/// "7z2606-x64.exe · 1.6 MiB · newest, Windows 64-bit": the reason it is
/// suggested or not, or the site when there is none.
fn file_row(file: &FoundFile) -> FileRow {
    let mut text = format!(
        "{} · {} · {}",
        file.name,
        size_or_blank(file.size_bytes),
        file.why.as_deref().unwrap_or(&file.host)
    );
    if file.sha256.is_some() {
        text.push_str(" · checked");
    }
    FileRow {
        text,
        urls: vec![file.url.clone()],
        ticked: file.suggested,
        sha256: file.sha256.clone(),
    }
}

/// "2 links open a file host's page: start those in the browser. Left out:
/// 3 ads, 12 other pages."
pub fn note_text(found: &FoundFiles) -> String {
    let mut parts = Vec::new();
    if found.more_in_browser {
        parts.push("Your browser may show more: Find files on this page there.".to_string());
    }
    match found.host_pages.len() {
        0 => {}
        1 => parts.push("1 link opens a file host's page: start it in the browser.".to_string()),
        n => parts.push(format!(
            "{n} links open a file host's page: start those in the browser."
        )),
    }
    if let Some(left_out) = left_out_text(&found.skipped) {
        parts.push(left_out);
    }
    parts.join(" ")
}

fn left_out_text(s: &Skipped) -> Option<String> {
    let counts: Vec<String> = [
        (s.ads, "ad", "ads"),
        (s.shorteners, "short link", "short links"),
        (s.pages, "page", "pages"),
        (s.not_files, "page", "pages"),
        (s.unreachable, "dead link", "dead links"),
        (s.busy, "link on a busy site", "links on a busy site"),
        (s.not_checked, "unchecked link", "unchecked links"),
    ]
    .into_iter()
    .fold(
        Vec::<(usize, &str, &str)>::new(),
        |mut acc, (n, one, many)| {
            // Pages from the page itself and pages behind links read as one count.
            match acc.iter_mut().find(|(_, o, _)| *o == one) {
                Some(known) => known.0 += n,
                None => acc.push((n, one, many)),
            }
            acc
        },
    )
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect();
    (!counts.is_empty()).then(|| format!("Left out: {}.", counts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::HostPage;

    #[cfg(windows)]
    const DEFAULT_DIR: &str = r"C:\dl";
    #[cfg(not(windows))]
    const DEFAULT_DIR: &str = "/dl";

    fn defaults() -> DownloadDefaults {
        DownloadDefaults {
            folder: DEFAULT_DIR.into(),
            connections: 4,
            max_bytes_per_sec: 0,
            show_claude_downloads: true,
            ask_before_ai_downloads: false,
            ai_slows_any_download: true,
            keep_awake: true,
            unpack_finished: false,
            ask_where_to_save: true,
            sort_by_type: false,
        }
    }

    fn file(name: &str, size: Option<u64>) -> FoundFile {
        FoundFile {
            url: format!("https://f.example/{name}"),
            name: name.to_string(),
            size_bytes: size,
            host: "f.example".to_string(),
            link_text: String::new(),
            mirrors: Vec::new(),
            suggested: false,
            why: None,
            sha256: None,
            via: None,
        }
    }

    fn found() -> FoundFiles {
        FoundFiles {
            page: "https://f.example/post".to_string(),
            title: Some("Big Game".to_string()),
            sets: vec![FileSet {
                name: "g.part*.rar".to_string(),
                files: vec![
                    file("g.part1.rar", Some(1024)),
                    file("g.part2.rar", Some(1024)),
                ],
                missing: vec![3],
                size_bytes: Some(2048),
            }],
            files: vec![FoundFile {
                suggested: true,
                ..file("manual.pdf", None)
            }],
            host_pages: vec![HostPage {
                url: "https://host.example/f".to_string(),
                name: "x.zip".to_string(),
                link_text: String::new(),
            }],
            skipped: Skipped {
                ads: 2,
                pages: 3,
                not_files: 1,
                ..Skipped::default()
            },
            release: None,
            more_in_browser: false,
        }
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn added_urls(result: DialogResult) -> Vec<String> {
        match result {
            DialogResult::Submit(Action::Add(params)) => {
                params.into_iter().map(|p| p.url).collect()
            }
            other => panic!("expected an Add, got {other:?}"),
        }
    }

    #[test]
    fn a_set_and_a_suggested_file_start_ticked_in_a_folder_named_after_the_page() {
        let dialog = FilesDialog::new(&found(), Some(&defaults())).unwrap();
        let texts: Vec<&str> = dialog.rows().iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "g.part*.rar · 2 parts · 2.0 KiB · part 3 missing",
                "manual.pdf · size not known · f.example"
            ]
        );
        assert!(dialog.rows().iter().all(|r| r.ticked));
        let expected = Path::new(DEFAULT_DIR).join("Big Game");
        assert_eq!(dialog.folder_text(), expected.display().to_string());
    }

    #[test]
    fn suggested_files_come_first_ticked_with_their_reason() {
        let mut list = found();
        list.sets.clear();
        let mut old = file("tool-1.0.zip", Some(5));
        old.why = Some("older than tool-2.0.zip".to_string());
        let mut new = file("tool-2.0.zip", Some(6));
        new.suggested = true;
        new.why = Some("newest".to_string());
        list.files = vec![old, new];
        let dialog = FilesDialog::new(&list, None).unwrap();
        let rows: Vec<(&str, bool)> = dialog
            .rows()
            .iter()
            .map(|r| (r.text.as_str(), r.ticked))
            .collect();
        assert_eq!(
            rows,
            [
                ("tool-2.0.zip · 6 B · newest", true),
                ("tool-1.0.zip · 5 B · older than tool-2.0.zip", false)
            ]
        );
    }

    #[test]
    fn enter_adds_every_part_of_a_ticked_set_into_the_folder() {
        let mut dialog = FilesDialog::new(&found(), Some(&defaults())).unwrap();
        dialog.handle_event(&key(KeyCode::Down));
        dialog.handle_event(&key(KeyCode::Char(' ')));
        let result = dialog.handle_event(&key(KeyCode::Enter));
        let DialogResult::Submit(Action::Add(params)) = result.clone() else {
            panic!("{result:?}");
        };
        assert_eq!(
            added_urls(result),
            [
                "https://f.example/g.part1.rar",
                "https://f.example/g.part2.rar"
            ]
        );
        let folder = Path::new(DEFAULT_DIR).join("Big Game");
        assert!(params
            .iter()
            .all(|p| p.destination.as_deref() == Some(&*folder)));
        assert!(dialog.is_pending());
    }

    #[test]
    fn a_file_with_a_published_hash_is_added_with_it() {
        let hash = "f".repeat(64);
        let mut found = found();
        found.sets.clear();
        found.files[0].sha256 = Some(hash.clone());
        let mut dialog = FilesDialog::new(&found, Some(&defaults())).unwrap();
        assert!(
            dialog.rows()[0].text.ends_with(" · checked"),
            "{:?}",
            dialog.rows()
        );
        let result = dialog.handle_event(&key(KeyCode::Enter));
        let DialogResult::Submit(Action::Add(params)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(params[0].sha256.as_deref(), Some(hash.as_str()));
    }

    #[test]
    fn a_unticks_all_and_then_enter_asks_for_one() {
        let mut dialog = FilesDialog::new(&found(), Some(&defaults())).unwrap();
        dialog.handle_event(&key(KeyCode::Char('a')));
        assert!(dialog.rows().iter().all(|r| !r.ticked));
        assert_eq!(
            dialog.handle_event(&key(KeyCode::Enter)),
            DialogResult::Used
        );
        assert_eq!(dialog.error(), Some(NONE_TICKED));
        dialog.handle_event(&key(KeyCode::Char('a')));
        assert!(dialog.rows().iter().all(|r| r.ticked));
    }

    #[test]
    fn after_a_partial_failure_only_the_rows_not_added_stay_ticked() {
        let mut dialog = FilesDialog::new(&found(), Some(&defaults())).unwrap();
        dialog.handle_event(&key(KeyCode::Enter));
        dialog.set_error(&ActionError {
            message: "disk full".to_string(),
            code: None,
            not_added: vec!["https://f.example/manual.pdf".to_string()],
        });
        let ticked: Vec<bool> = dialog.rows().iter().map(|r| r.ticked).collect();
        assert_eq!(ticked, [false, true]);
        assert!(!dialog.is_pending());
    }

    #[test]
    fn the_note_names_host_pages_and_what_was_left_out() {
        assert_eq!(
            note_text(&found()),
            "1 link opens a file host's page: start it in the browser. Left out: 2 ads, 4 pages."
        );
    }

    #[test]
    fn a_page_without_files_gives_no_list() {
        let mut empty = found();
        empty.sets.clear();
        empty.files.clear();
        assert!(FilesDialog::new(&empty, None).is_none());
    }

    #[test]
    fn the_note_starts_with_the_browser_when_it_may_show_more() {
        let mut page = found();
        page.more_in_browser = true;
        let note = note_text(&page);
        assert!(
            note.starts_with("Your browser may show more: Find files on this page there."),
            "{note}"
        );
    }
}
