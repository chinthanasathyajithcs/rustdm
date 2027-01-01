//! The tray icon (phase 3c): `rdm tray` sits in the Windows notification
//! area while rdmd runs. Its tooltip says what is downloading; its menu opens
//! the dashboard, pauses or resumes everything, or quits rustdm; Windows shows
//! a notification when a download finishes or fails, and when a newer rustdm
//! is out. This module holds what does not depend on Windows; `win` draws it.

use crate::daemon::queue_store::{default_data_dir, DATA_DIR_ENV};
use crate::ipc::client::DaemonClient;
use crate::ipc::protocol::{DownloadStatus, DownloadSummary};
use crate::ipc::transport::IpcEndpoint;
use crate::tui::format::format_speed;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod win;

/// How often the tray asks rdmd for the list.
pub const POLL_EVERY: Duration = Duration::from_secs(2);
/// The tray closes when rdmd has been gone this long.
pub const GONE_AFTER: Duration = Duration::from_secs(6);
/// How often the tray reads whether rdmd found a newer rustdm.
const UPDATE_LOOK_EVERY: Duration = Duration::from_secs(60);
/// Windows cuts a tooltip at 127 characters.
const TIP_CHARS: usize = 127;

/// What the menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    PauseAll,
    ResumeAll,
    Quit,
}

/// A notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub text: String,
    pub failed: bool,
    /// A click on it opens the dashboard.
    pub opens_rustdm: bool,
}

/// "rustdm · 2 downloading · 1.5 MiB/s", or "rustdm · nothing downloading".
pub fn tooltip(downloads: &[DownloadSummary]) -> String {
    let active: Vec<&DownloadSummary> = downloads
        .iter()
        .filter(|d| d.status == DownloadStatus::Active)
        .collect();
    let waiting = downloads
        .iter()
        .filter(|d| matches!(d.status, DownloadStatus::Waiting | DownloadStatus::Choosing))
        .count();
    let mut tip = match active.len() {
        0 => "rustdm · nothing downloading".to_string(),
        n => {
            let speed: u64 = active.iter().map(|d| d.speed_bps).sum();
            format!("rustdm · {n} downloading · {}", format_speed(speed))
        }
    };
    if waiting > 0 {
        tip.push_str(&format!(" · {waiting} waiting for you"));
    }
    tip.chars().take(TIP_CHARS).collect()
}

/// Remembers each download's status, to notice when one finishes or fails.
#[derive(Debug, Default)]
pub struct Watcher {
    seen: Option<HashMap<String, DownloadStatus>>,
}

impl Watcher {
    /// The notes for downloads that finished or failed since the last look.
    /// The first look only remembers: what ended before the tray started is
    /// old news.
    pub fn look(&mut self, downloads: &[DownloadSummary]) -> Vec<Note> {
        let now: HashMap<String, DownloadStatus> =
            downloads.iter().map(|d| (d.id.clone(), d.status)).collect();
        let notes = match &self.seen {
            None => Vec::new(),
            Some(before) => downloads
                .iter()
                // One not seen before was added and ended between two looks.
                .filter(|d| before.get(&d.id) != Some(&d.status))
                .filter_map(note_for)
                .collect(),
        };
        self.seen = Some(now);
        notes
    }
}

fn note_for(d: &DownloadSummary) -> Option<Note> {
    match d.status {
        DownloadStatus::Completed => Some(Note {
            title: "Downloaded".to_string(),
            text: d.filename.clone(),
            failed: false,
            opens_rustdm: false,
        }),
        DownloadStatus::Failed => Some(Note {
            title: "Download failed".to_string(),
            text: match &d.error_message {
                Some(why) => format!("{}: {why}", d.filename),
                None => d.filename.clone(),
            },
            failed: true,
            opens_rustdm: false,
        }),
        _ => None,
    }
}

/// rustdm's data folder, where rdmd writes what it found.
fn data_dir() -> PathBuf {
    std::env::var_os(DATA_DIR_ENV).map_or_else(default_data_dir, PathBuf::from)
}

/// Notices when rdmd found a newer rustdm, and reminds of it once a week.
struct UpdateWatcher {
    data_dir: PathBuf,
    next: Instant,
}

impl UpdateWatcher {
    fn new(data_dir: PathBuf, now: Instant) -> Self {
        Self {
            data_dir,
            next: now,
        }
    }

    fn look(&mut self, now: Instant) -> Option<Note> {
        if now < self.next {
            return None;
        }
        self.next = now + UPDATE_LOOK_EVERY;
        let now_unix = crate::tools::release::now_unix();
        let newer = crate::update::to_notify(&self.data_dir, crate::VERSION, now_unix)?;
        Some(Note {
            title: format!("rustdm {} is out", newer.version),
            text: "Click to open rustdm and update it.".to_string(),
            failed: false,
            opens_rustdm: true,
        })
    }
}

/// The downloads "Pause all" stops, and those "Resume all" starts.
pub fn targets(downloads: &[DownloadSummary], command: Command) -> Vec<String> {
    let wanted = |status: DownloadStatus| match command {
        Command::PauseAll => matches!(
            status,
            DownloadStatus::Active | DownloadStatus::Queued | DownloadStatus::Retrying
        ),
        Command::ResumeAll => status == DownloadStatus::Paused,
        Command::Open | Command::Quit => false,
    };
    downloads
        .iter()
        .filter(|d| wanted(d.status))
        .map(|d| d.id.clone())
        .collect()
}

/// Pause or resume every download `command` names; a failure on one does not
/// stop the rest.
pub async fn apply(client: &mut DaemonClient, command: Command) {
    let Ok(list) = client.list().await else {
        return;
    };
    for id in targets(&list, command) {
        let done = match command {
            Command::PauseAll => client.pause(&id).await.map(|_| ()),
            Command::ResumeAll => client.resume(&id).await.map(|_| ()),
            Command::Open | Command::Quit => Ok(()),
        };
        if let Err(e) = done {
            tracing::warn!("tray could not change {id}: {e}");
        }
    }
}

/// Run the tray until rdmd stops or the user quits. Windows and Linux.
pub fn run(endpoint: IpcEndpoint) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::run(endpoint)
    }
    #[cfg(target_os = "linux")]
    {
        linux::run(endpoint)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = endpoint;
        Err("the tray icon is only on Windows and Linux".to_string())
    }
}

/// Start the tray (`rdm tray`, with no console window) beside the daemon,
/// for the usual pipe only: a daemon on a pipe of its own (tests, a second
/// copy) gets no icon. Windows, and Linux with a desktop session (D-Bus).
pub fn start_beside_daemon(endpoint: &IpcEndpoint) {
    if *endpoint != IpcEndpoint::default_endpoint() || !has_desktop() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(&exe);
    command
        .arg("tray")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// rdm is a console program; the tray must not open a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    if let Err(e) = command.spawn() {
        tracing::warn!("could not start the tray icon: {e}");
    }
}

/// Whether there is a desktop to show a tray icon on: always on Windows; on
/// Linux, a D-Bus session (none over SSH or on a server).
fn has_desktop() -> bool {
    if cfg!(windows) {
        return true;
    }
    cfg!(target_os = "linux") && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::test_support::summary;

    fn with_speed(id: &str, status: DownloadStatus, speed_bps: u64) -> DownloadSummary {
        DownloadSummary {
            speed_bps,
            ..summary(id, status)
        }
    }

    #[test]
    fn the_tooltip_counts_downloads_and_adds_their_speed() {
        assert_eq!(tooltip(&[]), "rustdm · nothing downloading");
        let list = [
            with_speed("dl_1", DownloadStatus::Active, 1024 * 1024),
            with_speed("dl_2", DownloadStatus::Active, 512 * 1024),
            summary("dl_3", DownloadStatus::Waiting),
            summary("dl_4", DownloadStatus::Completed),
        ];
        let tip = tooltip(&list);
        assert!(tip.starts_with("rustdm · 2 downloading · 1.5"), "{tip}");
        assert!(tip.ends_with(" · 1 waiting for you"), "{tip}");
    }

    #[test]
    fn only_a_change_to_finished_or_failed_makes_a_note() {
        let mut watcher = Watcher::default();
        assert!(
            watcher
                .look(&[summary("dl_1", DownloadStatus::Completed)])
                .is_empty(),
            "the first look only remembers"
        );
        assert!(watcher
            .look(&[
                summary("dl_1", DownloadStatus::Completed),
                summary("dl_2", DownloadStatus::Active)
            ])
            .is_empty());
        let failed = DownloadSummary {
            error_message: Some("link needs sign-in (HTTP 401)".into()),
            ..summary("dl_2", DownloadStatus::Failed)
        };
        let notes = watcher.look(&[summary("dl_1", DownloadStatus::Completed), failed]);
        assert_eq!(
            notes,
            vec![Note {
                title: "Download failed".into(),
                text: "dl_2.bin: link needs sign-in (HTTP 401)".into(),
                failed: true,
                opens_rustdm: false,
            }]
        );
        let mut watcher = Watcher::default();
        watcher.look(&[summary("dl_5", DownloadStatus::Active)]);
        let done = watcher.look(&[summary("dl_5", DownloadStatus::Completed)]);
        assert_eq!(done[0].title, "Downloaded");
        assert_eq!(done[0].text, "dl_5.bin");
    }

    #[test]
    fn a_newer_rustdm_makes_one_note_that_opens_the_dashboard() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let mut watcher = UpdateWatcher::new(dir.path().to_path_buf(), start);
        assert_eq!(watcher.look(start), None, "nothing found yet");

        let newer = crate::update::Release {
            version: "99.0.0".into(),
            notes: String::new(),
        };
        crate::update::UpdateState {
            newer: Some(newer),
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        assert_eq!(watcher.look(start + POLL_EVERY), None, "not every poll");
        let note = watcher.look(start + UPDATE_LOOK_EVERY).unwrap();
        assert_eq!(note.title, "rustdm 99.0.0 is out");
        assert!(note.opens_rustdm);
        assert_eq!(watcher.look(start + UPDATE_LOOK_EVERY * 2), None, "once");
    }

    #[test]
    fn pause_all_and_resume_all_pick_their_downloads() {
        let list = [
            summary("dl_1", DownloadStatus::Active),
            summary("dl_2", DownloadStatus::Queued),
            summary("dl_3", DownloadStatus::Paused),
            summary("dl_4", DownloadStatus::Waiting),
            summary("dl_5", DownloadStatus::Completed),
        ];
        assert_eq!(targets(&list, Command::PauseAll), vec!["dl_1", "dl_2"]);
        assert_eq!(targets(&list, Command::ResumeAll), vec!["dl_3"]);
    }

    #[test]
    fn a_daemon_on_its_own_pipe_gets_no_tray() {
        // Nothing starts, and nothing panics, off the usual pipe or off Windows.
        start_beside_daemon(&IpcEndpoint::from_arg("some-test-pipe"));
    }
}
