//! Text measured the way the Windows console draws it.
//!
//! ratatui puts a letter and its vowel sign ("පි") in one cell. The Windows
//! console gives every sign, joiner and variation mark a column of its own.
//! With the sign in a column ratatui knows nothing about, the next letter is
//! drawn over it, and a sign before a blank stays on screen after its name is
//! gone. So on such a console `shown` swaps each of them for a stand-in: a
//! private-use character one column wide, which gets a cell like any letter.
//! `CursorResync` draws the real sign in that cell. Other terminals keep the
//! text as it is.

use ratatui::buffer::{Buffer, Cell};
use ratatui::style::Style;
use ratatui::text::Span;
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

/// Private-use planes 15 and 16: stand-ins for signs from planes 0 and 1.
const STAND_IN_BASE: u32 = 0xF_0000;
const STAND_IN_END: u32 = 0x10_FFFD;
/// The last plane that has signs to stand in for.
const LAST_SIGN: u32 = 0x1_FFFD;
const REPLACEMENT: char = '\u{FFFD}';
const REGIONAL_A: u32 = 0x1F1E6;
const REGIONAL_Z: u32 = 0x1F1FF;
const SKIN_TONES: std::ops::RangeInclusive<char> = '\u{1F3FB}'..='\u{1F3FF}';

/// Whether this terminal gives signs columns of their own.
static SIGNS_TAKE_COLUMNS: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Tests run side by side, so each sets this for itself only.
    static FOR_THIS_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Set once, when the dashboard opens, from what the terminal was seen to do.
pub fn set_signs_take_columns(yes: bool) {
    SIGNS_TAKE_COLUMNS.store(yes, Ordering::Relaxed);
}

fn signs_take_columns() -> bool {
    #[cfg(test)]
    if FOR_THIS_TEST.get() {
        return true;
    }
    SIGNS_TAKE_COLUMNS.load(Ordering::Relaxed)
}

/// `text` as it should be given to ratatui for this terminal.
pub fn shown(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !signs_take_columns() {
        return Cow::Borrowed(text);
    }
    // A skin tone is a square of its own here; the plain emoji says it better.
    let kept = text.chars().filter(|c| !SKIN_TONES.contains(c));
    Cow::Owned(kept.map(one_cell_each).collect())
}

/// `text`'s characters as a text field shows them, one for each.
pub fn shown_chars(text: &str) -> Vec<char> {
    if text.is_ascii() || !signs_take_columns() {
        return text.chars().collect();
    }
    text.chars().map(one_cell_each).collect()
}

/// `c`, or what takes its place so that it never joins the character before it.
fn one_cell_each(c: char) -> char {
    let code = c as u32;
    if code >= STAND_IN_BASE || SKIN_TONES.contains(&c) {
        return REPLACEMENT;
    }
    // A flag is two letters the console draws as such, each two columns wide.
    if (REGIONAL_A..=REGIONAL_Z).contains(&code) {
        return char::from(b'A' + (code - REGIONAL_A) as u8);
    }
    if c.is_control() || (width(c) > 0 && !joins(c)) {
        return c;
    }
    Some(code)
        .filter(|code| *code <= LAST_SIGN)
        .and_then(|code| char::from_u32(STAND_IN_BASE + code))
        .unwrap_or(REPLACEMENT)
}

fn width(c: char) -> usize {
    Span::raw(c.encode_utf8(&mut [0; 4]) as &str).width()
}

/// Whether ratatui would put `c` in the cell of a letter before it. Some
/// signs do ("ෙ"), although they are counted as a column.
fn joins(c: char) -> bool {
    let pair = format!("a{c}");
    let cells = Span::raw(pair.as_str())
        .styled_graphemes(Style::new())
        .count();
    cells < 2
}

/// The cell with the real sign in it, when `cell` holds a stand-in.
pub fn real_sign(cell: &Cell) -> Option<Cell> {
    let code = cell.symbol().chars().next()? as u32;
    if !(STAND_IN_BASE..=STAND_IN_END).contains(&code) {
        return None;
    }
    let mut real = cell.clone();
    real.set_char(char::from_u32(code - STAND_IN_BASE)?);
    Some(real)
}

/// For text that did not go through `shown`: a cell with several characters
/// keeps only the first, so nothing on screen ever reaches into a column it
/// doesn't own.
pub fn keep_to_columns(buffer: &mut Buffer) {
    if !signs_take_columns() {
        return;
    }
    for cell in &mut buffer.content {
        let mut chars = cell.symbol().chars();
        if let (Some(first), Some(_)) = (chars.next(), chars.next()) {
            cell.set_char(first);
        }
    }
}

#[cfg(test)]
pub(crate) mod test_console {
    //! A console that gives every character a column, as Windows' does.

    use super::{width, FOR_THIS_TEST};

    /// Make this test's terminal one where signs take columns.
    pub fn signs_take_columns_in_this_test() {
        FOR_THIS_TEST.set(true);
    }

    /// The second column of a wide character.
    const WIDE_REST: char = '\0';

    pub struct Console {
        width: usize,
        rows: Vec<Vec<char>>,
    }

    impl Console {
        pub fn new(width: usize, height: usize) -> Self {
            Self {
                width,
                rows: vec![vec![' '; width]; height],
            }
        }

        /// Take what crossterm wrote: cursor moves, colours and text.
        pub fn write(&mut self, bytes: &str) {
            let (mut x, mut y) = (0, 0);
            let mut chars = bytes.chars();
            while let Some(c) = chars.next() {
                if c != '\x1b' {
                    self.put(&mut x, y, c);
                    continue;
                }
                assert_eq!(chars.next(), Some('['), "only CSI sequences are drawn");
                let mut numbers = String::new();
                let end = loop {
                    let c = chars.next().expect("a whole sequence");
                    if c.is_ascii_alphabetic() {
                        break c;
                    }
                    numbers.push(c);
                };
                if end == 'H' {
                    let (row, column) = numbers.split_once(';').unwrap();
                    y = row.parse::<usize>().unwrap() - 1;
                    x = column.parse::<usize>().unwrap() - 1;
                }
            }
        }

        fn put(&mut self, x: &mut usize, y: usize, c: char) {
            let columns = width(c).max(1);
            for i in 0..columns {
                if *x + i < self.width {
                    self.blank_wide(*x + i, y);
                    self.rows[y][*x + i] = if i == 0 { c } else { WIDE_REST };
                }
            }
            *x += columns;
        }

        /// Writing over half of a wide character blanks its other half.
        fn blank_wide(&mut self, x: usize, y: usize) {
            let row = &mut self.rows[y];
            if row[x] == WIDE_REST {
                row[x - 1] = ' ';
            } else if row.get(x + 1) == Some(&WIDE_REST) {
                row[x + 1] = ' ';
            }
        }

        pub fn row(&self, y: usize) -> String {
            let row: String = self.rows[y].iter().filter(|c| **c != WIDE_REST).collect();
            row.trim_end().to_string()
        }

        pub fn text(&self) -> String {
            let rows: Vec<String> = (0..self.rows.len()).map(|y| self.row(y)).collect();
            rows.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_console::{signs_take_columns_in_this_test, Console};
    use super::*;
    use crate::tui::cursor_resync::CursorResync;
    use ratatui::backend::{Backend, CrosstermBackend};
    use ratatui::layout::Rect;

    const NAMES: [&str; 5] = [
        "🔴පිට පිට robbery _ GTA VI - Ep 6.mp4",
        "GTA 6 එකේ ROLLS ROYCE එක නම් පිස්සුවක් 😱.mp4",
        "දෙතුන් පාරක් නම් අහනවා ෂුවර් ක්‍රියා.mp4",
        "ภาษาไทยนี้ தமிழ் हिन्दी e\u{301}a\u{308}.mp4",
        "👨\u{200D}👩 ❤\u{FE0F} 1\u{FE0F}\u{20E3} end",
    ];

    fn screen(lines: &[&str]) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 3));
        for (y, line) in lines.iter().enumerate() {
            buffer.set_string(0, y as u16, shown(line), Style::default());
        }
        keep_to_columns(&mut buffer);
        buffer
    }

    fn draw(console: &mut Console, from: &Buffer, to: &Buffer) {
        let mut bytes = Vec::new();
        CursorResync::new(CrosstermBackend::new(&mut bytes))
            .draw(from.diff(to).into_iter())
            .unwrap();
        console.write(&String::from_utf8(bytes).unwrap());
    }

    #[test]
    fn a_name_is_drawn_with_every_sign_and_leaves_nothing_behind() {
        signs_take_columns_in_this_test();
        let empty = Buffer::empty(Rect::new(0, 0, 60, 3));
        for name in NAMES {
            let mut console = Console::new(60, 3);
            let with_name = screen(&[name, "next row"]);
            draw(&mut console, &empty, &with_name);
            assert_eq!(console.row(0), name);
            assert_eq!(console.row(1), "next row");

            draw(&mut console, &with_name, &empty);
            assert_eq!(console.text().trim(), "", "left over from {name}");
        }
    }

    #[test]
    fn changing_one_name_for_another_shows_only_the_new_one() {
        signs_take_columns_in_this_test();
        let mut console = Console::new(60, 3);
        let mut now = Buffer::empty(Rect::new(0, 0, 60, 3));
        for name in NAMES.iter().chain(&["a.iso", NAMES[1], "", NAMES[0]]) {
            let next = screen(&[name]);
            draw(&mut console, &now, &next);
            assert_eq!(console.row(0), *name);
            now = next;
        }
    }

    #[test]
    fn text_that_was_not_prepared_loses_its_signs_but_leaves_nothing_behind() {
        signs_take_columns_in_this_test();
        let empty = Buffer::empty(Rect::new(0, 0, 60, 1));
        for name in NAMES.iter().chain(&["🇱🇰 👍🏽 ok"]) {
            let mut raw = empty.clone();
            raw.set_string(0, 0, name, Style::default());
            keep_to_columns(&mut raw);
            let mut console = Console::new(60, 1);
            draw(&mut console, &empty, &raw);
            draw(&mut console, &raw, &empty);
            assert_eq!(console.row(0), "", "left over from {name}");
        }
    }

    /// The dashboard on a console, as the user sees it after each step.
    #[test]
    fn leaving_the_list_of_downloads_leaves_no_signs_on_the_next_screen() {
        use crate::tui::state::{test_support::sample_app, Screen};
        use crate::tui::{screens, state::App};
        signs_take_columns_in_this_test();
        let area = Rect::new(0, 0, 150, 40);
        let drawn = |app: &mut App| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 40)).unwrap();
            terminal.draw(|f| screens::render(f, app)).unwrap();
            terminal.backend().buffer().clone()
        };
        let mut app = sample_app();
        for (download, name) in app.downloads.iter_mut().zip(NAMES) {
            download.filename = name.to_string();
        }
        let shown_name = app.downloads[0].filename.clone();

        let mut console = Console::new(150, 40);
        let mut now = Buffer::empty(area);
        for screen in [
            Screen::Downloads,
            Screen::Settings,
            Screen::Downloads,
            Screen::Logs,
            Screen::Settings,
        ] {
            app.screen = screen;
            let next = drawn(&mut app);
            draw(&mut console, &now, &next);
            now = next;
            let text = console.text();
            let mut fresh = Console::new(150, 40);
            draw(&mut fresh, &Buffer::empty(area), &now);
            assert_eq!(text, fresh.text(), "left over on {screen:?}");
            assert_eq!(
                text.contains(&shown_name),
                screen == Screen::Downloads,
                "{text}"
            );
        }
    }

    #[test]
    fn a_stand_in_takes_one_column_and_gives_its_sign_back() {
        signs_take_columns_in_this_test();
        for sign in ['\u{0DD2}', '\u{200D}', '\u{FE0F}', '\u{301}', '\u{1E000}'] {
            let text = shown(sign.encode_utf8(&mut [0; 4])).into_owned();
            assert_eq!(Span::raw(text.as_str()).width(), 1, "{sign:?}");
            let mut cell = Cell::default();
            cell.set_symbol(&text);
            assert_eq!(real_sign(&cell).unwrap().symbol(), sign.to_string());
        }
        let mut letter = Cell::default();
        letter.set_symbol("\u{0DB4}");
        assert!(real_sign(&letter).is_none());
    }

    #[test]
    fn flags_become_letters_and_skin_tones_go() {
        signs_take_columns_in_this_test();
        assert_eq!(shown("🇱🇰 👍🏽 ok"), "LK 👍 ok");
        assert_eq!(shown_chars("🇱🇰").len(), 2, "one for each character");
        assert_eq!(shown("\u{F0041}"), "\u{FFFD}", "not taken for a sign");
    }

    #[test]
    fn other_terminals_get_the_text_as_it_is() {
        for name in NAMES {
            assert!(matches!(shown(name), Cow::Borrowed(_)));
            assert_eq!(shown_chars(name), name.chars().collect::<Vec<_>>());
        }
    }
}
