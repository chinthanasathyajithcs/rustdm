//! What a check of one browser's connection found, with what to do about it.
//! When the extension was last heard is live: a click in the browser shows.

use super::*;

/// Rows of the box besides the findings, which take two each.
const OTHER_ROWS: u16 = 8;

impl ConnectDialog {
    /// Whether the extension was ever heard from `browser`.
    fn heard(&self, browser: Browser) -> Finding {
        let row = self.rows.iter().find(|r| r.browser == browser);
        match row.and_then(|r| Some((r, r.last_seen?))) {
            Some((row, at)) => Finding {
                ok: true,
                text: format!(
                    "The extension {} was last active {}",
                    if row.bundled {
                        "that comes with rustdm"
                    } else {
                        "from the store"
                    },
                    age_text(Some(at), self.now)
                ),
                advice: Some(format!(
                    "Click the rustdm button in {} now: this should say just now.",
                    browser.name()
                )),
            },
            None => Finding {
                ok: false,
                text: format!("rustdm never heard from an extension in {}", browser.name()),
                advice: Some("Press Enter to add it.".to_string()),
            },
        }
    }

    pub(super) fn render_check(
        &self,
        frame: &mut Frame,
        area: Rect,
        browser: Browser,
        findings: &[Finding],
    ) -> Vec<(Rect, DialogTarget)> {
        let name = browser.name();
        let heard = self.heard(browser);
        let never_heard = !heard.ok;
        let all: Vec<&Finding> = findings.iter().chain([&heard]).collect();
        let height = all.len() as u16 * 2 + OTHER_ROWS;
        let title = format!("Check {name}");
        let inner = draw_box(frame, dialog_area(area, WIDTH, height), &title);

        let mut line = 1;
        for finding in all {
            let (mark, style) = if finding.ok {
                ("✓", theme::SUCCESS)
            } else {
                ("✗", theme::ERROR)
            };
            let text = shown(&finding.text).into_owned();
            let parts = vec![Span::styled(format!("{mark}  "), style), Span::raw(text)];
            put(frame, inner, line, Line::from(parts));
            if let Some(advice) = &finding.advice {
                put_under(frame, inner, line + 1, advice, theme::MUTED);
            }
            line += 2;
        }
        let still = "Downloads still stay in the browser? Press Allow on all sites in that panel.";
        put(frame, inner, line + 1, Line::styled(still, theme::MUTED));

        let connect = format!("[ Enter Connect {name} ]");
        let mut buttons = Vec::new();
        if never_heard {
            buttons.push((connect.as_str(), KeyCode::Enter, theme::BUTTON_ADD));
        }
        buttons.push(("[ c Check again ]", KeyCode::Char('c'), theme::BUTTON));
        buttons.push(("[ Esc Back ]", KeyCode::Esc, theme::BUTTON));
        render_buttons(frame, inner, line + 3, inner.x, &buttons)
    }
}
