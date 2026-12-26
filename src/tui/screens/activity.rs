//! The AI activity section at the top of the Logs screen (spec MCP2b, 7.3):
//! one row per thing an AI app did, file name first, the app as a badge at
//! the right edge.

use crate::ipc::protocol::{ActivityAction, ActivityEntry, WaitReason};
use crate::tui::console_text::shown;
use crate::tui::format::format_bytes;
use crate::tui::state::App;
use crate::tui::theme;
use crate::when::when_text;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use ratatui::layout::{Alignment, Constraint, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use ratatui::Frame;
use std::time::{SystemTime, UNIX_EPOCH};

/// Most rows the section takes; the rest scroll.
pub const ACTIVITY_ROWS: usize = 10;
/// Characters of an app's name the badge keeps.
const BADGE_CHARS: usize = 12;
/// Below these inner widths the size, then the time, are left out.
const WIDTH_FOR_SIZE: u16 = 70;
const WIDTH_FOR_TIME: u16 = 50;
const SIZE_WIDTH: u16 = 9;
const TIME_WIDTH: u16 = 6;
const BADGE_WIDTH: u16 = BADGE_CHARS as u16 + 2;

/// The words for an action, and the reason shown dimmed after them.
pub fn action_text(action: &ActivityAction, app: Option<&str>) -> (String, Option<String>) {
    let (word, reason) = match action {
        ActivityAction::Added => ("added", None),
        ActivityAction::Waiting { reason } => ("waiting", Some(short_reason(reason))),
        ActivityAction::Refused { reason } => ("refused", Some(reason.clone())),
        ActivityAction::Allowed if app.is_some() => ("allowed", None),
        ActivityAction::Allowed => ("allowed by you", None),
        ActivityAction::Paused => ("paused", None),
        ActivityAction::Resumed => ("resumed", None),
        ActivityAction::Cancelled => ("cancelled", None),
        ActivityAction::Unpacked => ("unpacked", None),
        ActivityAction::Scanned => ("virus scan", None),
        ActivityAction::Scheduled { start_at, pause_at } => {
            ("scheduled", Some(schedule_reason(*start_at, *pause_at)))
        }
        ActivityAction::SpeedCap {
            bytes_per_sec,
            for_secs,
        } => ("speed cap", Some(cap_reason(*bytes_per_sec, *for_secs))),
        ActivityAction::MovedFirst => ("moved first", None),
        ActivityAction::NewLink { host, waiting } => {
            let reason = match waiting {
                true => format!("{host} · waiting"),
                false => host.clone(),
            };
            ("new link", Some(reason))
        }
    };
    (word.to_string(), reason)
}

/// "starts 23:30 · pauses 06:00", or "cleared".
fn schedule_reason(start_at: Option<u64>, pause_at: Option<u64>) -> String {
    let (now, tz) = (crate::when::now_unix(), crate::when::local_zone());
    let parts: Vec<String> = [("starts", start_at), ("pauses", pause_at)]
        .into_iter()
        .filter_map(|(word, at)| at.map(|at| format!("{word} {}", when_text(at, now, &tz))))
        .collect();
    match parts.is_empty() {
        true => "cleared".to_string(),
        false => parts.join(" · "),
    }
}

/// "1.0 MiB/s · 1 hour", or "no cap".
fn cap_reason(bytes_per_sec: u64, for_secs: Option<u64>) -> String {
    let cap = match bytes_per_sec {
        0 => "no cap".to_string(),
        bps => crate::tui::format::format_speed_cap(bps),
    };
    match for_secs {
        Some(secs) => format!("{cap} · {}", crate::when::span_text(secs)),
        None => cap,
    }
}

fn short_reason(reason: &WaitReason) -> String {
    match reason {
        WaitReason::OutsideFolder { .. } => "outside folder".to_string(),
        WaitReason::LocalNetwork { .. } => "home network".to_string(),
        WaitReason::AskMe => "you asked to approve".to_string(),
        WaitReason::NewLink { host } => format!("new link · {host}"),
        WaitReason::ChooseFolder => "pick a folder".to_string(),
    }
}

/// "14:02" on the same day as `now_ms` in `tz`, "10 Dec" before it.
pub fn time_text(at_ms: u64, now_ms: u64, tz: &TimeZone) -> String {
    let zoned = |ms: u64| {
        i64::try_from(ms)
            .ok()
            .and_then(|ms| Timestamp::from_millisecond(ms).ok())
            .map(|t| t.to_zoned_datetime(tz.clone()))
    };
    let (Some(at), Some(now)) = (zoned(at_ms), zoned(now_ms)) else {
        return String::new();
    };
    match at.date() == now.date() {
        true => at.strftime("%H:%M").to_string(),
        false => at.strftime("%-d %b").to_string(),
    }
}

pub fn badge_text(app: &str) -> String {
    match known_app(app) {
        Some(name) => name.to_string(),
        None => app.chars().take(BADGE_CHARS).collect(),
    }
}

/// The apps rustdm knows by name, as each one calls itself first.
const KNOWN_APPS: [(&str, &str); 5] = [
    ("claude", "Claude"),
    ("codex", "Codex"),
    ("cursor", "Cursor"),
    ("antigravity", "Antigravity"),
    ("gemini", "Gemini"),
];

/// "Claude" for Claude Code ("claude-code") and Claude Desktop ("claude-ai"),
/// "Codex" for "codex-mcp-client", and the like.
fn known_app(app: &str) -> Option<&'static str> {
    let name = app.to_lowercase();
    KNOWN_APPS.iter().find_map(|(start, shown)| {
        let rest = name.strip_prefix(start)?;
        (rest.is_empty() || rest.starts_with(['-', ' ', '_'])).then_some(*shown)
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The computer's time zone; UTC (shown with a "Z") when it can't be found.
fn local_zone() -> (TimeZone, &'static str) {
    match TimeZone::try_system() {
        Ok(tz) => (tz, ""),
        Err(_) => (TimeZone::UTC, "Z"),
    }
}

/// Rows the section needs for `app`'s entries, borders included.
pub fn activity_height(app: &App) -> u16 {
    let rows = app.activity.as_ref().map_or(0, Vec::len);
    rows.clamp(1, ACTIVITY_ROWS) as u16 + 2
}

pub fn render_activity(frame: &mut Frame, app: &mut App, area: Rect, focused: bool) {
    let title_style = if focused {
        theme::CURRENT
    } else {
        theme::MUTED
    };
    let block = Block::new()
        .borders(Borders::ALL)
        .title(Span::styled(" AI activity ", title_style));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.logs.activity_page = inner.height as usize;
    let entries = match (&app.activity, app.connected) {
        (_, false) => return message(frame, inner, "rustdm isn't running."),
        (None, true) => return,
        (Some(e), true) if e.is_empty() => return message(frame, inner, "No AI activity yet."),
        (Some(e), true) => e,
    };
    let max = entries.len().saturating_sub(inner.height as usize);
    app.logs.activity_scroll = app.logs.activity_scroll.min(max);
    let (tz, zone_mark) = local_zone();
    let now = now_ms();
    let show_size = inner.width >= WIDTH_FOR_SIZE;
    let show_time = inner.width >= WIDTH_FOR_TIME;
    let rows: Vec<Row> = entries
        .iter()
        .skip(app.logs.activity_scroll)
        .map(|e| {
            let time = format!("{}{zone_mark}", time_text(e.at_ms, now, &tz));
            row(e, show_size, show_time.then_some(time))
        })
        .collect();
    let mut widths = vec![Constraint::Fill(1)];
    if show_size {
        widths.push(Constraint::Length(SIZE_WIDTH));
    }
    widths.push(Constraint::Fill(1));
    if show_time {
        widths.push(Constraint::Length(TIME_WIDTH));
    }
    widths.push(Constraint::Length(BADGE_WIDTH));
    frame.render_widget(Table::new(rows, widths), inner);
}

fn message(frame: &mut Frame, area: Rect, text: &str) {
    frame.render_widget(Paragraph::new(text).style(theme::MUTED), area);
}

fn row(e: &ActivityEntry, show_size: bool, time: Option<String>) -> Row<'static> {
    let (word, reason) = action_text(&e.action, e.app.as_deref());
    let mut action = vec![Span::raw(word)];
    if let Some(reason) = reason {
        action.push(Span::styled(format!(" · {reason}"), theme::DIM));
    }
    let mut cells = vec![Cell::from(shown(&e.name).into_owned())];
    if show_size {
        let size = e.size_bytes.map(format_bytes).unwrap_or_default();
        cells.push(Cell::from(Line::from(size).alignment(Alignment::Right)));
    }
    cells.push(Cell::from(Line::from(action)));
    if let Some(time) = time {
        cells.push(Cell::from(Span::styled(time, theme::MUTED)));
    }
    let badge = match &e.app {
        Some(app) => Line::from(Span::styled(
            format!(" {} ", badge_text(app)),
            theme::AI_BADGE,
        )),
        None => Line::default(),
    };
    cells.push(Cell::from(badge.alignment(Alignment::Right)));
    Row::new(cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{ActivityAction, ActivityEntry, WaitReason};
    use crate::tui::screens;
    use crate::tui::state::test_support::screen_text;
    use crate::tui::state::{App, Screen};
    use jiff::tz::TimeZone;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 2026-12-11 14:02 UTC, in milliseconds.
    const AT: u64 = 1796997720000;
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    #[test]
    fn every_action_has_its_words() {
        let host = || "m.example".to_string();
        let cases = [
            (ActivityAction::Added, Some("Claude"), ("added", None)),
            (
                ActivityAction::Waiting {
                    reason: WaitReason::AskMe,
                },
                Some("Claude"),
                ("waiting", Some("you asked to approve")),
            ),
            (
                ActivityAction::Waiting {
                    reason: WaitReason::OutsideFolder {
                        folder: "/x".into(),
                    },
                },
                Some("Claude"),
                ("waiting", Some("outside folder")),
            ),
            (
                ActivityAction::Waiting {
                    reason: WaitReason::LocalNetwork { host: host() },
                },
                Some("Claude"),
                ("waiting", Some("home network")),
            ),
            (
                ActivityAction::Waiting {
                    reason: WaitReason::NewLink { host: host() },
                },
                Some("Claude"),
                ("waiting", Some("new link · m.example")),
            ),
            (
                ActivityAction::Refused {
                    reason: "sign-in link".into(),
                },
                Some("Claude"),
                ("refused", Some("sign-in link")),
            ),
            (ActivityAction::Allowed, Some("Claude"), ("allowed", None)),
            (ActivityAction::Allowed, None, ("allowed by you", None)),
            (ActivityAction::Paused, Some("Codex"), ("paused", None)),
            (ActivityAction::Resumed, Some("Codex"), ("resumed", None)),
            (
                ActivityAction::Cancelled,
                Some("Codex"),
                ("cancelled", None),
            ),
            (
                ActivityAction::NewLink {
                    host: host(),
                    waiting: false,
                },
                Some("Claude"),
                ("new link", Some("m.example")),
            ),
            (
                ActivityAction::NewLink {
                    host: host(),
                    waiting: true,
                },
                Some("Claude"),
                ("new link", Some("m.example · waiting")),
            ),
        ];
        for (action, app, (word, reason)) in cases {
            let got = action_text(&action, app);
            assert_eq!(
                got,
                (word.to_string(), reason.map(str::to_string)),
                "{action:?}"
            );
        }
    }

    #[test]
    fn today_shows_the_clock_and_earlier_days_the_date() {
        let utc = TimeZone::UTC;
        assert_eq!(time_text(AT, AT + 60_000, &utc), "14:02");
        assert_eq!(time_text(AT, AT + DAY_MS, &utc), "11 Dec");
    }

    #[test]
    fn the_badge_keeps_12_characters() {
        assert_eq!(badge_text("A very long app name"), "A very long ");
        assert_eq!(badge_text("Claude"), "Claude");
    }

    #[test]
    fn known_apps_show_their_own_names() {
        assert_eq!(badge_text("claude-code"), "Claude");
        assert_eq!(badge_text("codex-mcp-client"), "Codex");
        assert_eq!(badge_text("cursor-vscode"), "Cursor");
        assert_eq!(badge_text("antigravity"), "Antigravity");
        assert_eq!(badge_text("cursorish"), "cursorish", "only the whole word");
    }

    fn entry(name: &str, app: Option<&str>, action: ActivityAction) -> ActivityEntry {
        ActivityEntry {
            at_ms: AT,
            app: app.map(str::to_string),
            action,
            download_id: Some("dl_1".into()),
            name: name.to_string(),
            size_bytes: Some(1024 * 1024),
        }
    }

    fn draw(app: &mut App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal.draw(|f| screens::render(f, app)).unwrap();
        screen_text(&terminal)
    }

    fn logs_with(entries: Vec<ActivityEntry>) -> App {
        App {
            connected: true,
            screen: Screen::Logs,
            activity: Some(entries),
            ..App::default()
        }
    }

    fn row<'a>(text: &'a str, name: &str) -> &'a str {
        text.lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("no {name} row in {text}"))
    }

    #[test]
    fn a_row_reads_name_size_action_time_then_the_badge() {
        let mut app = logs_with(vec![
            entry("ubuntu.iso", Some("Claude"), ActivityAction::Added),
            entry("report.pdf", None, ActivityAction::Allowed),
        ]);
        let text = draw(&mut app, 100);
        let ai = row(&text, "ubuntu.iso");
        let order = ["ubuntu.iso", "1.0 MiB", "added", "Claude"];
        let at: Vec<usize> = order.iter().map(|w| ai.find(w).unwrap()).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{ai}");
        assert!(
            ai.trim_end()
                .trim_end_matches('│')
                .trim_end()
                .ends_with("Claude"),
            "{ai}"
        );
        let yours = row(&text, "report.pdf");
        assert!(yours.contains("allowed by you"), "{yours}");
        assert!(!yours.contains("Claude"), "{yours}");
    }

    #[test]
    fn narrow_windows_drop_the_size_then_the_time() {
        let entries = vec![entry("a.iso", Some("Claude"), ActivityAction::Added)];
        let mut app = logs_with(entries.clone());
        let mid = draw(&mut app, 60);
        let r = row(&mid, "a.iso");
        assert!(!r.contains("MiB"), "{r}");
        assert!(r.contains(':') || r.contains("Dec"), "the time stays: {r}");
        let mut app = logs_with(entries);
        let narrow = draw(&mut app, 40);
        let r = row(&narrow, "a.iso");
        assert!(r.contains("added") && r.contains("Claude"), "{r}");
        assert!(!r.contains(':') && !r.contains("Dec"), "{r}");
    }

    #[test]
    fn empty_and_daemon_down_say_so() {
        let mut app = logs_with(Vec::new());
        assert!(draw(&mut app, 100).contains("No AI activity yet."));
        let mut app = App {
            connected: false,
            screen: Screen::Logs,
            ..App::default()
        };
        assert!(draw(&mut app, 100).contains("rustdm isn't running."));
    }

    #[test]
    fn claude_apps_show_as_claude() {
        assert_eq!(badge_text("claude-code"), "Claude");
        assert_eq!(badge_text("claude-ai"), "Claude");
        assert_eq!(badge_text("Claude Desktop"), "Claude");
        assert_eq!(badge_text("codex"), "Codex");
        assert_eq!(badge_text("claudette-helper"), "claudette-he");
    }
}
