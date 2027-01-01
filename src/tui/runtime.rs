//! The dashboard's event loop: terminal events, telemetry and the refresh timer.

use crate::ipc::client::DaemonClient;
use crate::ipc::transport::IpcEndpoint;
use crate::mcp::install::AiApp;
use crate::tui::action::{Action, ClaudeOp};
use crate::tui::daemon_link::{
    find_in_background, listen_for_telemetry, perform, perform_with_restart, refresh,
};
use crate::tui::screens::logs;
use crate::tui::state::{App, Screen};
use crate::tui::window::{self, OwnWindow, Watch};
use crate::tui::{
    screens, TuiResult, BLINK_INTERVAL, CLAUDE_INTERVAL, REFRESH_INTERVAL, UPDATE_INTERVAL,
};
use crate::update::install::{self, Job, Kind, Step};
use crate::update::Sources;
use ratatui::backend::Backend;
use ratatui::crossterm::event::Event;
use ratatui::Terminal;
use std::io;
use std::path::Path;
use std::time::Instant;
use tokio::sync::mpsc;

/// Why the dashboard ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Quit,
    /// A newer rustdm was installed: it takes over.
    Updated,
}

/// Run the dashboard on any ratatui backend, reading terminal events from `events`.
/// `prefs` is where the dashboard keeps what it remembers (`None`: nothing).
/// Returns when the user quits, `events` closes, or an update was installed.
pub async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    mut events: mpsc::Receiver<Event>,
    endpoint: &IpcEndpoint,
    prefs: Option<&Path>,
) -> TuiResult<End> {
    let mut client = Some(DaemonClient::connect(endpoint).await?);
    let mut app = prefs.map_or_else(App::default, App::with_prefs);
    // The dashboard's own window (opened by a shortcut, not inside a
    // terminal) is watched, so its size and place come back next time.
    let mut own_window = prefs
        .and_then(|_| window::own_window())
        .map(|own| (own, Watch::new(app.window)));
    let (tick_tx, mut tick_rx) = mpsc::channel(256);
    let telemetry = tokio::spawn(listen_for_telemetry(endpoint.clone(), tick_tx));
    let (found_tx, mut found_rx) = mpsc::channel(4);
    let (picked_tx, mut picked_rx) = mpsc::channel(1);
    let (connected_tx, mut connected_rx) = mpsc::channel(1);
    let (step_tx, mut step_rx) = mpsc::channel(4);
    let mut update_job: Option<Job> = None;
    let mut refresh_timer = tokio::time::interval(REFRESH_INTERVAL);
    let mut blink_timer = tokio::time::interval(BLINK_INTERVAL);
    // It rests most of the time: no catching up when it is used again.
    blink_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Load the list before the first frame, so it never starts empty and early
    // keys have a download to act on.
    refresh(&mut client, endpoint, &mut app).await;
    refresh_timer.tick().await;
    app.refresh_claude();
    let mut claude_read = Instant::now();
    if let Some(text) = crate::tui::state::claude_notice(&app.claude) {
        app.notify(text, false);
    }
    let data_dir = crate::daemon::queue_store::default_data_dir();
    app.update_kind = Kind::of_this_copy();
    app.set_newer_rustdm(newer_rustdm(&data_dir));
    let mut update_read = Instant::now();

    app.find_browsers(&data_dir);
    app.offer_welcome();
    app.offer_guide();
    app.offer_update();
    app.offer_browsers(crate::tools::release::now_unix());
    if !app.dialogs.is_empty() {
        drop_type_ahead(&mut events);
    }

    let result = loop {
        if let Err(e) = terminal.draw(|frame| screens::render(frame, &mut app)) {
            break Err(io::Error::other(e.to_string()).into());
        }
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { break Ok(End::Quit) };
                let typing = !app.dialogs.is_empty() || app.settings.is_editing();
                match screens::handle_event(&mut app, &event) {
                    Some(Action::Quit) => break Ok(End::Quit),
                    Some(Action::FindFiles(url)) => {
                        find_in_background(endpoint.clone(), url, found_tx.clone());
                    }
                    Some(Action::Browser(request)) => app.carry_out(request),
                    Some(Action::ConnectApps(apps)) => {
                        app.welcome_answered();
                        connect_in_background(apps, connected_tx.clone());
                    }
                    Some(Action::InstallUpdate { kind, version }) => {
                        let sources = Sources::github();
                        let steps = step_tx.clone();
                        update_job = Some(install::start(kind, version, sources, &data_dir, steps));
                    }
                    Some(Action::StopUpdate) => {
                        // Too late once it is being installed.
                        if update_job.take().is_some_and(Job::stop) {
                            app.close_dialog();
                        }
                    }
                    Some(Action::BrowseFolder(start)) => pick_in_background(start, picked_tx.clone()),
                    Some(action) => {
                        let result = perform_with_restart(&mut client, endpoint, &action).await;
                        let stopped = action == Action::StopDaemon && result.is_ok();
                        app.apply_outcome(result);
                        if matches!(action, Action::Claude(..)) {
                            app.refresh_claude();
                        }
                        if stopped {
                            break Ok(End::Quit);
                        }
                        if typing {
                            drop_type_ahead(&mut events);
                        }
                        refresh(&mut client, endpoint, &mut app).await;
                        read_page(&mut client, endpoint, &mut app, &found_tx).await;
                        if let Some(url) = app.start_page_ask() {
                            find_in_background(endpoint.clone(), url, found_tx.clone());
                        }
                    }
                    None => {}
                }
            }
            Some(tick) = tick_rx.recv() => app.apply_tick(tick),
            Some((url, answer)) = found_rx.recv() => {
                if let Some(action) = app.apply_found(&url, answer) {
                    let result = perform(&mut client, &action).await;
                    app.apply_outcome(result);
                }
            }
            Some(step) = step_rx.recv() => {
                if step == Step::Installed {
                    break Ok(End::Updated);
                }
                app.set_update_step(step);
            }
            Some(answer) = picked_rx.recv() => app.apply_picked(answer),
            Some((which, answer)) = connected_rx.recv() => {
                app.refresh_claude();
                app.app_connected(which, &answer);
            }
            _ = blink_timer.tick(), if app.has_to_blink() => app.blink_step += 1,
            _ = refresh_timer.tick() => {
                refresh(&mut client, endpoint, &mut app).await;
                read_page(&mut client, endpoint, &mut app, &found_tx).await;
                if let Some(url) = app.start_page_ask() {
                    find_in_background(endpoint.clone(), url, found_tx.clone());
                }
                if app.screen == Screen::Logs {
                    logs::reload(&mut app);
                }
                // rustdm may be removed or added in an AI app meanwhile.
                let shows_claude = app.screen == Screen::Settings || app.shows_welcome();
                if shows_claude && claude_read.elapsed() >= CLAUDE_INTERVAL {
                    app.refresh_claude();
                    app.update_welcome();
                    claude_read = Instant::now();
                }
                if update_read.elapsed() >= UPDATE_INTERVAL {
                    app.set_newer_rustdm(newer_rustdm(&data_dir));
                    update_read = Instant::now();
                }
                if app.shows_browsers() {
                    app.refresh_browsers(&data_dir, crate::tools::release::now_unix());
                }
                remember_window(&mut own_window, &mut app);
            }
        }
    };
    telemetry.abort();
    result
}

/// The newer rustdm rdmd's daily check found, if there is one.
fn newer_rustdm(data_dir: &Path) -> Option<crate::update::Release> {
    crate::update::UpdateState::load(data_dir)
        .newer_than(crate::VERSION)
        .cloned()
}

/// The folder picker blocks until the user is done, so it runs on a thread
/// of its own while the dashboard keeps drawing.
fn pick_in_background(start: std::path::PathBuf, done: mpsc::Sender<crate::tui::state::Picked>) {
    std::thread::spawn(move || {
        let answer = crate::tui::folder_picker::pick_folder(&start, "Save the download in");
        let _ = done.blocking_send(answer);
    });
}

/// Setting an AI app up can take seconds (Claude Code starts Node), so it
/// runs on a thread of its own; each app's answer comes as soon as it is there.
fn connect_in_background(apps: Vec<AiApp>, done: mpsc::Sender<(AiApp, String)>) {
    std::thread::spawn(move || {
        for app in apps {
            let answer = crate::tui::daemon_link::claude_setup(app, ClaudeOp::SetUp);
            if done.blocking_send((app, answer)).is_err() {
                return;
            }
        }
    });
}

/// A page link added here opened a web page with no video: its failed
/// download goes, and the page is read for files (the Add dialog is
/// already showing "Reading the page…").
async fn read_page(
    client: &mut Option<DaemonClient>,
    endpoint: &IpcEndpoint,
    app: &mut App,
    found: &mpsc::Sender<crate::tui::daemon_link::FoundAnswer>,
) {
    let Some((url, failed)) = app.page_read.take() else {
        return;
    };
    if let Err(e) = perform(client, &Action::Remove(failed)).await {
        tracing::debug!("couldn't remove the page's failed download: {}", e.message);
    }
    find_in_background(endpoint.clone(), url, found.clone());
}

/// Save the window's size and place once a move or resize has settled.
fn remember_window(own_window: &mut Option<(OwnWindow, Watch)>, app: &mut App) {
    let Some((own, watch)) = own_window else {
        return;
    };
    if let Some(place) = watch.look(own.place()) {
        app.window = Some(place);
        app.save_prefs("window size");
    }
}

/// Drop events that queued up while a dialog's or a field's submit was being
/// carried out. Windows has no paste events; the reader turns a burst of key
/// presses into one paste (see `paste`), but if part of one still arrives as
/// keys after an Enter, the letters would otherwise land on the screen below
/// as shortcuts (`c` cancel, `d` delete).
fn drop_type_ahead(events: &mut mpsc::Receiver<Event>) {
    while events.try_recv().is_ok() {}
}
