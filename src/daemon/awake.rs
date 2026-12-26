//! Keeps the computer from falling asleep by itself while there is something
//! to download. Pressing Sleep, closing the lid or shutting down still works.

use super::core::DaemonCore;
use crate::ipc::protocol::{DownloadStatus, DownloadSummary, UnpackState};
use crate::when::now_unix;
use std::io;
use std::time::{Duration, Instant};

/// A start planned within this time keeps the computer awake: tonight's
/// downloads, not next week's.
const PLANNED_WITHIN_SECS: u64 = 12 * 60 * 60;
const CHECK_EVERY: Duration = Duration::from_secs(5);

/// True while `d` is being worked on, or will start by itself soon.
fn needs_it(d: &DownloadSummary, now: u64) -> bool {
    let start_at = d.schedule.and_then(|s| s.start_at);
    match d.status {
        DownloadStatus::Active | DownloadStatus::Pausing | DownloadStatus::Retrying => true,
        DownloadStatus::Queued => start_at.is_none_or(|at| at <= now + PLANNED_WITHIN_SECS),
        _ => matches!(d.unpack, Some(UnpackState::Running { .. })),
    }
}

/// True while `d` gets somewhere without the internet: it is unpacked, or
/// comes from the home network.
fn goes_on_offline(d: &DownloadSummary) -> bool {
    matches!(d.unpack, Some(UnpackState::Running { .. }))
        || (d.status == DownloadStatus::Active && d.speed_bps > 0)
}

impl DaemonCore {
    /// True when the computer should not fall asleep by itself.
    pub fn needs_the_computer(&self, now: u64) -> bool {
        self.needs_it_at(now, Instant::now())
    }

    fn needs_it_at(&self, now: u64, at: Instant) -> bool {
        if !self.get_defaults().keep_awake {
            return false;
        }
        let long_offline = {
            let state = self.state.lock().unwrap();
            let mut tasks = state.downloads.values();
            tasks.any(|t| t.lock().unwrap().may_sleep_offline(at))
        };
        self.list_downloads()
            .iter()
            .any(|d| needs_it(d, now) && (!long_offline || goes_on_offline(d)))
    }
}

/// Hold the computer awake whenever `core` needs it, until this task ends.
pub(super) async fn keep(core: DaemonCore) {
    let mut held: Option<Awake> = None;
    let mut refused = false;
    loop {
        tokio::time::sleep(CHECK_EVERY).await;
        if !core.needs_the_computer(now_unix()) {
            if held.take().is_some() {
                tracing::info!("the computer may fall asleep again");
            }
            continue;
        }
        if refused || held.as_mut().is_some_and(Awake::still_holds) {
            continue;
        }
        // Lost, or not asked for yet. A system that refuses is asked only once.
        let lost = held.take().is_some();
        match Awake::hold() {
            Ok(awake) if !lost => {
                tracing::info!("keeping the computer awake for downloads");
                held = Some(awake);
            }
            Ok(_) => {
                refused = true;
                tracing::warn!("the system doesn't let rustdm keep the computer awake");
            }
            Err(e) => {
                refused = true;
                tracing::warn!("cannot keep the computer awake: {e}");
            }
        }
    }
}

/// While this lives, the computer doesn't fall asleep by itself.
#[cfg(windows)]
struct Awake {
    /// Dropped with this: the thread then lets go and ends.
    _until: std::sync::mpsc::Sender<()>,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

#[cfg(windows)]
impl Awake {
    /// The request belongs to the thread that makes it, so it gets its own.
    fn hold() -> io::Result<Self> {
        const ES_CONTINUOUS: u32 = 0x8000_0000;
        const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

        let (until, ended) = std::sync::mpsc::channel::<()>();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("keep-awake".to_string())
            .spawn(move || {
                // SAFETY: takes flags only; it returns 0 when it refuses.
                let taken = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = tell.send(taken != 0);
                // Returns once `until` is dropped.
                let _ = ended.recv();
                // SAFETY: as above.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            })?;
        match told.recv() {
            Ok(true) => Ok(Self { _until: until }),
            _ => Err(io::Error::other("Windows refused")),
        }
    }

    fn still_holds(&mut self) -> bool {
        true
    }
}

/// While this lives, the computer doesn't fall asleep by itself: a
/// `systemd-inhibit` that holds the lock until its input closes, so it also
/// lets go when rdmd is killed.
#[cfg(unix)]
struct Awake {
    inhibitor: std::process::Child,
}

#[cfg(unix)]
impl Awake {
    fn hold() -> io::Result<Self> {
        use std::process::{Command, Stdio};
        Command::new("systemd-inhibit")
            .args(["--what=idle", "--mode=block", "--who=rustdm"])
            .args(["--why=Downloads are running or planned", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|inhibitor| Self { inhibitor })
    }

    fn still_holds(&mut self) -> bool {
        matches!(self.inhibitor.try_wait(), Ok(None))
    }
}

#[cfg(unix)]
impl Drop for Awake {
    fn drop(&mut self) {
        // `wait` closes its input first, which ends `cat` and the lock.
        if let Err(e) = self.inhibitor.wait() {
            tracing::warn!("cannot end systemd-inhibit: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::Schedule;

    const NOW: u64 = 1_000_000;

    fn d(status: DownloadStatus, start_at: Option<u64>) -> DownloadSummary {
        DownloadSummary {
            status,
            schedule: start_at.map(|at| Schedule {
                start_at: Some(at),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn only_work_that_goes_on_by_itself_needs_the_computer() {
        for status in [
            DownloadStatus::Active,
            DownloadStatus::Retrying,
            DownloadStatus::Queued,
        ] {
            assert!(needs_it(&d(status, None), NOW), "{status:?}");
        }
        for status in [
            DownloadStatus::Paused,
            DownloadStatus::Completed,
            DownloadStatus::Failed,
            DownloadStatus::Waiting,
            DownloadStatus::Choosing,
        ] {
            assert!(!needs_it(&d(status, None), NOW), "{status:?}");
        }
    }

    #[test]
    fn a_start_within_12_hours_needs_it_and_a_later_one_does_not() {
        let at = |secs| d(DownloadStatus::Queued, Some(NOW + secs));
        assert!(needs_it(&at(PLANNED_WITHIN_SECS), NOW));
        assert!(!needs_it(&at(PLANNED_WITHIN_SECS + 1), NOW));
    }

    #[tokio::test]
    async fn after_half_an_hour_without_internet_the_computer_may_sleep() {
        use crate::daemon::internet::Internet;
        use crate::testing::{Mode, TestServer};
        use std::sync::atomic::{AtomicBool, Ordering};
        let there = std::sync::Arc::new(AtomicBool::new(false));
        let server = TestServer::start(vec![0; 1024], Mode::Status(500)).await;
        let dir = tempfile::tempdir().unwrap();
        let core = DaemonCore::new().with_internet(Internet::Pretend(there.clone()));
        let params = crate::ipc::protocol::AddDownloadParams {
            url: server.url().to_string(),
            destination: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let id = core.add_download(params).unwrap().id;
        while core.get_status(&id).unwrap().status != DownloadStatus::Retrying {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        core.look_for_internet().await;

        let after = |minutes: u64| Instant::now() + Duration::from_secs(minutes * 60);
        assert!(core.needs_it_at(NOW, after(29)));
        assert!(!core.needs_it_at(NOW, after(31)));
        // Paused, it has no say about the others.
        let offline = core.state.lock().unwrap().downloads[&id].clone();
        offline.lock().unwrap().status = DownloadStatus::Paused;
        assert!(!offline.lock().unwrap().may_sleep_offline(after(31)));
        offline.lock().unwrap().status = DownloadStatus::Retrying;
        there.store(true, Ordering::SeqCst);
        core.look_for_internet().await;
        assert!(core.needs_it_at(NOW, after(31)), "it goes on");
    }

    #[test]
    fn only_downloads_that_get_somewhere_count_without_internet() {
        let moving = DownloadSummary {
            speed_bps: 5_000,
            ..d(DownloadStatus::Active, None)
        };
        assert!(goes_on_offline(&moving));
        assert!(!goes_on_offline(&d(DownloadStatus::Active, None)));
        assert!(!goes_on_offline(&d(DownloadStatus::Retrying, None)));
        assert!(!goes_on_offline(&d(DownloadStatus::Queued, None)));
    }

    #[test]
    fn unpacking_needs_it() {
        let unpacking = DownloadSummary {
            unpack: Some(UnpackState::Running { percent: None }),
            ..d(DownloadStatus::Completed, None)
        };
        assert!(needs_it(&unpacking, NOW));
    }

    #[cfg(windows)]
    #[test]
    fn windows_agrees_to_stay_awake() {
        let mut awake = Awake::hold().expect("Windows takes the request");
        assert!(awake.still_holds());
    }
}
