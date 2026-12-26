use super::*;
use crate::browsers::Browser;
use crate::mcp::install::PlaceReport;
use crate::tui::action::{Action, BrowserRequest};
use crate::tui::browsers::BrowserRow;
use crate::tui::screens::{handle_event, render};
use crate::tui::state::test_support::screen_text;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use std::path::{Path, PathBuf};

fn report(dir: &Path, app: AiApp, state: PlaceState) -> PlaceReport {
    let file = dir.join(app.name());
    std::fs::write(&file, "").unwrap();
    PlaceReport {
        app,
        file: Some(file),
        state,
    }
}

/// A first start on a computer with Chrome, Edge, Codex and Cursor.
fn started(dir: &Path) -> App {
    let row = |browser| BrowserRow {
        browser,
        program: PathBuf::from("browser"),
        last_seen: None,
        bundled: false,
    };
    let mut app = App {
        browsers: vec![row(Browser::Chrome), row(Browser::Edge)],
        claude: vec![
            report(dir, AiApp::Codex, PlaceState::NotSetUp),
            report(dir, AiApp::Cursor, PlaceState::NotSetUp),
        ],
        ..App::with_prefs(&dir.join("p.json"))
    };
    app.offer_welcome();
    app
}

fn press(app: &mut App, code: KeyCode) -> Option<Action> {
    handle_event(app, &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn draw(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render(f, app)).unwrap();
    screen_text(&terminal)
}

fn shows_guide(app: &App) -> bool {
    matches!(app.dialogs.as_slice(), [Dialog::Guide(_)])
}

fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part:?} in\n{text}");
    }
}

#[test]
fn the_first_start_shows_what_can_be_connected_over_the_whole_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    let text = draw(&mut app, 120, 30);
    has(
        &text,
        &[
            "Welcome to rustdm. Choose what to connect it to:",
            "[x] Chrome",
            "[ ] Edge",
            "[x] Codex",
            "[x] Cursor",
            "You can change all of this at any time in Settings (s).",
            "[ Enter Connect ]",
            "[ Esc Not now ]",
        ],
    );
    assert!(!text.contains("Claude Desktop"), "not on this computer");
    assert!(!text.contains("Downloads ·"), "nothing else shows:\n{text}");
}

#[test]
fn a_small_window_still_shows_every_choice_and_the_buttons() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    let text = draw(&mut app, 80, 20);
    has(
        &text,
        &["Chrome", "Edge", "Codex", "Cursor", "Settings (s)"],
    );
    has(&text, &["[ Enter Connect ]", "[ Esc Not now ]"]);
    draw(&mut app, 10, 3);
    draw(&mut app, 1, 1);
}

#[test]
fn ai_apps_are_set_up_first_and_then_the_browsers_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Some(Action::ConnectApps(vec![AiApp::Codex, AiApp::Cursor]))
    );
    assert_eq!(press(&mut app, KeyCode::Enter), None, "still working");
    has(&draw(&mut app, 120, 30), &["Connecting…"]);

    app.claude[0].state = PlaceState::SetUp;
    app.app_connected(AiApp::Codex, "Codex: set up. Restart Codex to load it.");
    app.app_connected(AiApp::Cursor, "Cursor: mcp.json could not be read (no).");
    let text = draw(&mut app, 120, 30);
    has(
        &text,
        &[
            "● Connected · restart it if it is open",
            "One step left:",
            "mcp.json could not be read (no).",
            "Next: add the extension",
            "[ Enter Continue with Chrome ]",
        ],
    );
    assert!(!text.contains("Cursor: mcp"), "{text}");

    let open = |browser| Some(Action::Browser(BrowserRequest::Open(browser)));
    assert_eq!(press(&mut app, KeyCode::Enter), open(Browser::Chrome));
    app.browsers[0].last_seen = Some(1);
    app.update_welcome();
    has(
        &draw(&mut app, 120, 30),
        &["● Connected", "Continue with Edge"],
    );
    assert_eq!(press(&mut app, KeyCode::Enter), open(Browser::Edge));
    has(&draw(&mut app, 120, 30), &["[ Enter Open rustdm ]"]);
    assert_eq!(press(&mut app, KeyCode::Enter), None);
    assert!(shows_guide(&app), "the guide comes next");
    assert!(!app.browsers_not_offered, "Edge isn't connected yet");
}

#[test]
fn not_now_is_remembered_for_the_browsers_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    assert_eq!(press(&mut app, KeyCode::Esc), None);
    assert!(shows_guide(&app), "the guide comes next");

    let mut again = started(dir.path());
    again.offer_browsers(1);
    assert!(again.dialogs.is_empty());
}

#[test]
fn closing_the_program_while_connecting_does_not_bring_the_page_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    press(&mut app, KeyCode::Enter);
    app.welcome_answered();
    let mut again = started(dir.path());
    assert!(again.dialogs.is_empty());
    again.offer_browsers(1);
    assert!(!again.dialogs.is_empty(), "Chrome is still to be connected");
}

#[test]
fn what_is_connected_already_is_shown_and_not_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    app.dialogs.clear();
    app.browsers[0].last_seen = Some(1);
    for report in &mut app.claude {
        report.state = PlaceState::SetUp;
    }
    app.offer_welcome();
    let text = draw(&mut app, 120, 30);
    has(&text, &["● Connected", "[ ] Edge", "[ Enter Open rustdm ]"]);
    assert!(!text.contains("[x]"), "{text}");
    assert_eq!(press(&mut app, KeyCode::Enter), None);
    assert!(shows_guide(&app), "the guide comes next");
}

#[test]
fn a_click_ticks_a_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    let text = draw(&mut app, 120, 30);
    let row = text.lines().position(|l| l.contains("[ ] Edge")).unwrap();
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 40,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(handle_event(&mut app, &click), None);
    has(&draw(&mut app, 120, 30), &["[x] Edge"]);
}

#[test]
fn the_guide_follows_the_welcome_page_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(dir.path());
    app.offer_guide();
    assert_eq!(app.dialogs.len(), 1, "the welcome page comes first");
    press(&mut app, KeyCode::Esc);
    assert!(shows_guide(&app));

    // Closed with the window's own X: it is there again the next time.
    let mut again = started(dir.path());
    again.offer_guide();
    assert!(shows_guide(&again));
    press(&mut again, KeyCode::Esc);
    assert!(again.dialogs.is_empty());

    let mut third = started(dir.path());
    third.offer_guide();
    assert!(third.dialogs.is_empty());
}
