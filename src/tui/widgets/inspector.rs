//! The inspector pane under the table: details of the selected download.

use crate::ipc::protocol::{
    AddedBy, ChecksumState, DownloadStatus, DownloadSummary, ScanState, TelemetryTick, UnpackState,
};
use crate::tui::console_text::shown;
use crate::tui::format::{format_eta, format_speed, format_speed_cap, status_span, step_text};
use crate::tui::state::App;
use crate::tui::theme;
use crate::tui::widgets::lanes::{lane_lines, render_lanes};
use crate::tui::widgets::segment_map::render_segment_map;
use crate::tui::widgets::speed_graph::render_speed;
use crate::tui::widgets::table::size_text;
use crate::when::local_text;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render_inspector(frame: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 {
        return;
    }
    let Some(d) = app.selected_summary() else {
        let block = Block::new().borders(Borders::ALL).title(" Details ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new("Select a download to see its segments, connections and speed.")
                .style(theme::MUTED),
            inner,
        );
        return;
    };

    let block = Block::new()
        .borders(Borders::ALL)
        .title(format!(" {} ", shown(&d.filename)))
        .title_style(theme::PANEL_TITLE)
        .border_style(theme::PANEL);
    // On the bottom border, where no long name can push it out.
    let block = if d.added_by == Some(AddedBy::Ai) {
        let app = d.ai_app.as_deref().map_or_else(
            || "AI".to_string(),
            crate::tui::screens::activity::badge_text,
        );
        block.title_bottom(Span::styled(format!(" Added by {app} "), theme::AI_BADGE))
    } else {
        block
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let tick = app.ticks.get(&d.id);
    let [info, map, lanes, speed] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Max(lane_lines(tick).max(2)),
        Constraint::Min(0),
    ])
    .areas(inner);

    render_info(frame, d, tick, app.stall_of(d), info);
    render_segment_map(frame, d, tick, map);
    render_lanes(frame, tick, lanes);
    render_speed(frame, app, d, speed);
}

/// Space between the status line's items.
const ITEM_GAP: &str = "   ";

fn render_info(
    frame: &mut Frame,
    d: &DownloadSummary,
    tick: Option<&TelemetryTick>,
    stall: Option<&str>,
    area: Rect,
) {
    let label = theme::MUTED;
    let first = status_line(d, tick, stall.is_some(), area.width as usize);
    let last = match (stall, &d.error_message, step_text(d)) {
        (Some(reason), _, _) => Line::from(vec![
            Span::styled("Waiting ", label),
            Span::styled(reason.to_string(), theme::STALLED),
        ]),
        (None, Some(err), _) => Line::from(vec![
            Span::styled("Error ", label),
            Span::styled(shown(err).into_owned(), theme::ERROR),
        ]),
        (None, None, Some(step)) => Line::from(vec![
            Span::styled("Now ", label),
            Span::styled(step, theme::WORKING),
        ]),
        (None, None, None) => Line::from(vec![
            Span::styled("Saved to ", label),
            Span::raw(shown(&d.destination.display().to_string()).into_owned()),
        ]),
    };
    let lines = vec![
        first,
        Line::from(vec![
            Span::styled("URL ", label),
            Span::raw(shown(&d.url).into_owned()),
        ]),
        last,
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

/// How the check against the download's SHA-256 went, in the problem red
/// when the file doesn't match.
fn checksum_span(checksum: ChecksumState, status: DownloadStatus) -> Span<'static> {
    match checksum {
        // A check stopped part way runs again when the download resumes.
        ChecksumState::Checking if status != DownloadStatus::Active => Span::raw("not checked yet"),
        ChecksumState::Checking => Span::styled("checking…", theme::WORKING),
        ChecksumState::Verified => Span::raw("verified"),
        ChecksumState::Mismatch => Span::styled("doesn't match", theme::ERROR),
    }
}

/// Longest an unpack or scan note gets before it is cut with "…".
const NOTE_WIDTH: usize = 48;

fn cut(text: String) -> String {
    if text.chars().count() <= NOTE_WIDTH {
        return text;
    }
    let mut short: String = text.chars().take(NOTE_WIDTH - 1).collect();
    short.push('…');
    short
}

fn unpack_span(state: &UnpackState) -> Span<'static> {
    match state {
        UnpackState::Running { percent: Some(p) } => {
            Span::styled(format!("unpacking {p}%"), theme::WORKING)
        }
        UnpackState::Running { percent: None } => Span::styled("unpacking…", theme::WORKING),
        UnpackState::Done { folder, files } => {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            Span::raw(cut(shown(&format!("{files} files in {name}")).into_owned()))
        }
        UnpackState::NeedsPassword => {
            Span::styled("needs a password: open it in 7-Zip", theme::ERROR)
        }
        UnpackState::Needs7Zip if cfg!(windows) => {
            Span::styled("needs 7-Zip (7-zip.org)", theme::ERROR)
        }
        UnpackState::Needs7Zip => Span::styled("needs 7-Zip (the 7zip package)", theme::ERROR),
        UnpackState::Failed { error } => Span::styled(cut(error.clone()), theme::ERROR),
    }
}

fn scan_span(state: &ScanState) -> Span<'static> {
    match state {
        ScanState::Running => Span::styled("scanning…", theme::WORKING),
        ScanState::Clean { scanner } => Span::raw(format!("nothing found ({scanner})")),
        ScanState::Threats { names, .. } => {
            Span::styled(cut(format!("FOUND {}", names.join(", "))), theme::ERROR)
        }
        ScanState::NoScanner { .. } => Span::styled("no scanner on this computer", theme::ERROR),
        ScanState::Failed { error } => Span::styled(cut(error.clone()), theme::ERROR),
    }
}

/// "Status active   Size …   Speed …   ETA …   Cap …   Connections …", most
/// useful first, leaving out whole items that don't fit in `width` columns.
fn status_line(
    d: &DownloadSummary,
    tick: Option<&TelemetryTick>,
    stalled: bool,
    width: usize,
) -> Line<'static> {
    let mut items: Vec<(&str, Span<'static>)> = vec![("Status", status_span(d.status, stalled))];
    if let Some(checksum) = d.checksum {
        items.push(("Checksum", checksum_span(checksum, d.status)));
    }
    if let Some(unpack) = &d.unpack {
        items.push(("Unpack", unpack_span(unpack)));
    } else if d.unpack_when_done {
        items.push(("Unpack", Span::raw("when it's finished")));
    }
    if let Some(scan) = &d.scan {
        items.push(("Virus scan", scan_span(scan)));
    }
    items.extend([
        ("Size", Span::raw(size_text(d))),
        ("Speed", Span::raw(format_speed(d.speed_bps))),
        ("ETA", Span::raw(format_eta(d.eta_secs))),
    ]);
    let schedule = d.schedule.unwrap_or_default();
    if d.max_bytes_per_sec > 0 {
        let cap = format_speed_cap(d.max_bytes_per_sec);
        let cap = match schedule.speed_until {
            Some(timed) => format!("{cap} until {}", local_text(timed.until)),
            None => cap,
        };
        items.push(("Cap", Span::raw(cap)));
    }
    if let Some(at) = schedule.start_at {
        items.push(("Starts", Span::raw(local_text(at))));
    }
    if let Some(at) = schedule.pause_at {
        items.push(("Pauses", Span::raw(local_text(at))));
    }
    if let Some(t) = tick {
        items.push(("Connections", Span::raw(t.active_connections.to_string())));
    }

    let mut spans = Vec::new();
    let mut used = 0;
    for (name, value) in items {
        let gap = if spans.is_empty() { "" } else { ITEM_GAP };
        let name = format!("{gap}{name} ");
        let needed = name.chars().count() + value.content.chars().count();
        if used + needed > width {
            continue;
        }
        used += needed;
        spans.push(Span::styled(name, theme::MUTED));
        spans.push(value);
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use crate::ipc::protocol as rustdm_checksum;
    use crate::tui::state::test_support::{sample_app, screen_text};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// The inspector's first line, drawn on a terminal `width` columns wide.
    fn status_line(width: u16) -> String {
        let mut app = sample_app();
        let mut capped = app.downloads[0].clone();
        capped.max_bytes_per_sec = 512 * 1024;
        app.set_downloads(vec![capped]);
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal
            .draw(|f| crate::tui::screens::render(f, &mut app))
            .unwrap();
        let text = screen_text(&terminal);
        text.lines()
            .find(|l| l.contains("Status "))
            .unwrap()
            .to_string()
    }

    fn details_with(checksum: Option<rustdm_checksum::ChecksumState>) -> String {
        details_of(rustdm_checksum::DownloadStatus::Active, checksum)
    }

    fn details_of(
        status: rustdm_checksum::DownloadStatus,
        checksum: Option<rustdm_checksum::ChecksumState>,
    ) -> String {
        let mut app = sample_app();
        let mut one = app.downloads[0].clone();
        one.status = status;
        one.checksum = checksum;
        app.set_downloads(vec![one]);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|f| crate::tui::screens::render(f, &mut app))
            .unwrap();
        screen_text(&terminal)
    }

    #[test]
    fn a_verified_download_says_so_in_the_details() {
        let text = details_with(Some(rustdm_checksum::ChecksumState::Verified));
        assert!(text.contains("Checksum verified"), "{text}");
    }

    #[test]
    fn a_file_that_does_not_match_says_so_in_the_details() {
        let text = details_with(Some(rustdm_checksum::ChecksumState::Mismatch));
        assert!(text.contains("Checksum doesn't match"), "{text}");
    }

    #[test]
    fn a_stopped_check_says_not_checked_yet() {
        let text = details_of(
            rustdm_checksum::DownloadStatus::Failed,
            Some(rustdm_checksum::ChecksumState::Checking),
        );
        assert!(text.contains("Checksum not checked yet"), "{text}");
    }

    #[test]
    fn a_download_without_a_checksum_shows_none() {
        assert!(!details_with(None).contains("Checksum"));
    }

    #[test]
    fn a_stalled_download_shows_why_in_the_details() {
        let mut app = sample_app();
        let reason = "no data for 42s: server busy (HTTP 503), retrying in 8s";
        app.ticks.get_mut("dl_1").unwrap().stall = Some(reason.to_string());
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|f| crate::tui::screens::render(f, &mut app))
            .unwrap();
        let text = screen_text(&terminal);
        assert!(text.contains(&format!("Waiting {reason}")), "{text}");
        assert!(text.contains("Status stalled"), "{text}");
    }

    #[test]
    fn the_details_say_when_claude_added_the_download() {
        use crate::ipc::protocol::AddedBy;
        for (added_by, shown) in [
            (Some(AddedBy::Ai), true),
            (Some(AddedBy::Browser), false),
            (None, false),
        ] {
            let mut app = sample_app();
            app.downloads[0].added_by = added_by;
            app.downloads[0].ai_app = Some("claude-code".into());
            // A name as long as they come must not push it out.
            app.downloads[0].filename = "x".repeat(200);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|f| crate::tui::screens::render(f, &mut app))
                .unwrap();
            let text = screen_text(&terminal);
            assert_eq!(text.contains("Added by Claude"), shown, "{text}");
        }
    }

    #[test]
    fn the_details_name_the_app_that_added_the_download() {
        use crate::ipc::protocol::AddedBy;
        for (ai_app, shown) in [
            (Some("codex-mcp-client"), "Added by Codex"),
            (None, "Added by AI"),
        ] {
            let mut app = sample_app();
            app.downloads[0].added_by = Some(AddedBy::Ai);
            app.downloads[0].ai_app = ai_app.map(str::to_string);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|f| crate::tui::screens::render(f, &mut app))
                .unwrap();
            let text = screen_text(&terminal);
            assert!(text.contains(shown), "{text}");
        }
    }

    #[test]
    fn the_status_line_drops_whole_items_that_do_not_fit() {
        let wide = status_line(140);
        assert!(wide.contains("Connections 2"), "{wide}");
        assert!(wide.contains("Cap 512.0 KiB/s"), "{wide}");

        let medium = status_line(100);
        assert!(medium.contains("Cap 512.0 KiB/s"), "{medium}");
        assert!(
            !medium.contains("Connec"),
            "the cap outranks connections: {medium}"
        );

        // At 80 the table has no ETA or SIZE column, so both must stay here.
        let narrow = status_line(80);
        assert!(narrow.contains("ETA 30s"), "{narrow}");
        assert!(narrow.contains("Size 40.0 MiB / 100.0 MiB"), "{narrow}");
        assert!(
            !narrow.contains("Connec"),
            "nothing is cut halfway: {narrow}"
        );
    }

    #[test]
    fn a_video_in_pieces_shows_its_pieces() {
        use crate::ipc::protocol::{PieceLane, PieceMap};
        let mut app = sample_app();
        let tick = app.ticks.get_mut("dl_1").unwrap();
        tick.lanes.clear();
        tick.active_connections = 2;
        tick.pieces = Some(PieceMap {
            total: 101,
            written: 6,
            waiting: vec![8],
            running: vec![
                PieceLane {
                    index: 6,
                    downloaded_bytes: 1024 * 1024,
                    total_bytes: Some(2 * 1024 * 1024),
                },
                PieceLane {
                    index: 7,
                    downloaded_bytes: 512 * 1024,
                    total_bytes: None,
                },
            ],
        });
        let mut terminal = Terminal::new(TestBackend::new(120, 34)).unwrap();
        terminal
            .draw(|f| crate::tui::screens::render(f, &mut app))
            .unwrap();
        let text = screen_text(&terminal);

        assert!(
            text.contains("Pieces  █ done  ▌ downloading  ░ missing"),
            "{text}"
        );
        assert!(text.contains("Downloading 2 pieces at once"), "{text}");
        let six = text.lines().find(|l| l.contains("piece 7 ")).unwrap();
        assert!(
            six.contains("50%") && six.contains("1.0 MiB of 2.0 MiB"),
            "{six}"
        );
        let seven = text.lines().find(|l| l.contains("piece 8 ")).unwrap();
        assert!(
            seven.contains("512.0 KiB") && !seven.contains(" of "),
            "{seven}"
        );
    }
}
