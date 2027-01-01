//! Tests of the "Update available" window.

use super::*;
use crate::tui::dialogs::Dialog;
use crate::tui::screens::{handle_event, render};
use crate::tui::state::test_support::screen_text;
use crate::tui::state::App;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::Path;

fn release(version: &str) -> Release {
    Release {
        version: version.to_string(),
        notes: "## What's new\n\n- Faster downloads\n* Small fixes\n".to_string(),
    }
}

/// A dashboard of a copy made by the setup that has just started, with
/// `version` out.
fn started(prefs: &Path, version: &str) -> App {
    let mut app = App {
        newer_rustdm: Some(release(version)),
        update_kind: Some(Kind::Setup),
        ..App::with_prefs(prefs)
    };
    app.offer_update();
    app
}

fn press(app: &mut App, code: KeyCode) -> Option<Action> {
    handle_event(app, &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn draw(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| render(f, app)).unwrap();
    screen_text(&terminal)
}

fn install(version: &str) -> Option<Action> {
    Some(Action::InstallUpdate {
        kind: Kind::Setup,
        version: version.to_string(),
    })
}

#[test]
fn a_newer_version_is_offered_with_what_is_new() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(&dir.path().join("p.json"), "9.0.0");
    let text = draw(&mut app);
    for part in [
        "Update available",
        &format!("rustdm 9.0.0 is out. You have {}.", crate::VERSION),
        "What's new",
        "Faster downloads",
        "Small fixes",
        HOW[0],
        HOW[1],
        UPDATE,
        PAGE,
        "[ Esc Later ]",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    assert!(!text.contains("##"), "{text}");
    assert_eq!(
        press(&mut app, KeyCode::Char('o')),
        Some(Action::OpenPage(release("9.0.0").page()))
    );
    assert_eq!(press(&mut app, KeyCode::Char('o')), None, "only once");
}

#[test]
fn update_now_shows_how_the_download_goes_and_can_be_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(&dir.path().join("p.json"), "9.0.0");
    assert_eq!(press(&mut app, KeyCode::Enter), install("9.0.0"));
    assert!(draw(&mut app).contains("Downloading rustdm 9.0.0"));
    assert_eq!(press(&mut app, KeyCode::Enter), None, "only once");

    app.set_update_step(Step::Downloading {
        done: 3 * 1024 * 1024,
        total: Some(6 * 1024 * 1024),
    });
    let text = draw(&mut app);
    assert!(text.contains("50%   3.0 MiB of 6.0 MiB"), "{text}");
    assert!(text.contains("[ Esc Cancel ]"), "{text}");
    assert_eq!(press(&mut app, KeyCode::Esc), Some(Action::StopUpdate));
}

#[test]
fn while_it_is_installed_no_key_gets_in_the_way() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(&dir.path().join("p.json"), "9.0.0");
    press(&mut app, KeyCode::Enter);
    app.set_update_step(Step::Installing);
    let text = draw(&mut app);
    assert!(text.contains("Installing rustdm 9.0.0"), "{text}");
    assert!(text.contains("If Windows asks for permission"), "{text}");
    for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
        assert_eq!(press(&mut app, code), None, "{code}");
    }
    assert!(draw(&mut app).contains("Installing rustdm 9.0.0"));
}

#[test]
fn a_failed_update_says_why_and_can_be_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = started(&dir.path().join("p.json"), "9.0.0");
    press(&mut app, KeyCode::Enter);
    let why = "the setup stopped (code 5). If Windows asks for permission, choose Yes";
    app.set_update_step(Step::Failed(why.to_string()));
    let text = draw(&mut app);
    assert!(text.contains("The setup stopped (code 5)."), "{text}");
    assert!(text.contains("choose Yes"), "on a second line: {text}");
    assert!(text.contains(UPDATE), "{text}");
    assert_eq!(press(&mut app, KeyCode::Enter), install("9.0.0"));
    assert!(!draw(&mut app).contains("code 5"), "the old error is gone");
}

#[test]
fn a_copy_made_by_hand_gets_the_download_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App {
        newer_rustdm: Some(release("9.0.0")),
        ..App::with_prefs(&dir.path().join("p.json"))
    };
    app.offer_update();
    let text = draw(&mut app);
    assert!(text.contains(OPEN), "{text}");
    assert!(text.contains(HOW_BY_HAND[0]), "{text}");
    assert!(!text.contains("Update now"), "{text}");
    let page = Some(Action::OpenPage(release("9.0.0").page()));
    assert_eq!(press(&mut app, KeyCode::Enter), page);
    assert_eq!(press(&mut app, KeyCode::Enter), None, "only once");

    app.apply_outcome(Err(ActionError {
        message: "Couldn't open the page: no".to_string(),
        ..Default::default()
    }));
    assert!(draw(&mut app).contains("Couldn't open the page: no"));
    assert_eq!(press(&mut app, KeyCode::Enter), page, "tried again");
}

#[test]
fn later_is_remembered_for_this_version_only() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path().join("p.json");
    let mut app = started(&prefs, "9.0.0");
    assert_eq!(press(&mut app, KeyCode::Esc), None);
    assert!(app.dialogs.is_empty());

    let mut again = started(&prefs, "9.0.0");
    assert!(again.dialogs.is_empty(), "asked before");
    again.show_update();
    assert!(!again.dialogs.is_empty(), "the button still opens it");
    assert!(matches!(
        started(&prefs, "9.1.0").dialogs.last(),
        Some(Dialog::Update(_))
    ));
}

#[test]
fn with_nothing_newer_there_is_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::with_prefs(&dir.path().join("p.json"));
    app.offer_update();
    app.show_update();
    assert!(app.dialogs.is_empty());
}

#[test]
fn long_notes_are_cut() {
    let notes = "- one line of the notes\n".repeat(40);
    assert_eq!(note_lines(&notes, 60).len(), NOTE_LINES);
    assert!(note_lines("", 60).is_empty());
    assert_eq!(
        note_lines("downloads continue faster", 18),
        ["downloads continue", "faster"]
    );
    assert_eq!(wrap_words("in /home/me/a", 6), ["in", "/home/", "me/a"]);
}

#[test]
fn no_line_of_the_window_is_cut() {
    let mut window = UpdateDialog::new(&release("10.20.30-beta.10"), Some(Kind::Setup));
    let widest = |window: &UpdateDialog| {
        let (lines, _) = match &window.step {
            None => window.offer(),
            Some(Step::Downloading { done, total }) => window.downloading(*done, *total),
            Some(_) => window.installing(),
        };
        lines.iter().map(Line::width).max().unwrap()
    };
    let room = usize::from(WIDTH) - 2;
    window.set_error(&ActionError {
        message: "a folder with a long name ".repeat(9),
        ..Default::default()
    });
    assert!(widest(&window) <= room);
    window.set_step(Step::Downloading {
        done: 200 * 1024 * 1024,
        total: Some(256 * 1024 * 1024),
    });
    assert!(widest(&window) <= room, "{}", widest(&window));
    for kind in [Some(Kind::Setup), Some(Kind::Deb), None] {
        window.kind = kind;
        window.set_step(Step::Installing);
        assert!(widest(&window) <= room);
        window.step = None;
        assert!(widest(&window) <= room);
    }
}
