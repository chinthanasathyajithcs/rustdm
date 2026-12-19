//! How the engine copes with bad networks, unusual servers, and missing folders.

use rustdm::engine::{
    build_client, build_client_with, download, resume, DownloadRequest, Outcome, Progress, Timeouts,
};
use rustdm::probe::Validator;
use rustdm::ranges::ByteRange;
use rustdm::state::{part_path, save_atomic, state_path, State, STATE_VERSION};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use rustdm::writer::PartFile;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// A client that gives up on a silent connection after 300 ms.
fn impatient_client() -> reqwest::Client {
    build_client_with(Timeouts {
        connect: Duration::from_secs(5),
        read: Duration::from_millis(300),
    })
}

fn request(srv: &TestServer, name: &str, template: &str, dir: &Path) -> DownloadRequest {
    DownloadRequest {
        url: srv.url().join(name).unwrap(),
        template: template.to_string(),
        file_name: None,
        downloads_dir: dir.to_path_buf(),
        connections: 1,
        progress: Arc::new(Progress::new()),
        cancel: None,
        max_request_bytes: None,
    }
}

fn completed_path(outcome: Outcome) -> std::path::PathBuf {
    match outcome {
        Outcome::Completed { path, .. } => path,
        other => panic!("expected completion, got {other:?}"),
    }
}

#[tokio::test]
async fn a_stalled_connection_is_dropped_and_reopened_until_the_file_is_done() {
    let body = pattern_bytes(256 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Stall { after: 96 * KIB }).await;
    let dir = tempfile::tempdir().unwrap();

    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        download(
            &impatient_client(),
            request(&srv, "stall.bin", "{downloads}/{name}", dir.path()),
        ),
    )
    .await
    .expect("the download hung on a silent connection")
    .unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
}

#[tokio::test]
async fn pause_takes_effect_while_a_connection_is_stalled() {
    let srv = TestServer::start(pattern_bytes(256 * KIB), Mode::Stall { after: 16 * KIB }).await;
    let dir = tempfile::tempdir().unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let progress = Arc::new(Progress::new());
    let req = DownloadRequest {
        progress: Arc::clone(&progress),
        cancel: Some(cancel_rx),
        ..request(&srv, "stall.bin", "{downloads}/{name}", dir.path())
    };
    // The default client waits 30 s before calling a connection stalled.
    let handle = tokio::spawn(async move { download(&build_client(), req).await });
    while progress.downloaded.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Ignoring the pause would wait out the 30 s stall timeout; a busy
    // Windows runner once took just over 1 s to pause, so allow 5.
    let paused_at = Instant::now();
    cancel_tx.send(true).unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("pause was ignored while the connection was silent")
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Outcome::Paused { .. }), "{outcome:?}");
    assert!(paused_at.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_connection_that_keeps_dropping_still_finishes_while_it_makes_progress() {
    let body = pattern_bytes(1024 * KIB);
    // Seven drops: more than the five attempts a connection gets without progress.
    let srv = TestServer::start(body.clone(), Mode::DropEvery { bytes: 128 * KIB }).await;
    let dir = tempfile::tempdir().unwrap();

    let outcome = download(
        &build_client(),
        request(&srv, "flaky.bin", "{downloads}/{name}", dir.path()),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
}

#[tokio::test]
async fn a_dropped_connection_that_was_making_progress_reconnects_at_once() {
    let body = pattern_bytes(1024 * KIB);
    // Seven drops; waiting a backoff after each would take several seconds.
    let srv = TestServer::start(body.clone(), Mode::DropEvery { bytes: 128 * KIB }).await;
    let dir = tempfile::tempdir().unwrap();

    let started = Instant::now();
    let outcome = download(
        &build_client(),
        request(&srv, "flaky.bin", "{downloads}/{name}", dir.path()),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "reconnecting took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_server_that_refuses_extra_connections_is_downloaded_with_the_ones_it_allows() {
    let body = pattern_bytes(8 * MIB);
    let srv = TestServer::start(
        body.clone(),
        Mode::ConnectionLimit {
            limit: 2,
            bytes_per_sec: 4 * MIB,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let req = DownloadRequest {
        connections: 8,
        ..request(&srv, "limited.bin", "{downloads}/{name}", dir.path())
    };

    // Two connections at 4 MiB/s each need about a second.
    let started = Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(30), download(&build_client(), req))
        .await
        .expect("the download hung")
        .expect("the download failed although two connections were allowed");
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
    // Room for a busy CI runner, which once took 4.3 s.
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn one_crawling_connection_does_not_hold_up_the_end_of_the_download() {
    let body = pattern_bytes(4 * MIB);
    // Four 1 MiB lanes; the fourth crawls at 128 KiB/s, which alone takes 8 s.
    let srv = TestServer::start(
        body.clone(),
        Mode::SlowEvery {
            every: 4,
            bytes_per_sec: 128 * KIB,
            fast_bytes_per_sec: None,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let req = DownloadRequest {
        connections: 4,
        ..request(&srv, "crawl.bin", "{downloads}/{name}", dir.path())
    };

    let started = Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(30), download(&build_client(), req))
        .await
        .expect("the download hung")
        .unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the crawling connection was left to finish alone: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn connections_that_turn_out_slow_one_after_another_are_overtaken_quickly() {
    let body = pattern_bytes(32 * MIB);
    // Every third connection crawls, the split-off pieces' connections included. All
    // fast, eight connections would need one second. Left alone, one crawler's 4 MiB
    // piece takes 32 s, so 10 s still catches a missed takeover while leaving room for
    // slow CI runners (Windows has taken 2.9 s and 5.9 s).
    let srv = TestServer::start(
        body.clone(),
        Mode::SlowEvery {
            every: 3,
            bytes_per_sec: 128 * KIB,
            fast_bytes_per_sec: Some(4 * MIB),
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let req = DownloadRequest {
        connections: 8,
        ..request(&srv, "crawlers.bin", "{downloads}/{name}", dir.path())
    };

    let started = Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(60), download(&build_client(), req))
        .await
        .expect("the download hung")
        .unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn missing_folders_in_the_output_path_are_created() {
    let body = pattern_bytes(64 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Normal).await;
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("not-yet").join("Downloads");

    let outcome = download(
        &build_client(),
        request(&srv, "nested.bin", "{downloads}/{host}/{name}", &downloads),
    )
    .await
    .unwrap();
    let path = completed_path(outcome);
    assert_eq!(path.parent().unwrap().parent().unwrap(), downloads);
    assert_eq!(std::fs::read(path).unwrap(), body);
}

#[tokio::test]
async fn a_folder_that_cannot_be_created_is_named_in_the_error() {
    let srv = TestServer::start(pattern_bytes(64 * KIB), Mode::Normal).await;
    let root = tempfile::tempdir().unwrap();
    let blocker = root.path().join("blocker");
    std::fs::write(&blocker, b"a file, not a folder").unwrap();

    let err = download(
        &build_client(),
        request(&srv, "x.bin", "{downloads}/{name}", &blocker.join("sub")),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains(&*blocker.to_string_lossy()), "{err}");
}

/// Leave `body[..have]` on disk as a paused download of `body`.
fn paused_download(
    srv: &TestServer,
    dir: &Path,
    body: &[u8],
    have: u64,
    total: u64,
) -> std::path::PathBuf {
    let output = dir.join("restart.bin");
    let part = PartFile::create(&part_path(&output), Some(body.len() as u64)).unwrap();
    part.write_at(0, &body[..have as usize]).unwrap();
    part.sync().unwrap();
    let url = srv.url().join("restart.bin").unwrap().to_string();
    let state = State {
        version: STATE_VERSION,
        url: url.clone(),
        final_url: url,
        total,
        validator: Validator {
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
        },
        completed: vec![ByteRange::new(0, have)],
        output,
        connections: Some(2),
    };
    let state_p = state_path(&state.output);
    save_atomic(&state_p, &state).unwrap();
    state_p
}

#[tokio::test]
async fn resume_starts_over_when_the_server_cannot_send_part_of_the_file() {
    let body = pattern_bytes(512 * KIB);
    let srv = TestServer::start(body.clone(), Mode::IgnoreRange).await;
    let dir = tempfile::tempdir().unwrap();
    let state_p = paused_download(&srv, dir.path(), &body, 128 * KIB, body.len() as u64);

    let outcome = resume(&build_client(), &state_p, None).await.unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
    assert!(!state_p.exists());
}

#[tokio::test]
async fn resume_starts_over_when_the_size_was_never_known() {
    let body = pattern_bytes(512 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Chunked).await;
    let dir = tempfile::tempdir().unwrap();
    let state_p = paused_download(&srv, dir.path(), &body, 128 * KIB, 0);

    let outcome = resume(&build_client(), &state_p, None).await.unwrap();
    assert_eq!(std::fs::read(completed_path(outcome)).unwrap(), body);
}

#[tokio::test]
async fn resume_still_refuses_a_file_that_really_changed() {
    let body = pattern_bytes(512 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let state_p = paused_download(&srv, dir.path(), &body, 128 * KIB, body.len() as u64 + 1);

    let err = resume(&build_client(), &state_p, None).await.unwrap_err();
    assert!(matches!(err, rustdm::error::Error::FileChanged), "{err:?}");
}

/// A server that accepts connections and never answers: the case where a
/// download's host has gone away mid-way. Connections stay open until the test ends.
async fn silent_server() -> url::Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    url::Url::parse(&format!("http://{addr}/silent.bin")).unwrap()
}

/// Longest a cancel may take to stop the engine.
const PROMPT_STOP: Duration = Duration::from_secs(2);

#[tokio::test]
async fn cancelling_while_the_server_never_answers_stops_a_new_download_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let req = DownloadRequest {
        url: silent_server().await,
        template: "{downloads}/{name}".to_string(),
        file_name: None,
        downloads_dir: dir.path().to_path_buf(),
        connections: 4,
        progress: Arc::new(Progress::new()),
        cancel: Some(cancel_rx),
        max_request_bytes: None,
    };
    let running = tokio::spawn(async move { download(&build_client(), req).await });
    tokio::time::sleep(Duration::from_millis(300)).await;

    let started = Instant::now();
    cancel_tx.send(true).unwrap();
    let result = tokio::time::timeout(PROMPT_STOP, running)
        .await
        .expect("the cancel waited on the silent server")
        .unwrap();
    assert!(
        matches!(result, Err(rustdm::error::Error::Cancelled)),
        "{result:?}"
    );
    assert!(started.elapsed() < PROMPT_STOP);
}

#[tokio::test]
async fn cancelling_while_the_server_never_answers_stops_a_resume_at_once() {
    let body = pattern_bytes(256 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let state_p = paused_download(&srv, dir.path(), &body, 64 * KIB, body.len() as u64);
    let silent = silent_server().await;
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let resuming = {
        let state_p = state_p.clone();
        tokio::spawn(async move {
            rustdm::engine::resume_with_options(
                &build_client(),
                &state_p,
                Some(silent),
                None,
                Some(cancel_rx),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;

    cancel_tx.send(true).unwrap();
    let result = tokio::time::timeout(PROMPT_STOP, resuming)
        .await
        .expect("the cancel waited on the silent server")
        .unwrap();
    assert!(
        matches!(result, Err(rustdm::error::Error::Cancelled)),
        "{result:?}"
    );
    assert!(state_p.exists(), "the paused download is left as it was");
}

fn last_retry(progress: &Progress) -> Option<rustdm::retry::RetryCause> {
    progress.last_retry.lock().unwrap().map(|note| note.cause)
}

#[tokio::test]
async fn a_busy_server_is_noted_as_the_reason_for_waiting() {
    let body = pattern_bytes(64 * KIB);
    let srv = TestServer::start(
        body.clone(),
        Mode::FailThenOk {
            status: 503,
            times: 1,
            retry_after: None,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let req = request(&srv, "busy.bin", "{downloads}/{name}", dir.path());
    let progress = Arc::clone(&req.progress);

    download(&build_client(), req).await.unwrap();
    assert_eq!(
        last_retry(&progress),
        Some(rustdm::retry::RetryCause::Busy { status: 503 })
    );
}

#[tokio::test]
async fn a_connection_that_went_silent_is_noted_as_dropped() {
    let body = pattern_bytes(256 * KIB);
    let srv = TestServer::start(body.clone(), Mode::Stall { after: 96 * KIB }).await;
    let dir = tempfile::tempdir().unwrap();
    let req = request(&srv, "stall.bin", "{downloads}/{name}", dir.path());
    let progress = Arc::clone(&req.progress);

    tokio::time::timeout(Duration::from_secs(20), download(&impatient_client(), req))
        .await
        .expect("the download hung on a silent connection")
        .unwrap();
    assert_eq!(
        last_retry(&progress),
        Some(rustdm::retry::RetryCause::Dropped)
    );
}

#[tokio::test]
async fn a_server_that_never_answers_is_noted_as_not_answering() {
    let dir = tempfile::tempdir().unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let progress = Arc::new(Progress::new());
    let req = DownloadRequest {
        url: silent_server().await,
        template: "{downloads}/{name}".to_string(),
        file_name: None,
        downloads_dir: dir.path().to_path_buf(),
        connections: 1,
        progress: Arc::clone(&progress),
        cancel: Some(cancel_rx),
        max_request_bytes: None,
    };
    let running = tokio::spawn(async move { download(&impatient_client(), req).await });

    // The probe's first attempt times out after 300 ms, then waits to try again.
    let deadline = Instant::now() + Duration::from_secs(5);
    while last_retry(&progress).is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cancel_tx.send(true).unwrap();
    let _ = running.await;
    assert_eq!(
        last_retry(&progress),
        Some(rustdm::retry::RetryCause::NoAnswer)
    );
}
