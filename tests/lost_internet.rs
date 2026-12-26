//! Downloads that lose the internet wait for it and go on by themselves.

use rustdm::daemon::internet::Internet;
use rustdm::daemon::task::MAX_AUTO_RETRIES;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{AddDownloadParams, DownloadStatus, DownloadSummary};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

/// A core whose internet is there while the switch is on.
fn core_with_internet(there: bool) -> (DaemonCore, Arc<AtomicBool>) {
    let switch = Arc::new(AtomicBool::new(there));
    let core = DaemonCore::new().with_internet(Internet::Pretend(Arc::clone(&switch)));
    (core, switch)
}

fn add(core: &DaemonCore, server: &TestServer, dir: &Path) -> String {
    let params = AddDownloadParams {
        url: server.url().join("/file.bin").unwrap().to_string(),
        destination: Some(dir.to_path_buf()),
        ..Default::default()
    };
    core.add_download(params).unwrap().id
}

async fn wait_for(core: &DaemonCore, id: &str, status: DownloadStatus) -> DownloadSummary {
    let deadline = Instant::now() + WAIT;
    loop {
        let summary = core.get_status(id).unwrap();
        if summary.status == status {
            return summary;
        }
        assert!(Instant::now() < deadline, "{id} is {summary:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Start the planned retry of `id` now.
fn retry_now(core: &DaemonCore, id: &str) {
    core.state.lock().unwrap().downloads[id]
        .lock()
        .unwrap()
        .retry_at = Some(Instant::now());
    core.retry_due_downloads();
}

fn fails_once() -> Mode {
    Mode::FailThenOk {
        status: 500,
        times: 1,
        retry_after: None,
    }
}

#[tokio::test]
async fn a_download_goes_on_by_itself_when_the_internet_is_back() {
    let body = pattern_bytes(64 * 1024);
    let server = TestServer::start(body.clone(), fails_once()).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, internet) = core_with_internet(false);
    let id = add(&core, &server, dir.path());
    wait_for(&core, &id, DownloadStatus::Retrying).await;

    core.look_for_internet().await;
    let waiting = core.get_status(&id).unwrap();
    assert_eq!(waiting.status, DownloadStatus::Retrying);
    assert_eq!(
        waiting.error_message.as_deref(),
        Some("No internet connection; continues by itself when it's back")
    );
    core.look_for_internet().await;
    core.retry_due_downloads();
    let still = core.get_status(&id).unwrap().status;
    assert_eq!(still, DownloadStatus::Retrying, "still gone");

    internet.store(true, Ordering::SeqCst);
    core.look_for_internet().await;
    let done = wait_for(&core, &id, DownloadStatus::Completed).await;
    assert_eq!(std::fs::read(dir.path().join("file.bin")).unwrap(), body);
    assert_eq!(done.error_message, None);
}

#[tokio::test]
async fn time_without_internet_does_not_use_up_the_tries() {
    let server = TestServer::start(pattern_bytes(1024), Mode::Status(500)).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, internet) = core_with_internet(false);
    let id = add(&core, &server, dir.path());
    for _ in 0..=MAX_AUTO_RETRIES {
        wait_for(&core, &id, DownloadStatus::Retrying).await;
        core.look_for_internet().await;
        retry_now(&core, &id);
    }

    // With the internet back it is the server's fault, and that ends.
    internet.store(true, Ordering::SeqCst);
    wait_for(&core, &id, DownloadStatus::Retrying).await;
    for _ in 0..MAX_AUTO_RETRIES {
        let retrying = wait_for(&core, &id, DownloadStatus::Retrying).await;
        core.look_for_internet().await;
        let message = retrying.error_message.unwrap();
        assert!(message.contains(" of 5 in "), "{message}");
        retry_now(&core, &id);
    }
    wait_for(&core, &id, DownloadStatus::Failed).await;
}

#[tokio::test]
async fn a_paused_download_stays_paused_when_the_internet_is_back() {
    let server = TestServer::start(pattern_bytes(1024), fails_once()).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, internet) = core_with_internet(false);
    let id = add(&core, &server, dir.path());
    wait_for(&core, &id, DownloadStatus::Retrying).await;
    core.look_for_internet().await;
    core.pause_download(&id).unwrap();

    internet.store(true, Ordering::SeqCst);
    core.look_for_internet().await;
    core.retry_due_downloads();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let status = core.get_status(&id).unwrap().status;
    assert_eq!(status, DownloadStatus::Paused);
}
