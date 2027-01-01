//! "Update to 0.2.0": the button at the right end of the header while a newer
//! rustdm is out. It blinks twice when it appears and then stands still.

use crate::tui::theme;
use crate::update::Release;
use ratatui::layout::Rect;
use ratatui::text::Span;
use ratatui::widgets::Clear;
use ratatui::Frame;

/// Columns kept free on each side of it.
const MARGIN: u16 = 1;
/// The steps at which it is dark: two blinks.
const DARK_STEPS: [u8; 2] = [3, 5];
/// The blinks are over: it stays as it is.
pub const LAST_STEP: u8 = DARK_STEPS[1] + 1;

fn text(newer: &Release) -> String {
    format!(" Update to {} ", newer.version)
}

/// Its place at the right end of `header`, or `None` if it would cover what
/// stands in the first `taken` columns.
pub fn place(newer: &Release, header: Rect, taken: u16) -> Option<Rect> {
    let width = text(newer).chars().count() as u16;
    let needed = taken + MARGIN + width + MARGIN;
    (needed <= header.width).then(|| Rect {
        x: header.right() - MARGIN - width,
        width,
        ..header
    })
}

pub fn render(frame: &mut Frame, newer: &Release, blink_step: u8, place: Rect) {
    let with_margins = Rect {
        x: place.x - MARGIN,
        width: place.width + 2 * MARGIN,
        ..place
    };
    let style = if DARK_STEPS.contains(&blink_step) {
        theme::BUTTON
    } else {
        theme::BUTTON_ADD
    };
    frame.render_widget(Clear, with_margins);
    frame.render_widget(Span::styled(text(newer), style), place);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::action::Action;
    use crate::tui::screens::{handle_event, render as render_screen};
    use crate::tui::state::test_support::screen_text;
    use crate::tui::state::App;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::style::Color;
    use ratatui::Terminal;

    fn release(version: &str) -> Release {
        Release {
            version: version.to_string(),
            notes: String::new(),
        }
    }

    fn app_with(version: &str) -> App {
        let mut app = App::default();
        app.set_newer_rustdm(Some(release(version)));
        app
    }

    fn draw(app: &mut App, width: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal.draw(|f| render_screen(f, app)).unwrap();
        terminal
    }

    fn header(app: &mut App, width: u16) -> String {
        let text = screen_text(&draw(app, width));
        text.lines().next().unwrap().trim_end().to_string()
    }

    /// The button's background as it is drawn now.
    fn background(app: &mut App) -> Color {
        let terminal = draw(app, 120);
        let place = app.hits.new_version.unwrap();
        terminal.backend().buffer()[(place.x, place.y)].bg
    }

    fn click(app: &mut App, column: u16) -> Option<Action> {
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        handle_event(app, &Event::Mouse(mouse))
    }

    #[test]
    fn a_new_version_has_a_button_at_the_right_end_of_the_header() {
        let mut app = App::default();
        assert!(!header(&mut app, 120).contains("Update"));
        app.set_newer_rustdm(Some(release("9.0.0")));
        assert!(app.dialogs.is_empty(), "nothing opens over the user's work");
        assert!(header(&mut app, 120).ends_with(" Update to 9.0.0"));
        app.notify("Added dl_1", false);
        assert!(header(&mut app, 120).ends_with(" Update to 9.0.0"));
        app.set_newer_rustdm(None);
        assert!(!header(&mut app, 120).contains("Update"), "installed");
    }

    #[test]
    fn a_narrow_window_keeps_the_screen_names() {
        let mut app = app_with("9.0.0");
        let narrow = header(&mut app, 60);
        assert!(narrow.contains("Downloads · Settings · Logs"), "{narrow}");
        assert!(narrow.ends_with("  Update to 9.0.0"), "{narrow}");
        let narrower = header(&mut app, 50);
        assert!(narrower.contains("Downloads · Settings · Logs"));
        assert!(!narrower.contains("Update"), "{narrower}");
        assert_eq!(app.hits.new_version, None, "nothing there to click");
    }

    #[test]
    fn a_click_on_it_opens_the_update_window() {
        let mut app = app_with("9.0.0");
        draw(&mut app, 120);
        let place = app.hits.new_version.unwrap();
        for (column, opens) in [
            (place.x, true),
            (place.right() - 1, true),
            (place.x - 1, false),
            (place.right(), false),
        ] {
            assert_eq!(click(&mut app, column), None);
            assert_eq!(app.dialogs.pop().is_some(), opens, "column {column}");
        }
        app.help_open = true;
        click(&mut app, place.x);
        assert!(app.dialogs.is_empty(), "Help is open");
    }

    #[test]
    fn it_blinks_twice_and_then_stands_still() {
        let mut app = app_with("9.0.0");
        let light = theme::BUTTON_ADD.bg.unwrap();
        let mut dark = Vec::new();
        while app.has_to_blink() {
            dark.push(background(&mut app) != light);
            app.blink_step += 1;
        }
        assert_eq!(dark, [false, false, false, true, false, true]);
        assert_eq!(background(&mut app), light);

        app.set_newer_rustdm(Some(release("9.0.0")));
        assert!(!app.has_to_blink(), "the same version again");
        app.set_newer_rustdm(Some(release("9.1.0")));
        assert!(app.has_to_blink(), "the next one while rustdm is open");
        app.set_newer_rustdm(None);
        assert!(!app.has_to_blink());
    }

    #[test]
    fn it_waits_with_blinking_until_nothing_is_in_front_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::with_prefs(&dir.path().join("p.json"));
        app.set_newer_rustdm(Some(release("9.0.0")));
        app.offer_update();
        assert!(!app.dialogs.is_empty());
        assert!(!app.has_to_blink(), "\"Update available\" is open");
        app.close_dialog();
        assert!(app.has_to_blink(), "after Later");
        app.help_open = true;
        assert!(!app.has_to_blink(), "Help is open");
    }
}
