//! The guide for new users: small boxes, one after the other, that point at
//! the parts of the Downloads screen and say what each one is for. It opens
//! once by itself, after the welcome page, and again with `g` in Help.

use super::update::wrap_words;
use super::{put, render_buttons, DialogResult, DialogTarget};
use crate::tui::state::{Button, HitMap, Screen};
use crate::tui::theme;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear};
use ratatui::Frame;

const WIDTH: u16 = 62;
/// The borders, the title line, the empty line and the buttons.
const ROWS_AROUND_TEXT: u16 = 5;
/// The pointer aims at the middle of a small part of the screen, and at most
/// this far into a wide one.
const POINTER_MAX_COLUMN: u16 = 4;

/// The part of the screen a step is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Add,
    List,
    Details,
    Tabs,
    Settings,
    Keys,
}

struct Step {
    spot: Spot,
    title: &'static str,
    text: &'static str,
}

const STEPS: [Step; 6] = [
    Step {
        spot: Spot::Add,
        title: "Start a download",
        text: "Press a, or click Add, and paste a link. A browser or an AI app you connected \
               adds its downloads here by itself.",
    },
    Step {
        spot: Spot::List,
        title: "Your downloads",
        text: "Each download has its own line. Select one with ↑ and ↓ or a click. Then press \
               p to pause, r to resume, c to cancel, or o to open its folder.",
    },
    Step {
        spot: Spot::Tabs,
        title: "Find a download",
        text: "The tabs show only some of the downloads, such as the finished ones. Press ← \
               and →, or click a tab.",
    },
    Step {
        spot: Spot::Details,
        title: "Details",
        text: "More about the selected download: how far it is, its speed, and the parts it is \
               downloaded in.",
    },
    Step {
        spot: Spot::Settings,
        title: "Settings",
        text: "Press s for your folder, speed, browsers and AI apps. Everything from the \
               welcome page can be changed there.",
    },
    Step {
        spot: Spot::Keys,
        title: "Keys and help",
        text: "The most used keys are always on this line. Press ? for all of them, and then \
               g for this guide. You can close this window: your downloads go on.",
    },
];

#[derive(Clone, Debug, Default)]
pub struct GuideDialog {
    step: usize,
    /// Where this step's part of the screen was drawn, if it is shown.
    spot: Option<Rect>,
}

impl GuideDialog {
    /// Find this step's part of the screen, as it was just drawn.
    pub fn look_at(&mut self, hits: &HitMap, screen: Rect) {
        self.spot = find(STEPS[self.step].spot, hits, screen).filter(|r| !r.is_empty());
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
            KeyCode::Enter if self.is_last() => return DialogResult::Close,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => {
                self.step = (self.step + 1).min(STEPS.len() - 1);
            }
            KeyCode::Left | KeyCode::Backspace => self.step = self.step.saturating_sub(1),
            _ => {}
        }
        DialogResult::Used
    }

    pub fn click(&mut self, target: DialogTarget) -> DialogResult {
        match target {
            DialogTarget::Key(code) => {
                self.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            }
            DialogTarget::Field(_) | DialogTarget::Row(_) => DialogResult::Used,
        }
    }

    fn is_last(&self) -> bool {
        self.step + 1 == STEPS.len()
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, DialogTarget)> {
        let step = &STEPS[self.step];
        let width = WIDTH.min(area.width);
        let text = wrap_words(step.text, usize::from(width.saturating_sub(4)).max(1));
        let height = (text.len() as u16 + ROWS_AROUND_TEXT).min(area.height);
        let place = place_beside(self.spot, area, width, height);
        if let Some(spot) = self.spot {
            light_up(frame, spot);
        }
        let block = Block::bordered().border_style(theme::ACCENT);
        let inner = block.inner(place.area);
        frame.render_widget(Clear, place.area);
        frame.render_widget(block, place.area);
        if let Some((x, y, pointer)) = place.pointer {
            if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                cell.set_char(pointer).set_style(theme::CURRENT);
            }
        }
        let count = format!("  {} of {}", self.step + 1, STEPS.len());
        let title = vec![
            Span::styled(format!(" {}", step.title), theme::PANEL_TITLE),
            Span::styled(count, theme::MUTED),
        ];
        put(frame, inner, 0, Line::from(title));
        for (line, row) in text.iter().zip(1..) {
            put(frame, inner, row, Line::from(format!(" {line}")));
        }
        let mut buttons = Vec::new();
        if self.is_last() {
            buttons.push(("[ Enter Close ]", KeyCode::Enter, theme::ACCENT));
        } else {
            buttons.push(("[ Enter Next ]", KeyCode::Enter, theme::ACCENT));
        }
        if self.step > 0 {
            buttons.push(("[ ← Back ]", KeyCode::Left, theme::ACCENT));
        }
        if !self.is_last() {
            buttons.push(("[ Esc Close ]", KeyCode::Esc, theme::MUTED));
        }
        let row = inner.height.saturating_sub(1);
        render_buttons(frame, inner, row, inner.x + 1, &buttons)
    }
}

/// The rest of the screen is dimmed; `spot` stays bright. A single line also
/// gets a background, because some consoles hardly show the difference.
fn light_up(frame: &mut Frame, spot: Rect) {
    let buffer = frame.buffer_mut();
    buffer.set_style(spot, Style::new().remove_modifier(Modifier::DIM));
    if spot.height > 1 {
        return;
    }
    for position in spot.positions() {
        if let Some(cell) = buffer.cell_mut(position) {
            if cell.bg == Color::Reset {
                cell.set_bg(theme::palette::SELECTED_BG);
            }
        }
    }
}

/// Where `spot` is on the screen that was just drawn.
fn find(spot: Spot, hits: &HitMap, screen: Rect) -> Option<Rect> {
    let tabs = hits.tabs.iter().map(|(rect, _)| *rect);
    let tabs = tabs.reduce(|all, rect| all.union(rect));
    let keys = Rect::new(
        screen.x,
        screen.bottom().saturating_sub(1),
        screen.width,
        screen.height.min(1),
    );
    let details = hits
        .details
        .map(|d| Rect::new(d.line.x, d.line.y, d.line.width, d.shown));
    match spot {
        Spot::Add => {
            let mut buttons = hits.buttons.iter();
            buttons.find(|(_, b)| *b == Button::Add).map(|(r, _)| *r)
        }
        Spot::List => tabs.map(|tabs| {
            let top = tabs.bottom();
            let bottom = details.map_or(keys.y, |d| d.y);
            Rect::new(screen.x, top, screen.width, bottom.saturating_sub(top))
        }),
        Spot::Details => details,
        Spot::Tabs => tabs,
        Spot::Settings => {
            let mut screens = hits.screens.iter();
            let settings = screens.find(|(_, s)| *s == Screen::Settings);
            settings.map(|(rect, _)| *rect)
        }
        Spot::Keys => Some(keys),
    }
}

struct Place {
    area: Rect,
    /// An arrow to the spot, and where it goes on the box's border.
    pointer: Option<(u16, u16, char)>,
}

/// Under `spot`, or above it, or in the middle of the screen when neither
/// has room or there is no spot to point at.
fn place_beside(spot: Option<Rect>, screen: Rect, width: u16, height: u16) -> Place {
    let middle = Place {
        area: super::dialog_area(screen, width, height),
        pointer: None,
    };
    let Some(spot) = spot else {
        return middle;
    };
    let x = spot.x.min(screen.right().saturating_sub(width));
    let aim = spot.x + (spot.width / 2).min(POINTER_MAX_COLUMN);
    if spot.bottom() + height <= screen.bottom() {
        return Place {
            area: Rect::new(x, spot.bottom(), width, height),
            pointer: Some((aim, spot.bottom(), '▲')),
        };
    }
    if screen.y + height <= spot.y {
        let area = Rect::new(x, spot.y - height, width, height);
        return Place {
            pointer: Some((aim, area.bottom() - 1, '▼')),
            area,
        };
    }
    middle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::dialogs::Dialog;
    use crate::tui::screens::{handle_event, render};
    use crate::tui::state::test_support::{sample_app, screen_text};
    use crate::tui::state::App;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn press(app: &mut App, code: KeyCode) {
        let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        assert_eq!(handle_event(app, &event), None);
    }

    fn draw(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        screen_text(&terminal)
    }

    fn guided(app: &mut App) -> bool {
        matches!(app.dialogs.last(), Some(Dialog::Guide(_)))
    }

    #[test]
    fn next_goes_through_every_step_and_the_last_one_closes() {
        let mut app = sample_app();
        app.open_guide();
        for (i, step) in STEPS.iter().enumerate() {
            let text = draw(&mut app, 120, 34);
            assert!(text.contains(step.title), "{} in\n{text}", step.title);
            assert!(text.contains(&format!("{} of 6", i + 1)), "{text}");
            assert!(text.contains('▲') || text.contains('▼'), "{i}:\n{text}");
            assert_eq!(text.contains("[ ← Back ]"), i > 0);
            assert!(guided(&mut app));
            press(&mut app, KeyCode::Enter);
        }
        assert!(app.dialogs.is_empty());
    }

    #[test]
    fn the_box_never_covers_what_it_points_at() {
        let mut app = sample_app();
        app.open_guide();
        for step in &STEPS {
            draw(&mut app, 120, 34);
            let Some(Dialog::Guide(guide)) = app.dialogs.last() else {
                panic!("the guide closed");
            };
            let spot = guide.spot.unwrap();
            let screen = Rect::new(0, 0, 120, 34);
            let place = place_beside(Some(spot), screen, WIDTH, 8);
            assert!(!place.area.intersects(spot), "{:?}", step.spot);
            press(&mut app, KeyCode::Right);
        }
    }

    #[test]
    fn back_goes_back_and_esc_closes_at_any_step() {
        let mut app = sample_app();
        app.open_guide();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Left);
        assert!(draw(&mut app, 120, 34).contains("1 of 6"));
        press(&mut app, KeyCode::Esc);
        assert!(app.dialogs.is_empty());
    }

    #[test]
    fn it_opens_from_help_on_every_screen() {
        for key in ['s', 'l'] {
            let mut app = sample_app();
            press(&mut app, KeyCode::Char(key));
            press(&mut app, KeyCode::Char('?'));
            assert!(draw(&mut app, 120, 34).contains("g Guide"));
            press(&mut app, KeyCode::Char('g'));
            assert!(guided(&mut app));
            assert!(draw(&mut app, 120, 34).contains("Start a download"));
        }
    }

    #[test]
    fn small_windows_show_it_without_panicking() {
        for (width, height) in [(80, 24), (62, 12), (30, 8), (10, 3), (1, 1)] {
            let mut app = sample_app();
            app.open_guide();
            for _ in &STEPS {
                draw(&mut app, width, height);
                press(&mut app, KeyCode::Right);
            }
        }
    }
}
