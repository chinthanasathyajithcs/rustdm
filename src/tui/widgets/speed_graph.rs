//! The speed graph of the selected download.

use crate::ipc::protocol::DownloadSummary;
use crate::tui::format::format_speed;
use crate::tui::state::App;
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::symbols;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Sparkline};
use ratatui::Frame;

pub fn render_speed(frame: &mut Frame, app: &App, d: &DownloadSummary, area: Rect) {
    draw_speed(frame, app, d, area, graph_bars(cfg!(windows)));
}

/// The bar glyphs for the graph. The Windows console fonts (Consolas, Lucida
/// Console) lack most eighth blocks and draw them as "?", so Windows keeps to
/// the full and half blocks they have.
fn graph_bars(windows_console: bool) -> symbols::bar::Set<'static> {
    if windows_console {
        symbols::bar::THREE_LEVELS
    } else {
        symbols::bar::NINE_LEVELS
    }
}

fn draw_speed(
    frame: &mut Frame,
    app: &App,
    d: &DownloadSummary,
    area: Rect,
    bars: symbols::bar::Set<'static>,
) {
    if area.height < 2 {
        return;
    }
    let history: Vec<u64> = app
        .speed_history
        .get(&d.id)
        .map(|h| h.iter().copied().collect())
        .unwrap_or_default();
    let peak = history.iter().copied().max().unwrap_or(0);
    let [label, graph] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(
                "Speed  {} now · {} peak",
                format_speed(d.speed_bps),
                format_speed(peak)
            ),
            theme::MUTED,
        ))),
        label,
    );
    // Show the newest samples that fit, right-aligned like a scrolling chart.
    let start = history.len().saturating_sub(graph.width as usize);
    frame.render_widget(
        Sparkline::default()
            .data(&history[start..])
            .bar_set(bars)
            .style(theme::GRAPH),
        graph,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::test_support::sample_app;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// Every glyph the graph rows hold, drawn with `bars` from a varied history.
    fn graph_glyphs(bars: symbols::bar::Set<'static>) -> String {
        let mut app = sample_app();
        let d = app.downloads[0].clone();
        let history = (0..40u64).map(|i| (i * 37) % 100 * 1024).collect();
        app.speed_history.insert(d.id.clone(), history);
        let mut terminal = Terminal::new(TestBackend::new(40, 3)).unwrap();
        terminal
            .draw(|f| draw_speed(f, &app, &d, f.area(), bars))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (1..3)
            .flat_map(|y| (0..40).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn windows_graph_uses_only_glyphs_the_console_font_has() {
        let glyphs = graph_glyphs(graph_bars(true));
        assert!(glyphs.contains('█'), "the graph drew nothing: {glyphs:?}");
        let odd: Vec<char> = glyphs.chars().filter(|c| !" ▄█".contains(*c)).collect();
        assert!(odd.is_empty(), "glyphs Consolas lacks: {odd:?}");
    }

    #[test]
    fn other_systems_keep_the_finer_graph() {
        assert_eq!(graph_bars(false), symbols::bar::NINE_LEVELS);
    }
}
