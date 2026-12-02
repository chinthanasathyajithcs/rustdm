//! The Claude rows of the Settings screen (spec MCP1, 6.3): whether Claude
//! Desktop and Claude Code are set up to use this rdm, and the keys that set
//! them up, update a setup that points to an old rdm, or remove it.

use super::{put_line, INDENT, LABEL_WIDTH};
use crate::mcp::install::{ClaudeApp, PlaceState};
use crate::tui::action::{Action, ClaudeOp};
use crate::tui::state::App;
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::Frame;

/// One app's state over all its places: out of date wins, then set up.
pub(super) fn claude_state(app: &App, which: ClaudeApp) -> PlaceState {
    let states: Vec<&PlaceState> = app
        .claude
        .iter()
        .filter(|r| r.app == which)
        .map(|r| &r.state)
        .collect();
    let find =
        |want: fn(&PlaceState) -> bool| states.iter().find(|s| want(s)).map(|s| (*s).clone());
    find(|s| matches!(s, PlaceState::Stale { .. }))
        .or_else(|| find(|s| *s == PlaceState::SetUp))
        .or_else(|| find(|s| matches!(s, PlaceState::Unreadable { .. })))
        .unwrap_or(PlaceState::NotSetUp)
}

pub(super) fn claude_value(app: &App, which: ClaudeApp) -> String {
    match claude_state(app, which) {
        PlaceState::NotSetUp => "Not set up".to_string(),
        PlaceState::SetUp => "Set up".to_string(),
        PlaceState::Stale { path } => format!("Out of date (points to {path})"),
        PlaceState::Unreadable { why } => format!("Can't read its settings ({why})"),
    }
}

fn hint(state: &PlaceState) -> &'static str {
    match state {
        PlaceState::NotSetUp => "i Set up",
        PlaceState::SetUp => "x Remove",
        PlaceState::Stale { .. } => "u Update · x Remove",
        PlaceState::Unreadable { .. } => "i Try again",
    }
}

/// Under the selected Claude row: the keys that act on it.
pub(super) fn render_claude_notes(
    frame: &mut Frame,
    app: &App,
    which: ClaudeApp,
    selected: bool,
    inner: Rect,
    y: &mut u16,
) {
    if selected {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let keys = Span::styled(hint(&claude_state(app, which)), theme::DIM);
        put_line(frame, inner, y, Line::from(vec![indent, keys]));
    }
}

/// What a key does on a Claude row.
pub(super) fn claude_key(app: &App, which: ClaudeApp, key: char) -> Option<Action> {
    let state = claude_state(app, which);
    let op = match (key, &state) {
        ('i', _) => ClaudeOp::SetUp,
        ('u', PlaceState::Stale { .. }) => ClaudeOp::SetUp,
        ('x', PlaceState::SetUp | PlaceState::Stale { .. }) => ClaudeOp::Remove,
        _ => return None,
    };
    Some(Action::Claude(which, op))
}
