use super::*;
use crate::ipc::protocol::{
    DaemonLimits, DownloadDefaults, SetDefaultsParams, SetLimitsParams, CODE_INVALID_PARAMS,
};
use crate::ipc::protocol::{ToolInfo, ToolPhase};
use crate::mcp::install::{AiApp, PlaceReport, PlaceState};
use crate::tools::release::now_unix;
use crate::tui::action::{Action, ClaudeOp};
use crate::tui::daemon_link::ActionError;
use crate::tui::screens;
use crate::tui::state::test_support::screen_text;
use crate::tui::state::Screen;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use std::path::PathBuf;

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn click(rect: Rect) -> Event {
    Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })
}

fn send(app: &mut App, event: Event) -> Option<Action> {
    screens::handle_event(app, &event)
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        assert_eq!(send(app, key(KeyCode::Char(c))), None);
    }
}

fn draw(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| screens::render(f, app)).unwrap();
    screen_text(&terminal)
}

fn settings_app() -> App {
    App {
        connected: true,
        screen: Screen::Settings,
        limits: Some(DaemonLimits {
            max_active: 3,
            max_bytes_per_sec: 0,
            speed_until: None,
            cap_before_ai: None,
        }),
        defaults: Some(DownloadDefaults {
            folder: PathBuf::from("/data/downloads"),
            connections: 8,
            max_bytes_per_sec: 0,
            show_claude_downloads: true,
            ask_before_ai_downloads: false,
            ai_slows_any_download: true,
            keep_awake: true,
            unpack_finished: false,
            ask_where_to_save: true,
            sort_by_type: false,
            remembered: Default::default(),
        }),
        ..App::default()
    }
}

#[test]
fn the_screen_shows_both_groups_with_their_values() {
    let mut app = settings_app();
    let text = draw(&mut app);
    for want in [
        "Limits",
        "Downloads at once",
        "Total speed cap",
        "New downloads",
        "Folder",
        "/data/downloads",
        "Connections",
        "Speed cap per download",
        "unlimited",
        "Tools",
        "yt-dlp",
        "ffmpeg",
        "deno",
    ] {
        assert!(text.contains(want), "missing {want}:\n{text}");
    }
}

#[test]
fn u_and_b_dispatch_tool_actions_and_enter_is_ignored_on_tools() {
    let mut app = settings_app();
    for _ in 0..10 {
        send(&mut app, key(KeyCode::Down));
    }
    assert_eq!(app.settings.selected, SettingsField::YtDlp);

    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert!(!app.settings.is_editing());

    assert_eq!(
        send(&mut app, key(KeyCode::Char('u'))),
        Some(Action::UpdateTool(ToolName::YtDlp))
    );
    assert_eq!(
        send(&mut app, key(KeyCode::Char('b'))),
        Some(Action::RollbackTool(ToolName::YtDlp))
    );

    send(&mut app, key(KeyCode::Down));
    assert_eq!(app.settings.selected, SettingsField::Ffmpeg);
    assert_eq!(
        send(&mut app, key(KeyCode::Char('u'))),
        Some(Action::UpdateTool(ToolName::Ffmpeg))
    );
    assert_eq!(
        send(&mut app, key(KeyCode::Char('b'))),
        Some(Action::RollbackTool(ToolName::Ffmpeg))
    );
}

#[test]
fn tool_row_shows_version_previous_state_and_failure_note() {
    let mut app = settings_app();
    app.tools = vec![
        ToolInfo {
            tool: ToolName::YtDlp,
            installed: Some("2026.10.26".into()),
            previous: Some("2026.10.15".into()),
            last_checked_unix: Some(now_unix().saturating_sub(60)),
            phase: ToolPhase::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            error: None,
            detail: None,
        },
        ToolInfo {
            tool: ToolName::Ffmpeg,
            installed: None,
            previous: None,
            last_checked_unix: None,
            phase: ToolPhase::Downloading,
            downloaded_bytes: 12_000_000,
            total_bytes: Some(24_000_000),
            error: None,
            detail: None,
        },
        ToolInfo {
            tool: ToolName::Deno,
            installed: Some("2.9.8".into()),
            previous: None,
            last_checked_unix: Some(now_unix().saturating_sub(120)),
            phase: ToolPhase::Idle,
            downloaded_bytes: 0,
            total_bytes: None,
            error: Some("checksum mismatch".into()),
            detail: None,
        },
    ];

    for _ in 0..12 {
        send(&mut app, key(KeyCode::Down));
    }
    assert_eq!(app.settings.selected, SettingsField::Deno);

    let text = draw(&mut app);
    assert!(
        text.contains("2026.10.26"),
        "shows yt-dlp installed version: {text}"
    );
    assert!(
        text.contains("previous 2026.10.15"),
        "shows yt-dlp previous version: {text}"
    );
    assert!(
        text.contains("Getting ffmpeg: 12/24 MB"),
        "shows ffmpeg downloading: {text}"
    );
    assert!(
        text.contains("2.9.8"),
        "shows deno installed version: {text}"
    );
    assert!(
        text.contains("checksum mismatch"),
        "shows deno error note: {text}"
    );
    assert!(
        text.contains("u Update · b Go back one version"),
        "shows hint under selected tool: {text}"
    );
}

#[test]
fn enter_edits_and_saves_one_field() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Down));
    assert_eq!(app.settings.selected, SettingsField::Folder);
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert_eq!(
        app.settings.editing.as_ref().map(|f| f.text()),
        Some("/data/downloads"),
        "editing starts from the current value"
    );
    let folder = std::env::temp_dir();
    send(&mut app, ctrl('u'));
    send(&mut app, Event::Paste(folder.display().to_string()));
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            folder: Some(folder),
            connections: None,
            max_bytes_per_sec: None,
            show_claude_downloads: None,
            ask_before_ai_downloads: None,
            ai_slows_any_download: None,
            keep_awake: None,
            unpack_finished: None,
            ..Default::default()
        }))
    );
    app.apply_outcome(Ok(Default::default()));
    assert!(app.settings.editing.is_none(), "saving ends editing");
}

#[test]
fn the_total_speed_cap_saves_as_a_limit() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Enter));
    send(&mut app, ctrl('u'));
    type_text(&mut app, "2M");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetLimits(SetLimitsParams {
            max_active: None,
            max_bytes_per_sec: Some(2 * 1024 * 1024),
            ..Default::default()
        }))
    );
}

#[test]
fn esc_while_editing_reverts() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Enter));
    type_text(&mut app, "9");
    assert_eq!(send(&mut app, key(KeyCode::Esc)), None);
    assert!(app.settings.editing.is_none());
    assert_eq!(app.screen, Screen::Settings, "Esc only stopped editing");
    assert!(draw(&mut app).contains("Downloads at once         3"));
    send(&mut app, key(KeyCode::Esc));
    assert_eq!(app.screen, Screen::Downloads, "a second Esc goes back");
}

#[test]
fn global_keys_are_typed_into_the_field_being_edited() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Enter));
    send(&mut app, ctrl('u'));
    type_text(&mut app, "/qslQ?");
    assert_eq!(app.screen, Screen::Settings);
    assert!(!app.help_open && app.dialogs.is_empty());
    assert_eq!(
        app.settings.editing.as_ref().map(|f| f.text()),
        Some("/qslQ?")
    );
    assert_eq!(send(&mut app, ctrl('c')), Some(Action::Quit));
}

#[test]
fn a_daemon_rejection_shows_under_the_field() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Enter));
    assert!(send(&mut app, key(KeyCode::Enter)).is_some());
    app.apply_outcome(Err(ActionError {
        message: "folder: must be a full path".into(),
        code: Some(CODE_INVALID_PARAMS),
        ..Default::default()
    }));
    assert_eq!(
        app.settings.error.as_deref(),
        Some("folder: must be a full path")
    );
    assert!(app.settings.editing.is_some(), "editing continues");
    assert!(!app.settings.pending);
    assert!(app.notice.is_none(), "the error is not a footer notice");
    let text = draw(&mut app);
    let field_row = text.lines().position(|l| l.contains("Folder")).unwrap();
    let error_row = text
        .lines()
        .position(|l| l.contains("folder: must be a full path"))
        .expect("error drawn");
    assert_eq!(error_row, field_row + 1, "{text}");
}

#[test]
fn clicking_a_field_selects_it() {
    let mut app = settings_app();
    draw(&mut app);
    let (rect, _) = *app
        .hits
        .settings
        .iter()
        .find(|(_, f)| *f == SettingsField::Connections)
        .expect("Connections is clickable");
    send(&mut app, click(rect));
    assert_eq!(app.settings.selected, SettingsField::Connections);
    assert!(app.settings.editing.is_none());
    send(&mut app, click(rect));
    assert!(
        app.settings.editing.is_some(),
        "a click on the selected field edits it"
    );
}

#[test]
fn a_tilde_folder_saves_under_the_home_folder_and_a_relative_one_is_refused() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Down));
    send(&mut app, key(KeyCode::Enter));
    send(&mut app, ctrl('u'));
    type_text(&mut app, "Videos");
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert_eq!(
        app.settings.error.as_deref(),
        Some("Enter a full path, such as ~/Downloads")
    );

    send(&mut app, ctrl('u'));
    type_text(&mut app, "~/Videos");
    let home = crate::dirs::home_dir().expect("a home folder");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            folder: Some(home.join("Videos")),
            ..Default::default()
        }))
    );
}

#[test]
fn limits_reject_zero_downloads_at_once() {
    let mut app = settings_app();
    send(&mut app, key(KeyCode::Enter));
    send(&mut app, ctrl('u'));
    type_text(&mut app, "0");
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert_eq!(
        app.settings.error.as_deref(),
        Some("Enter a whole number from 1 to 32")
    );
    assert!(app.settings.editing.is_some());
}

#[test]
fn a_bad_connection_count_is_rejected() {
    let mut app = settings_app();
    for _ in 0..3 {
        send(&mut app, key(KeyCode::Down));
    }
    assert_eq!(app.settings.selected, SettingsField::Connections);
    send(&mut app, key(KeyCode::Enter));
    send(&mut app, ctrl('u'));
    type_text(&mut app, "17");
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert_eq!(
        app.settings.error.as_deref(),
        Some("Enter a whole number from 1 to 16")
    );
}

fn claude_app(states: [PlaceState; 2]) -> App {
    let [desktop, code] = states;
    App {
        claude: vec![
            PlaceReport {
                app: AiApp::Desktop,
                file: None,
                state: desktop,
            },
            PlaceReport {
                app: AiApp::Code,
                file: None,
                state: code,
            },
        ],
        settings: SettingsState {
            selected: SettingsField::ClaudeDesktop,
            ..SettingsState::default()
        },
        ..settings_app()
    }
}

#[test]
fn the_claude_rows_say_where_rustdm_is_set_up() {
    let stale = PlaceState::Stale {
        path: r"D:\old\rdm.exe".to_string(),
    };
    let mut app = claude_app([stale, PlaceState::SetUp]);
    let text = draw(&mut app);
    assert!(text.contains("Claude Desktop"), "{text}");
    assert!(
        text.contains(r"Out of date (points to D:\old\rdm.exe)"),
        "{text}"
    );
    assert!(text.contains("u Update · x Remove"), "{text}");
    assert!(text.contains("Set up"), "{text}");
}

#[test]
fn an_extension_in_claude_desktop_says_that_it_is_removed_there() {
    let mut app = claude_app([PlaceState::SetUp, PlaceState::SetUp]);
    app.claude[0].file = Some(PathBuf::from("/data/Claude/claude_desktop_config.json"));
    let text = draw(&mut app);
    assert!(text.contains("x Remove"), "{text}");
    assert!(!text.contains("Settings > Extensions"), "{text}");

    // Its folder, not its config file: rustdm is there as an extension.
    app.claude[0].file = Some(PathBuf::from("/data/Claude"));
    let text = draw(&mut app);
    assert!(text.contains("x Open Claude Desktop"), "{text}");
    assert!(
        text.contains("Remove rustdm there: Settings > Extensions"),
        "{text}"
    );
    assert_eq!(
        send(&mut app, key(KeyCode::Char('x'))),
        Some(Action::Claude(AiApp::Desktop, ClaudeOp::Remove))
    );
}

#[test]
fn the_claude_keys_set_up_update_and_remove() {
    let mut app = claude_app([PlaceState::NotSetUp, PlaceState::SetUp]);
    let set_up = Some(Action::Claude(AiApp::Desktop, ClaudeOp::SetUp));
    assert_eq!(send(&mut app, key(KeyCode::Char('i'))), set_up);
    assert_eq!(
        send(&mut app, key(KeyCode::Char('x'))),
        None,
        "nothing to remove"
    );
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert!(!app.settings.is_editing(), "a Claude row is not typed in");

    app.settings.selected = SettingsField::ClaudeCode;
    assert_eq!(
        send(&mut app, key(KeyCode::Char('x'))),
        Some(Action::Claude(AiApp::Code, ClaudeOp::Remove))
    );
    assert_eq!(
        send(&mut app, key(KeyCode::Char('u'))),
        None,
        "not out of date"
    );
}

#[test]
fn an_out_of_date_setup_gives_a_notice_at_start() {
    use crate::tui::state::claude_notice;
    let app = claude_app([
        PlaceState::Stale {
            path: "old".to_string(),
        },
        PlaceState::NotSetUp,
    ]);
    assert!(claude_notice(&app.claude)
        .unwrap()
        .starts_with("An AI app's rustdm setup points to an old rdm."));
    let app = claude_app([PlaceState::SetUp, PlaceState::NotSetUp]);
    assert_eq!(claude_notice(&app.claude), None);
}

#[test]
fn enter_turns_showing_claudes_downloads_on_or_off() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::ShowClaudeDownloads;
    let text = draw(&mut app);
    assert!(text.contains("Show AI downloads"), "{text}");
    assert!(text.contains("Enter Turn on or off"), "{text}");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            show_claude_downloads: Some(false),
            ..SetDefaultsParams::default()
        }))
    );
    assert!(!app.settings.is_editing());
}

#[test]
fn the_ask_me_row_shows_off_by_default() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::AskBeforeAiDownloads;
    let text = draw(&mut app);
    let row = text
        .lines()
        .find(|l| l.contains("Ask before AI downloads"))
        .unwrap_or_else(|| panic!("no Ask-me row in {text}"));
    assert!(row.contains("Ask before AI downloads   Off"), "{row}");
    assert!(text.contains("Enter Turn on or off"), "{text}");
}

#[test]
fn enter_on_the_ask_me_row_turns_it_on() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::AskBeforeAiDownloads;
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            ask_before_ai_downloads: Some(true),
            ..SetDefaultsParams::default()
        }))
    );
    assert!(!app.settings.is_editing());
}

#[test]
fn the_ask_me_row_follows_show_claude_downloads_in_order() {
    let at = |f| SettingsField::ALL.iter().position(|x| *x == f).unwrap();
    assert_eq!(
        at(SettingsField::AskBeforeAiDownloads),
        at(SettingsField::ShowClaudeDownloads) + 1
    );
}

#[test]
fn enter_turns_on_unpacking_every_archive() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::UnpackFinished;
    let text = draw(&mut app);
    assert!(text.contains("Unpack by itself"), "{text}");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            unpack_finished: Some(true),
            ..SetDefaultsParams::default()
        }))
    );
}

#[test]
fn enter_turns_off_keeping_the_pc_awake() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::KeepAwake;
    let text = draw(&mut app);
    assert!(text.contains("Keep the PC awake"), "{text}");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            keep_awake: Some(false),
            ..SetDefaultsParams::default()
        }))
    );
}

#[test]
fn enter_turns_off_slowing_any_download() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::AiSlowsAnyDownload;
    let text = draw(&mut app);
    assert!(text.contains("AI can slow any download"), "{text}");
    assert_eq!(
        send(&mut app, key(KeyCode::Enter)),
        Some(Action::SetDefaults(SetDefaultsParams {
            ai_slows_any_download: Some(false),
            ..SetDefaultsParams::default()
        }))
    );
}

#[test]
fn every_ai_app_has_a_row_and_an_app_not_installed_takes_no_keys() {
    let mut app = claude_app([PlaceState::SetUp, PlaceState::SetUp]);
    app.claude.push(PlaceReport {
        app: AiApp::Codex,
        file: None,
        state: PlaceState::NotSetUp,
    });
    app.claude.push(PlaceReport {
        app: AiApp::Cursor,
        file: None,
        state: PlaceState::NotInstalled,
    });
    app.settings.selected = SettingsField::Codex;
    let text = draw(&mut app);
    assert!(text.contains("AI apps"), "{text}");
    assert_eq!(
        send(&mut app, key(KeyCode::Char('i'))),
        Some(Action::Claude(AiApp::Codex, ClaudeOp::SetUp))
    );
    app.settings.selected = SettingsField::Cursor;
    let text = draw(&mut app);
    assert!(text.contains("Not on this computer"), "{text}");
    assert_eq!(send(&mut app, key(KeyCode::Char('i'))), None);
}

#[test]
fn the_list_scrolls_so_the_selected_row_shows_at_80_by_24() {
    let mut app = claude_app([PlaceState::SetUp, PlaceState::SetUp]);
    app.settings.selected = SettingsField::Antigravity;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|f| screens::render(f, &mut app)).unwrap();
    let text = screen_text(&terminal);
    assert!(text.contains("Antigravity"), "{text}");
    let row = app
        .hits
        .settings
        .iter()
        .find(|(_, f)| *f == SettingsField::Antigravity)
        .expect("the selected row is shown and clickable");
    assert!(row.0.y < 24);

    app.settings.selected = SettingsField::MaxActive;
    terminal.draw(|f| screens::render(f, &mut app)).unwrap();
    assert!(screen_text(&terminal).contains("Downloads at once"));
}

#[test]
fn the_rustdm_row_shows_a_newer_version_and_u_offers_it() {
    let mut app = settings_app();
    app.settings.selected = SettingsField::Rustdm;
    assert_eq!(
        send(&mut app, key(KeyCode::Char('u'))),
        Some(Action::OpenPage(crate::update::newest_page())),
        "with nothing newer, the newest release"
    );
    let newer = crate::update::Release {
        version: "9.0.0".into(),
        notes: String::new(),
    };
    app.newer_rustdm = Some(newer);
    let text = draw(&mut app);
    assert!(
        text.contains(&format!("{} · 9.0.0 is out", crate::VERSION)),
        "{text}"
    );
    assert!(text.contains("u Update to 9.0.0"), "{text}");
    assert_eq!(send(&mut app, key(KeyCode::Char('b'))), None);
    assert_eq!(send(&mut app, key(KeyCode::Enter)), None);
    assert!(app.dialogs.is_empty());
    assert_eq!(send(&mut app, key(KeyCode::Char('u'))), None);
    assert!(draw(&mut app).contains("rustdm 9.0.0 is out."));
}

#[test]
fn the_other_ai_apps_row_opens_the_connection_files() {
    let mut app = claude_app([PlaceState::SetUp, PlaceState::SetUp]);
    let note = "For any app that supports MCP, or if a setup above fails";
    let mut terminal = Terminal::new(TestBackend::new(100, 50)).unwrap();
    terminal.draw(|f| screens::render(f, &mut app)).unwrap();
    let text = screen_text(&terminal);
    assert!(
        text.contains(note),
        "shown before the row is selected: {text}"
    );
    assert!(!text.contains("o Open the files"), "{text}");
    app.settings.selected = SettingsField::OtherAiApps;
    let text = draw(&mut app);
    assert!(text.contains(note), "{text}");
    assert!(text.contains("Other AI apps"), "{text}");
    assert!(text.contains("o Open the files and steps"), "{text}");
    for code in [KeyCode::Char('o'), KeyCode::Enter] {
        assert_eq!(send(&mut app, key(code)), Some(Action::OpenConnectFiles));
    }
    assert!(!app.settings.is_editing());
}

fn with_browsers(found: &[(Browser, Option<u64>)]) -> App {
    let browsers = found
        .iter()
        .map(|(browser, last_seen)| crate::tui::browsers::BrowserRow {
            browser: *browser,
            program: PathBuf::from("browser"),
            last_seen: *last_seen,
            bundled: false,
        })
        .collect();
    App {
        browsers,
        extension_folder: Some(PathBuf::from("extension")),
        ..settings_app()
    }
}

#[test]
fn each_browser_found_has_a_row_and_enter_connects_it() {
    let mut app = with_browsers(&[(Browser::Chrome, Some(now_unix())), (Browser::Edge, None)]);
    app.settings.selected = SettingsField::KeepAwake;
    send(&mut app, key(KeyCode::Down));
    assert_eq!(app.settings.selected, SettingsField::Chrome);
    let text = draw(&mut app);
    assert!(text.contains("Browsers"), "{text}");
    assert!(
        text.contains("● Connected · last active just now"),
        "{text}"
    );
    assert!(text.contains("Not connected"), "{text}");
    assert!(!text.contains("Brave"), "{text}");

    send(&mut app, key(KeyCode::Down));
    let action = send(&mut app, key(KeyCode::Enter));
    let connect = crate::tui::action::BrowserRequest::Connect(Browser::Edge);
    assert_eq!(action, Some(Action::Browser(connect)));
    assert!(matches!(
        app.dialogs.last(),
        Some(crate::tui::dialogs::Dialog::Connect(_))
    ));
}

#[test]
fn without_browsers_their_group_is_not_there() {
    let mut app = with_browsers(&[]);
    assert!(!draw(&mut app).contains("Browsers"));
    app.settings.selected = SettingsField::KeepAwake;
    send(&mut app, key(KeyCode::Down));
    assert_eq!(app.settings.selected, SettingsField::Rustdm);
}
