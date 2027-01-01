//! Interactive terminal dashboard (`rdm tui`) and its plain-text fallback.

pub mod action;
pub mod browsers;
#[cfg(windows)]
mod clipboard;
mod console_text;
mod copy;
mod cursor_resync;
pub mod daemon_link;
pub mod dialogs;
pub mod folder_picker;
pub mod format;
pub mod open_folder;
pub mod paste;
pub mod prefs;
pub mod runtime;
pub mod screens;
pub mod single;
pub mod state;
pub mod theme;
pub mod welcome;
pub mod widgets;
pub mod window;

use crate::ipc::client::DaemonClient;
use crate::ipc::protocol::DownloadStatus;
use crate::ipc::transport::IpcEndpoint;
use cursor_resync::CursorResync;
use format::format_row;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen, SetTitle,
};
use ratatui::prelude::CrosstermBackend;
use ratatui::Terminal;
use std::collections::HashMap;
use std::io::{self, Write};
use std::time::Duration;
use tokio::sync::mpsc;

pub use crate::dirs::default_downloads_dir;
pub use runtime::{run_app, End};

/// How often the dashboard re-reads the download list and limits.
pub const REFRESH_INTERVAL: Duration = Duration::from_millis(500);
/// How often Settings looks where the AI apps have rustdm set up.
pub const CLAUDE_INTERVAL: Duration = Duration::from_secs(3);
/// How often the dashboard reads whether rdmd found a newer rustdm.
pub const UPDATE_INTERVAL: Duration = Duration::from_secs(60);
/// How long each step of the new version's blinks takes.
pub const BLINK_INTERVAL: Duration = Duration::from_millis(350);
/// How often plain mode prints rows that changed.
pub const PLAIN_INTERVAL: Duration = Duration::from_secs(1);

pub type TuiResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Run the dashboard in the real terminal: raw mode, alternate screen, mouse
/// capture and bracketed paste, all undone on exit or panic.
pub async fn run_interactive(endpoint: &IpcEndpoint) -> TuiResult<()> {
    install_restore_hook();
    let prefs = crate::daemon::queue_store::default_data_dir().join(prefs::FILE_NAME);
    restore_window(&prefs);
    let mut terminal = enter_terminal()?;
    let (tx, rx) = mpsc::channel(64);
    // crossterm's reader blocks, so it gets its own thread. It ends with the process.
    std::thread::spawn(move || {
        while let Ok(batch) = read_batch() {
            for event in batch {
                if tx.blocking_send(event).is_err() {
                    return;
                }
            }
        }
    });

    let result = run_app(&mut terminal, rx, endpoint, Some(&prefs)).await;
    restore_terminal();
    let _ = terminal.show_cursor();
    match result? {
        End::Quit => Ok(()),
        End::Updated => Ok(open_updated()?),
    }
}

/// Go on as the rustdm that was just installed, in the same terminal. Returns
/// only if that fails.
#[cfg(unix)]
fn open_updated() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let rdm = crate::update::install::PACKAGED_RDM;
    Err(std::process::Command::new(rdm)
        .args(std::env::args_os().skip(1))
        .exec())
}

/// The setup opens the new dashboard itself.
#[cfg(not(unix))]
fn open_updated() -> io::Result<()> {
    Ok(())
}

/// Longest pause between events that still counts as one burst. Pasted keys
/// arrive together; typed ones are tens of milliseconds apart.
#[cfg(windows)]
const BURST_GAP: Duration = Duration::from_millis(2);
/// Longest a batch is gathered, so nothing waits long behind a burst.
#[cfg(windows)]
const MAX_BATCH_TIME: Duration = Duration::from_millis(50);

/// Windows terminals send no paste events, so gather a burst of typed keys
/// that arrive together; the first other event (a shortcut, the mouse, a
/// resize) ends the batch at once. Windows Terminal pastes Ctrl+V as such a
/// burst, but the old console hands Ctrl+V to rdm, so that reads the clipboard.
#[cfg(windows)]
fn read_batch() -> io::Result<Vec<event::Event>> {
    let started = std::time::Instant::now();
    let mut batch = vec![event::read()?];
    while batch.last().is_some_and(paste::continues_burst)
        && started.elapsed() < MAX_BATCH_TIME
        && event::poll(BURST_GAP)?
    {
        batch.push(event::read()?);
    }
    Ok(paste::coalesce_paste(batch)
        .into_iter()
        .map(|event| paste::expand_paste_shortcut(event, clipboard::read_text))
        .collect())
}

/// Elsewhere the terminal reports a paste as one event (bracketed paste).
#[cfg(not(windows))]
fn read_batch() -> io::Result<Vec<event::Event>> {
    Ok(vec![event::read()?])
}

/// Put the dashboard's own window back where it was last left; nothing inside
/// a terminal, or when that place is on no screen now.
fn restore_window(prefs_path: &std::path::Path) {
    if let (Some(place), Some(own)) = (prefs::load(prefs_path).window, window::own_window()) {
        own.put(place);
    }
}

/// The dashboard window's title; the tray finds an open dashboard by it.
pub const WINDOW_TITLE: &str = "rustdm";

fn enter_terminal() -> io::Result<Terminal<CursorResync<CrosstermBackend<io::Stdout>>>> {
    enable_raw_mode()?;
    execute!(
        io::stdout(),
        SetTitle(WINDOW_TITLE),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    console_text::set_signs_take_columns(cfg!(windows) && signs_take_columns());
    Terminal::new(CursorResync::new(CrosstermBackend::new(io::stdout())))
}

/// Draw a letter with a vowel sign on the still empty screen and see how far
/// the cursor went: two columns in the Windows console, one in terminals that
/// keep the two together. The console's way when it can't be seen.
fn signs_take_columns() -> bool {
    use ratatui::crossterm::cursor::{position, MoveTo};
    use ratatui::crossterm::style::Print;
    use ratatui::crossterm::terminal::{Clear, ClearType};
    let drawn = execute!(io::stdout(), MoveTo(0, 0), Print("\u{0DB4}\u{0DD2}"));
    let column = drawn.and_then(|()| position()).map(|(x, _)| x);
    let _ = execute!(io::stdout(), Clear(ClearType::All), MoveTo(0, 0));
    column.map_or(true, |x| x > 1)
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
}

/// Put the terminal back before a panic message prints, so it stays readable.
fn install_restore_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}

fn in_flight(status: DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Active
            | DownloadStatus::Queued
            | DownloadStatus::Pausing
            | DownloadStatus::Retrying
    )
}

/// What plain mode tells the user when a video page waits for its quality.
const CHOOSE_HINT: &str = "This is a video page; choose a quality in the dashboard (rdm) or remove it and add it again with --quality 1080p.";

/// Script-friendly mode: print each download's row when it changes, until
/// nothing is running or queued.
pub async fn run_plain<W: Write>(
    client: &mut DaemonClient,
    out: &mut W,
    interval: Duration,
) -> TuiResult<()> {
    let mut printed: HashMap<String, String> = HashMap::new();
    loop {
        let downloads = client.list().await?;
        if downloads.is_empty() {
            writeln!(out, "No downloads.")?;
            return Ok(());
        }
        for d in &downloads {
            let row = format_row(d);
            if printed.get(&d.id) != Some(&row) {
                writeln!(out, "{row}")?;
                printed.insert(d.id.clone(), row);
            }
        }
        out.flush()?;

        if !downloads.iter().any(|d| in_flight(d.status)) {
            // Nothing more will happen on its own: say what a waiting video needs.
            if downloads
                .iter()
                .any(|d| d.status == DownloadStatus::Choosing)
            {
                writeln!(out, "{CHOOSE_HINT}")?;
            }
            return Ok(());
        }
        tokio::time::sleep(interval).await;
    }
}
