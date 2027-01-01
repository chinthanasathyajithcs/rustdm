use super::*;
use crate::tui::dialogs::Dialog;
use crate::tui::screens;
use crate::tui::state::test_support::{sample_app, screen_text};
use crate::tui::state::App;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;

const NOW: u64 = 1_000_000;
const FOLDER: &str = r"D:\My Apps\rustdm\extension";

fn row(browser: Browser, last_seen: Option<u64>) -> BrowserRow {
    BrowserRow {
        browser,
        program: PathBuf::from("browser"),
        last_seen,
        bundled: false,
    }
}

/// A browser heard with the extension that comes with rustdm.
fn bundled_row(browser: Browser, last_seen: u64) -> BrowserRow {
    BrowserRow {
        bundled: true,
        ..row(browser, Some(last_seen))
    }
}

fn rows() -> Vec<BrowserRow> {
    vec![row(Browser::Chrome, None), row(Browser::Edge, None)]
}

fn dialog() -> ConnectDialog {
    ConnectDialog::new(rows(), Some(PathBuf::from(FOLDER)), NOW)
}

fn press(dialog: &mut ConnectDialog, code: KeyCode) -> DialogResult {
    dialog.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn connect(browser: Browser) -> DialogResult {
    DialogResult::Submit(Action::Browser(BrowserRequest::Connect(browser)))
}

fn by_hand(browser: Browser) -> DialogResult {
    DialogResult::Submit(Action::Browser(BrowserRequest::ByHand(browser)))
}

fn draw_at(dialog: &ConnectDialog, width: u16, height: u16) -> (String, App) {
    let mut app = sample_app();
    app.dialogs.push(Dialog::Connect(Box::new(dialog.clone())));
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| screens::render(f, &mut app)).unwrap();
    (screen_text(&terminal), app)
}

fn draw(dialog: &ConnectDialog) -> String {
    draw_at(dialog, 110, 34).0
}

/// The dialog on the store's steps for Chrome, opened at `NOW`.
fn on_store() -> ConnectDialog {
    let mut d = dialog();
    assert_eq!(press(&mut d, KeyCode::Enter), connect(Browser::Chrome));
    d.started(Browser::Chrome, Way::Store, NOW, Ok(()));
    d
}

/// The dialog on the steps by hand for Chrome, opened at `NOW`.
fn on_steps() -> ConnectDialog {
    let mut d = on_store();
    assert_eq!(press(&mut d, KeyCode::Char('h')), by_hand(Browser::Chrome));
    d.started(Browser::Chrome, Way::ByHand, NOW, Ok(()));
    d
}

#[test]
fn connecting_leads_through_the_store_page() {
    let mut d = on_store();
    let text = draw(&d);
    assert!(text.contains("store page that opened in Chrome"), "{text}");
    assert!(text.contains(&store::page()), "{text}");
    assert!(text.contains("Allow on all sites"), "{text}");
    assert!(text.contains("Waiting for Chrome"), "{text}");
    assert!(!text.contains("Developer mode"), "{text}");
    assert_eq!(
        press(&mut d, KeyCode::Char('1')),
        DialogResult::Submit(Action::Browser(BrowserRequest::Copy {
            text: store::page(),
            what: "address",
        }))
    );
    assert_eq!(press(&mut d, KeyCode::Char('3')), DialogResult::Used);
    assert_eq!(press(&mut d, KeyCode::Char('o')), connect(Browser::Chrome));

    d.update(&[row(Browser::Chrome, Some(NOW + 2))], NOW + 2);
    assert!(draw(&d).contains("● Chrome is connected"));
}

#[test]
fn edge_is_told_about_other_stores() {
    let mut d = dialog();
    d.started(Browser::Edge, Way::Store, NOW, Ok(()));
    assert!(draw(&d).contains("allow extensions from other stores"));
}

#[test]
fn the_whole_store_address_fits_a_small_window() {
    let (text, _) = draw_at(&on_store(), 80, 24);
    assert!(text.contains(&store::page()), "{text}");
    assert!(text.contains("[ h Add by hand ]"), "{text}");
    assert!(text.contains("The store has the full version."), "{text}");
}

#[test]
fn a_browser_with_the_bundled_extension_goes_on_by_hand() {
    let rows = vec![bundled_row(Browser::Chrome, NOW - 60)];
    let mut d = ConnectDialog::new(rows, Some(PathBuf::from(FOLDER)), NOW);
    assert_eq!(press(&mut d, KeyCode::Enter), by_hand(Browser::Chrome));
    d.started(Browser::Chrome, Way::ByHand, NOW, Ok(()));
    assert!(!draw(&d).contains("both catch"));
    // Going to the store anyway: the one added by hand has to go.
    assert_eq!(press(&mut d, KeyCode::Char('s')), connect(Browser::Chrome));
    d.started(Browser::Chrome, Way::Store, NOW, Ok(()));
    assert!(draw(&d).contains("Remove the rustdm added by hand from Chrome"));
    // Hearing the old one again is not the store's being there.
    d.update(&[bundled_row(Browser::Chrome, NOW + 1)], NOW + 1);
    assert!(draw(&d).contains("Waiting for Chrome"));
}

#[test]
fn by_hand_the_stores_extension_has_to_go() {
    let mut d = on_steps();
    assert!(!draw(&d).contains("both catch"));
    d.update(&[row(Browser::Chrome, Some(NOW + 1))], NOW + 1);
    let text = draw(&d);
    assert!(text.contains("still has the store's rustdm"), "{text}");
    assert!(text.contains("Waiting for Chrome"), "{text}");
}

#[test]
fn it_lists_the_browsers_found_and_connects_the_chosen_one() {
    let mut d = dialog();
    let text = draw(&d);
    assert!(text.contains("Connect your browser"), "{text}");
    assert!(text.contains("Chrome") && text.contains("Edge"), "{text}");
    assert!(!text.contains("Brave"), "only those found: {text}");
    assert!(text.contains("[ Enter Connect Chrome ]"), "{text}");
    press(&mut d, KeyCode::Down);
    assert!(draw(&d).contains("[ Enter Connect Edge ]"));
    press(&mut d, KeyCode::Down);
    assert_eq!(press(&mut d, KeyCode::Enter), connect(Browser::Edge));
}

#[test]
fn a_connected_browser_says_when_it_was_last_active() {
    let rows = vec![
        row(Browser::Chrome, Some(NOW - 3 * 3600)),
        row(Browser::Edge, None),
    ];
    let d = ConnectDialog::new(rows, Some(PathBuf::from(FOLDER)), NOW);
    let text = draw(&d);
    assert!(text.contains("● Connected · last active 3 h ago"), "{text}");
    assert!(text.contains("Not connected"), "{text}");
    assert!(
        text.contains("[ Enter Connect Edge ]"),
        "the one still to do: {text}"
    );
}

#[test]
fn only_the_window_that_opened_by_itself_offers_not_to_ask_again() {
    let mut asked = dialog();
    assert!(!draw(&asked).contains("ask again"));
    assert!(draw(&asked).contains("[ Esc Close ]"));
    assert_eq!(press(&mut asked, KeyCode::Char('n')), DialogResult::Used);

    let mut offered = dialog().offered();
    let text = draw(&offered);
    assert!(
        text.contains("[ Esc Later ]") && text.contains("[ n Don't ask again ]"),
        "{text}"
    );
    assert_eq!(
        press(&mut offered, KeyCode::Char('n')),
        DialogResult::Submit(Action::Browser(BrowserRequest::StopOffering))
    );
    assert_eq!(press(&mut offered, KeyCode::Esc), DialogResult::Close);
}

#[test]
fn the_steps_show_and_copy_the_address_and_the_real_folder() {
    let mut d = on_steps();
    let text = draw(&d);
    assert!(text.contains("chrome://extensions"), "{text}");
    assert!(text.contains("Developer mode, at the top right"), "{text}");
    assert!(text.contains(FOLDER), "{text}");
    assert!(text.contains("Allow on all sites"), "{text}");
    assert!(text.contains("Waiting for Chrome"), "{text}");
    let copy = |text: &str, what| {
        DialogResult::Submit(Action::Browser(BrowserRequest::Copy {
            text: text.to_string(),
            what,
        }))
    };
    assert_eq!(
        press(&mut d, KeyCode::Char('1')),
        copy("chrome://extensions", "address")
    );
    assert_eq!(press(&mut d, KeyCode::Char('3')), copy(FOLDER, "folder"));
    assert_eq!(press(&mut d, KeyCode::Char('o')), by_hand(Browser::Chrome));
    d.copied(Ok("folder"));
    assert!(draw(&d).contains("The folder is copied"));
    d.copied(Err("the clipboard is busy".to_string()));
    assert!(draw(&d).contains("the clipboard is busy"));
}

#[test]
fn edge_has_its_own_address_and_switch() {
    let mut d = dialog();
    d.started(Browser::Edge, Way::ByHand, NOW, Ok(()));
    let text = draw(&d);
    assert!(text.contains("edge://extensions"), "{text}");
    assert!(text.contains("Developer mode, on the left"), "{text}");
}

#[test]
fn a_long_folder_is_shown_whole() {
    let folder = format!(
        r"D:\{}\rustdm\extension",
        "a-long-name\\".repeat(9).trim_end_matches('\\')
    );
    let mut d = ConnectDialog::new(rows(), Some(PathBuf::from(&folder)), NOW);
    d.started(Browser::Chrome, Way::ByHand, NOW, Ok(()));
    let (text, _) = draw_at(&d, 80, 34);
    let joined: String = text
        .lines()
        .map(|l| l.trim_matches(|c: char| c == '│' || c.is_whitespace()))
        .collect();
    assert!(joined.contains(&folder), "{text}");
    assert!(text.contains("[ 3 Copy ]"), "{text}");
}

#[test]
fn it_notices_the_extension_by_itself() {
    let mut d = on_steps();
    // Edge is heard, and Chrome only from before: still waiting.
    let before = vec![
        bundled_row(Browser::Chrome, NOW - 5),
        row(Browser::Edge, Some(NOW + 1)),
    ];
    d.update(&before, NOW + 1);
    assert!(draw(&d).contains("Waiting for Chrome"));
    let rows = vec![
        bundled_row(Browser::Chrome, NOW + 2),
        row(Browser::Edge, None),
    ];
    d.update(&rows, NOW + 2);
    let text = draw(&d);
    assert!(text.contains("● Chrome is connected"), "{text}");
    assert!(
        text.contains("Allow on all sites"),
        "the last thing to press: {text}"
    );
    assert!(
        text.contains("[ Enter Connect Edge ]") && text.contains("[ Esc Done ]"),
        "{text}"
    );
}

#[test]
fn a_browser_that_did_not_start_is_said_and_the_steps_stay() {
    let mut d = dialog();
    press(&mut d, KeyCode::Enter);
    let failed = Err("Couldn't open Chrome".to_string());
    d.started(Browser::Chrome, Way::Store, NOW, failed);
    let text = draw(&d);
    assert!(text.contains("Couldn't open Chrome"), "{text}");
    assert!(text.contains(&store::page()), "{text}");
}

#[test]
fn esc_goes_back_from_the_steps_then_closes() {
    let mut d = on_steps();
    assert_eq!(press(&mut d, KeyCode::Esc), DialogResult::Used);
    assert!(draw(&d).contains("[ Enter Connect Chrome ]"));
    assert_eq!(press(&mut d, KeyCode::Esc), DialogResult::Close);
}

#[test]
fn without_the_extensions_files_only_the_store_is_offered() {
    let mut d = ConnectDialog::new(rows(), None, NOW);
    assert_eq!(press(&mut d, KeyCode::Enter), connect(Browser::Chrome));
    d.started(Browser::Chrome, Way::Store, NOW, Ok(()));
    assert!(!draw(&d).contains("by hand"));
    assert_eq!(press(&mut d, KeyCode::Char('h')), DialogResult::Used);
    // Asked for from a browser that has the bundled one: said, not a wrong folder.
    d.started(Browser::Chrome, Way::ByHand, NOW, Ok(()));
    let text = draw(&d);
    assert!(text.contains("extension's files are missing"), "{text}");
    assert!(!text.contains("[ 3 Copy ]"), "{text}");
}

#[test]
fn no_browser_found_is_said() {
    let mut d = ConnectDialog::new(Vec::new(), Some(PathBuf::from(FOLDER)), NOW);
    assert!(draw(&d).contains("no browser it can connect"));
    assert_eq!(press(&mut d, KeyCode::Enter), DialogResult::Used);
    assert_eq!(press(&mut d, KeyCode::Down), DialogResult::Used);
}

#[test]
fn the_copy_buttons_can_be_clicked() {
    let (text, mut app) = draw_at(&on_steps(), 110, 34);
    let y = text.lines().position(|l| l.contains("[ 3 Copy ]")).unwrap();
    let line = text.lines().nth(y).unwrap();
    let x = line
        .chars()
        .collect::<Vec<_>>()
        .windows(3)
        .position(|w| w == ['[', ' ', '3'])
        .unwrap();
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x as u16 + 2,
        row: y as u16,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        screens::handle_event(&mut app, &click),
        Some(Action::Browser(BrowserRequest::Copy {
            text: FOLDER.to_string(),
            what: "folder",
        }))
    );
}

#[test]
fn it_fits_small_windows_and_keeps_its_keys() {
    for d in [dialog().offered(), on_store(), on_steps()] {
        for (width, height) in [(80, 24), (60, 16), (30, 8), (10, 3), (1, 1)] {
            let (text, app) = draw_at(&d, width, height);
            for (rect, _) in &app.hits.dialog {
                assert!(rect.right() <= width && rect.bottom() <= height);
            }
            if height == 24 {
                assert!(text.contains("[ Esc"), "{text}");
            }
        }
    }
}

fn finding(ok: bool, text: &str, advice: Option<&str>) -> Finding {
    Finding {
        ok,
        text: text.to_string(),
        advice: advice.map(str::to_string),
    }
}

#[test]
fn a_check_says_what_works_and_what_to_do() {
    let mut d = dialog();
    press(&mut d, KeyCode::Down);
    let check = DialogResult::Submit(Action::Browser(BrowserRequest::Check(Browser::Edge)));
    assert_eq!(press(&mut d, KeyCode::Char('c')), check);
    let findings = vec![
        finding(true, "Edge knows where rustdm is", None),
        finding(false, "rustdm is not running", Some("Open it again.")),
    ];
    d.checked(Browser::Edge, findings);
    let text = draw(&d);
    assert!(text.contains("✓  Edge knows where rustdm is"), "{text}");
    assert!(text.contains("✗  rustdm is not running"), "{text}");
    assert!(text.contains("Open it again."), "{text}");
    assert!(
        text.contains("never heard from an extension in Edge"),
        "{text}"
    );
    assert_eq!(press(&mut d, KeyCode::Char('c')), check);
    assert_eq!(press(&mut d, KeyCode::Enter), connect(Browser::Edge));

    // The extension's part is live: a click in the browser is seen here.
    d.update(&[row(Browser::Edge, Some(NOW))], NOW);
    let text = draw(&d);
    assert!(
        text.contains("from the store was last active just now"),
        "{text}"
    );
    d.update(&[bundled_row(Browser::Edge, NOW)], NOW + 7200);
    let text = draw(&d);
    assert!(
        text.contains("that comes with rustdm was last active 2 h ago"),
        "{text}"
    );
    assert_eq!(press(&mut d, KeyCode::Esc), DialogResult::Used);
    assert!(draw(&d).contains("Connect your browser"));
}

#[test]
fn a_check_fits_small_windows() {
    let mut d = dialog();
    let long = finding(false, "rustdm is not running", Some("Open it again."));
    d.checked(Browser::Chrome, vec![long.clone(), long]);
    for (width, height) in [(80, 24), (60, 16), (10, 3)] {
        let (text, app) = draw_at(&d, width, height);
        for (rect, _) in &app.hits.dialog {
            assert!(rect.right() <= width && rect.bottom() <= height);
        }
        assert!(height < 24 || text.contains("[ Esc Back ]"), "{text}");
    }
}
