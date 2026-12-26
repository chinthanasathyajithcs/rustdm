//! The Claude rows of the Settings screen (spec MCP1, 6.3): whether Claude
//! Desktop and Claude Code are set up to use this rdm, and the keys that set
//! them up, update a setup that points to an old rdm, or remove it.

use super::{put_line, Rows, INDENT, LABEL_WIDTH};
use crate::mcp::install::{AiApp, PlaceState};
use crate::tui::action::{Action, ClaudeOp};
use crate::tui::state::App;
use crate::tui::theme;
use ratatui::text::{Line, Span};
use ratatui::Frame;

/// One app's state over all its places: out of date wins, then set up.
pub(crate) fn claude_state(app: &App, which: AiApp) -> PlaceState {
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
        .or_else(|| find(|s| *s == PlaceState::NotSetUp))
        .or_else(|| find(|s| *s == PlaceState::NotInstalled))
        .unwrap_or(PlaceState::NotSetUp)
}

pub(super) fn claude_value(app: &App, which: AiApp) -> String {
    match claude_state(app, which) {
        PlaceState::NotSetUp => "Not set up".to_string(),
        PlaceState::SetUp => "Set up".to_string(),
        PlaceState::Stale { path } => format!("Out of date (points to {path})"),
        PlaceState::Unreadable { why } => format!("Can't read its settings ({why})"),
        PlaceState::NotInstalled => "Not on this computer".to_string(),
    }
}

/// rustdm is an extension of `which`, so it is removed in that app.
fn is_extension(app: &App, which: AiApp) -> bool {
    app.claude
        .iter()
        .any(|r| r.app == which && r.is_extension())
}

fn hint(state: &PlaceState, is_extension: bool) -> Option<&'static str> {
    Some(match state {
        PlaceState::SetUp if is_extension => "x Open Claude Desktop",
        PlaceState::Stale { .. } if is_extension => "u Update · x Open Claude Desktop",
        PlaceState::NotSetUp => "i Set up",
        PlaceState::SetUp => "x Remove",
        PlaceState::Stale { .. } => "u Update · x Remove",
        PlaceState::Unreadable { .. } => "i Try again",
        PlaceState::NotInstalled => return None,
    })
}

/// Under the selected Claude row: the keys that act on it.
pub(super) fn render_claude_notes(
    frame: &mut Frame,
    app: &App,
    which: AiApp,
    selected: bool,
    rows: &mut Rows,
) {
    let is_extension = is_extension(app, which);
    let Some(hint) = hint(&claude_state(app, which), is_extension) else {
        return;
    };
    if !selected {
        return;
    }
    let mut notes = vec![hint];
    if is_extension {
        notes.push("Remove rustdm there: Settings > Extensions");
    }
    for note in notes {
        let indent = Span::raw(" ".repeat((INDENT + LABEL_WIDTH) as usize));
        let note = Span::styled(note, theme::DIM);
        put_line(frame, rows, Line::from(vec![indent, note]));
    }
}

/// What a key does on a Claude row.
pub(super) fn claude_key(app: &App, which: AiApp, key: char) -> Option<Action> {
    let state = claude_state(app, which);
    let op = match (key, &state) {
        (_, PlaceState::NotInstalled) => return None,
        ('i', _) => ClaudeOp::SetUp,
        ('u', PlaceState::Stale { .. }) => ClaudeOp::SetUp,
        ('x', PlaceState::SetUp | PlaceState::Stale { .. }) => ClaudeOp::Remove,
        _ => return None,
    };
    Some(Action::Claude(which, op))
}
