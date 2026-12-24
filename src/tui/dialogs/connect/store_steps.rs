//! The window's steps for the store's extension: the browser is open on its
//! page, and the user adds it there.

use super::*;

const HEIGHT: u16 = 14;
const FULL_VERSION: &str =
    "The full version also has the video button on YouTube. It is added by hand.";

impl ConnectDialog {
    pub(super) fn render_store(
        &self,
        frame: &mut Frame,
        area: Rect,
        browser: Browser,
    ) -> Vec<(Rect, DialogTarget)> {
        let name = browser.name();
        let title = format!("Connect {name}");
        let inner = draw_box(frame, dialog_area(area, WIDTH, HEIGHT), &title);
        let x = inner.x + STEP_INDENT.min(inner.width);

        let add = format!("Add rustdm in the store page that opened in {name}");
        put_step(frame, inner, 0, 1, add);
        let hint = match browser {
            Browser::Edge => "If Edge asks, allow extensions from other stores first.".to_string(),
            _ => format!("If {name} offers rustdm by itself, that works too."),
        };
        put_under(frame, inner, 1, &hint, theme::MUTED);
        put_under(frame, inner, 2, &store::page(), theme::FIELD_FOCUSED);
        let copy = (COPY_ADDRESS, KeyCode::Char('1'), theme::BUTTON);
        let mut hits = render_buttons(frame, inner, 3, x, &[copy]);
        let allow = "Press Allow on all sites, in the rustdm page that opens".to_string();
        put_step(frame, inner, 5, 2, allow);

        put_waiting(frame, inner, 7, name);
        self.put_note(frame, inner, 8);
        let by_hand = self.folder.is_some();
        if self.last_heard_with(browser, Way::ByHand) {
            let text = format!("Remove the rustdm added by hand from {name}, {BOTH_CATCH}");
            put(frame, inner, 9, Line::styled(text, theme::ERROR));
        } else if by_hand {
            put(frame, inner, 9, Line::styled(FULL_VERSION, theme::MUTED));
        }
        let mut buttons = vec![
            ("[ Esc Back ]", KeyCode::Esc, theme::BUTTON),
            (
                "[ o Open the page again ]",
                KeyCode::Char('o'),
                theme::BUTTON,
            ),
        ];
        if by_hand {
            let full = "[ h Full version by hand ]";
            buttons.push((full, KeyCode::Char('h'), theme::BUTTON));
        }
        hits.extend(render_buttons(frame, inner, 11, inner.x, &buttons));
        hits
    }
}
