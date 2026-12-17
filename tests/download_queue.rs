use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::{DaemonCore, DaemonServer};
use rustdm::ipc::client::{ClientError, DaemonClient};
use rustdm::ipc::protocol::{
    AddDownloadParams, DownloadStatus, DownloadSummary, QueuePosition, SetLimitsParams,
    CODE_DOWNLOAD_NOT_FOUND, CODE_INVALID_PARAMS, CODE_OPERATION_IN_PROGRESS,
};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

fn next_test_endpoint() -> IpcEndpoint {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    IpcEndpoint::test_endpoint(&format!("queue_{}", id))
}

async fn serve(core: DaemonCore) -> (DaemonClient, tokio::task::JoinHandle<()>) {
    let endpoint = next_test_endpoint();
    let server = DaemonServer::bind_with_core(&endpoint, core)
        .await
        .expect("bind daemon");
    let task = tokio::spawn(async move {
        server.run().await.unwrap();
    });
    let client = DaemonClient::connect(&endpoint).await.expect("connect");
    (client, task)
}

fn add_params(mock: &TestServer, name: &str, dir: &Path) -> AddDownloadParams {
    AddDownloadParams {
        url: mock.url().join(name).unwrap().to_string(),
        destination: Some(dir.to_path_buf()),
        filename: Some(name.to_string()),
        connections: Some(1),
        max_bytes_per_sec: None,
        context: None,
        quality: None,
        added_by: None,
        choice_id: None,
        page: None,
        ..Default::default()
    }
}

fn limits(max_active: Option<usize>, max_bytes_per_sec: Option<u64>) -> SetLimitsParams {
    SetLimitsParams {
        max_active,
        max_bytes_per_sec,
        ..Default::default()
    }
}

async fn sorted_list(client: &mut DaemonClient) -> Vec<DownloadSummary> {
    let mut list = client.list().await.expect("list");
    list.sort_by_key(|d| d.id[3..].parse::<u64>().unwrap());
    list
}

async fn wait_until_all_completed(client: &mut DaemonClient) {
    let start = Instant::now();
    loop {
        let list = client.list().await.expect("list");
        if list.iter().all(|d| d.status == DownloadStatus::Completed) {
            return;
        }
        assert!(
            start.elapsed() < WAIT_TIMEOUT,
            "downloads did not finish: {list:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn expect_rpc_code<T: std::fmt::Debug>(result: Result<T, ClientError>, code: i32) {
    match result {
        Err(ClientError::Rpc(err)) => assert_eq!(err.code, code, "{err:?}"),
        other => panic!("expected RPC error {code}, got {other:?}"),
    }
}

#[tokio::test]
async fn queue_runs_at_most_max_active_downloads_in_order() {
    let body = pattern_bytes(256 * 1024);
    let mock = TestServer::start(
        body.clone(),
        Mode::Throttle {
            bytes_per_sec: 512 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    client.set_limits(limits(Some(1), None)).await.unwrap();

    for name in ["a.bin", "b.bin", "c.bin"] {
        client
            .add(add_params(&mock, name, dir.path()))
            .await
            .unwrap();
    }
    let statuses: Vec<_> = sorted_list(&mut client)
        .await
        .iter()
        .map(|d| d.status)
        .collect();
    assert_eq!(
        statuses,
        vec![
            DownloadStatus::Active,
            DownloadStatus::Queued,
            DownloadStatus::Queued
        ]
    );

    let mut finish_order = Vec::new();
    let start = Instant::now();
    while finish_order.len() < 3 {
        let list = sorted_list(&mut client).await;
        let active = list
            .iter()
            .filter(|d| d.status == DownloadStatus::Active)
            .count();
        assert!(active <= 1, "more than one active download: {list:?}");
        for d in &list {
            if d.status == DownloadStatus::Completed && !finish_order.contains(&d.id) {
                finish_order.push(d.id.clone());
            }
        }
        assert!(start.elapsed() < WAIT_TIMEOUT, "queue stalled: {list:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(finish_order, vec!["dl_1", "dl_2", "dl_3"]);
    for name in ["a.bin", "b.bin", "c.bin"] {
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), body);
    }
}

#[tokio::test]
async fn bandwidth_limit_caps_the_combined_speed_of_all_downloads() {
    let body = pattern_bytes(192 * 1024);
    let mock = TestServer::start(body.clone(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let set = client
        .set_limits(limits(None, Some(128 * 1024)))
        .await
        .unwrap();
    assert_eq!(set.max_bytes_per_sec, 128 * 1024);

    let start = Instant::now();
    client
        .add(add_params(&mock, "x.bin", dir.path()))
        .await
        .unwrap();
    client
        .add(add_params(&mock, "y.bin", dir.path()))
        .await
        .unwrap();
    wait_until_all_completed(&mut client).await;

    // 384 KiB at 128 KiB/s with a one-second burst needs at least two seconds.
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(1800),
        "finished in {elapsed:?}"
    );
    assert_eq!(std::fs::read(dir.path().join("x.bin")).unwrap(), body);
    assert_eq!(std::fs::read(dir.path().join("y.bin")).unwrap(), body);
}

#[tokio::test]
async fn set_limits_rejects_values_out_of_range() {
    let (mut client, _server) = serve(DaemonCore::new()).await;

    expect_rpc_code(
        client.set_limits(limits(Some(0), None)).await,
        CODE_INVALID_PARAMS,
    );
    expect_rpc_code(
        client.set_limits(limits(None, Some(1))).await,
        CODE_INVALID_PARAMS,
    );

    let unlimited = client.set_limits(limits(Some(5), Some(0))).await.unwrap();
    assert_eq!(unlimited.max_active, 5);
    assert_eq!(unlimited.max_bytes_per_sec, 0);
    assert_eq!(client.get_limits().await.unwrap(), unlimited);
}

#[tokio::test]
async fn queued_downloads_can_be_paused_and_removed_but_running_ones_cannot_be_removed() {
    let mock = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 128 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    client.set_limits(limits(Some(1), None)).await.unwrap();

    let running = client
        .add(add_params(&mock, "r.bin", dir.path()))
        .await
        .unwrap();
    let queued = client
        .add(add_params(&mock, "q.bin", dir.path()))
        .await
        .unwrap();
    assert_eq!(queued.status, DownloadStatus::Queued);

    let paused = client.pause(&queued.id).await.unwrap();
    assert_eq!(paused.status, DownloadStatus::Paused);

    expect_rpc_code(client.remove(&running.id).await, CODE_OPERATION_IN_PROGRESS);
    client.remove(&queued.id).await.unwrap();
    expect_rpc_code(client.status(&queued.id).await, CODE_DOWNLOAD_NOT_FOUND);
    assert_eq!(client.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn cancel_with_delete_removes_partial_files() {
    let mock = TestServer::start(
        pattern_bytes(2 * 1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 256 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;

    let added = client
        .add(add_params(&mock, "gone.bin", dir.path()))
        .await
        .unwrap();
    let start = Instant::now();
    while client.status(&added.id).await.unwrap().downloaded_bytes == 0 {
        assert!(start.elapsed() < WAIT_TIMEOUT, "download never started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let cancelled = client.cancel(&added.id, true).await.unwrap();
    assert_eq!(cancelled.status, DownloadStatus::Cancelled);

    let start = Instant::now();
    while std::fs::read_dir(dir.path()).unwrap().next().is_some() {
        assert!(
            start.elapsed() < WAIT_TIMEOUT,
            "partial files left behind: {:?}",
            std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn queue_and_limits_survive_a_daemon_restart() {
    let body = pattern_bytes(1024 * 1024);
    let mock = TestServer::start(
        body.clone(),
        Mode::Throttle {
            bytes_per_sec: 512 * 1024,
        },
    )
    .await;
    let data = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();

    // First daemon: one running, one queued, one paused by the user.
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let (mut client, server) = serve(core.clone()).await;
    client.set_limits(limits(Some(1), None)).await.unwrap();
    let a = client
        .add(add_params(&mock, "a.bin", dir.path()))
        .await
        .unwrap();
    let b = client
        .add(add_params(&mock, "b.bin", dir.path()))
        .await
        .unwrap();
    let c = client
        .add(add_params(&mock, "c.bin", dir.path()))
        .await
        .unwrap();
    client.pause(&c.id).await.unwrap();

    let start = Instant::now();
    while client.status(&a.id).await.unwrap().downloaded_bytes == 0 {
        assert!(start.elapsed() < WAIT_TIMEOUT, "download never started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.shutdown().await.unwrap();
    server.await.unwrap();
    assert!(core.wait_until_settled(Duration::from_secs(10)).await);
    assert!(data.path().join("queue.json").exists());

    // Second daemon: interrupted and queued downloads come back queued, the paused one stays paused.
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let restored: Vec<_> = {
        let mut list = core.list_downloads();
        list.sort_by_key(|d| d.id.clone());
        list.into_iter().map(|d| (d.id, d.status)).collect()
    };
    assert_eq!(
        restored,
        vec![
            (a.id.clone(), DownloadStatus::Queued),
            (b.id.clone(), DownloadStatus::Queued),
            (c.id.clone(), DownloadStatus::Paused),
        ]
    );

    let (mut client, _server) = serve(core).await;
    assert_eq!(client.get_limits().await.unwrap().max_active, 1);
    client.remove(&c.id).await.unwrap();
    wait_until_all_completed(&mut client).await;
    assert_eq!(std::fs::read(dir.path().join("a.bin")).unwrap(), body);
    assert_eq!(std::fs::read(dir.path().join("b.bin")).unwrap(), body);

    // New ids continue after the restored ones.
    let d = client
        .add(add_params(&mock, "d.bin", dir.path()))
        .await
        .unwrap();
    assert_eq!(d.id, "dl_4");
}

fn ids(list: &[DownloadSummary]) -> Vec<&str> {
    list.iter().map(|d| d.id.as_str()).collect()
}

async fn wait_for<F>(client: &mut DaemonClient, what: &str, mut done: F) -> Vec<DownloadSummary>
where
    F: FnMut(&[DownloadSummary]) -> bool,
{
    let start = Instant::now();
    loop {
        let list = client.list().await.expect("list");
        if done(&list) {
            return list;
        }
        assert!(start.elapsed() < WAIT_TIMEOUT, "{what}: {list:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn status_of(list: &[DownloadSummary], id: &str) -> DownloadStatus {
    list.iter().find(|d| d.id == id).expect("listed").status
}

#[tokio::test]
async fn lowering_max_active_sends_the_last_running_downloads_back_to_the_queue() {
    let body = pattern_bytes(512 * 1024);
    let mock = TestServer::start(
        body.clone(),
        Mode::Throttle {
            bytes_per_sec: 256 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;

    for name in ["a.bin", "b.bin", "c.bin"] {
        client
            .add(add_params(&mock, name, dir.path()))
            .await
            .unwrap();
    }
    wait_for(&mut client, "all three never started", |list| {
        list.iter().all(|d| d.downloaded_bytes > 0)
    })
    .await;

    client.set_limits(limits(Some(1), None)).await.unwrap();
    let list = wait_for(&mut client, "extras were not requeued", |list| {
        status_of(list, "dl_2") == DownloadStatus::Queued
            && status_of(list, "dl_3") == DownloadStatus::Queued
    })
    .await;
    assert_eq!(status_of(&list, "dl_1"), DownloadStatus::Active);

    // They pick up where they stopped once a slot frees up.
    wait_until_all_completed(&mut client).await;
    for name in ["a.bin", "b.bin", "c.bin"] {
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), body);
    }
}

#[tokio::test]
async fn moved_downloads_are_listed_and_started_in_their_new_order() {
    let mock = TestServer::start(
        pattern_bytes(256 * 1024),
        Mode::Throttle {
            bytes_per_sec: 512 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    client.set_limits(limits(Some(1), None)).await.unwrap();
    for name in ["a.bin", "b.bin", "c.bin", "d.bin"] {
        client
            .add(add_params(&mock, name, dir.path()))
            .await
            .unwrap();
    }

    client
        .move_download("dl_4", QueuePosition::Top)
        .await
        .unwrap();
    client
        .move_download("dl_2", QueuePosition::Down)
        .await
        .unwrap();
    client
        .move_download("dl_1", QueuePosition::Bottom)
        .await
        .unwrap();
    client
        .move_download("dl_3", QueuePosition::Up)
        .await
        .unwrap();
    let list = client.list().await.unwrap();
    assert_eq!(ids(&list), vec!["dl_3", "dl_4", "dl_2", "dl_1"]);

    expect_rpc_code(
        client.move_download("dl_9", QueuePosition::Up).await,
        CODE_DOWNLOAD_NOT_FOUND,
    );

    // dl_1 was already running; after it the queue follows the new order.
    let mut started = Vec::new();
    let start = Instant::now();
    while started.len() < 4 {
        for d in client.list().await.unwrap() {
            let begun = d.status != DownloadStatus::Queued;
            if begun && !started.contains(&d.id) {
                started.push(d.id.clone());
            }
        }
        assert!(
            start.elapsed() < WAIT_TIMEOUT,
            "queue stalled at {started:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(started, vec!["dl_1", "dl_3", "dl_4", "dl_2"]);
}

#[tokio::test]
async fn a_per_download_speed_cap_slows_only_that_download() {
    let body = pattern_bytes(160 * 1024);
    let mock = TestServer::start(body.clone(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;

    let slow = client
        .add(AddDownloadParams {
            max_bytes_per_sec: Some(64 * 1024),
            context: None,
            ..add_params(&mock, "slow.bin", dir.path())
        })
        .await
        .unwrap();
    assert_eq!(slow.max_bytes_per_sec, 64 * 1024);
    let start = Instant::now();
    let fast = client
        .add(add_params(&mock, "fast.bin", dir.path()))
        .await
        .unwrap();
    assert_eq!(fast.max_bytes_per_sec, 0);

    wait_for(&mut client, "uncapped download never finished", |list| {
        status_of(list, &fast.id) == DownloadStatus::Completed
    })
    .await;
    assert_ne!(
        client.status(&slow.id).await.unwrap().status,
        DownloadStatus::Completed,
        "the capped download should still be running"
    );
    wait_until_all_completed(&mut client).await;

    // 160 KiB at 64 KiB/s with a one-second burst needs at least 1.5 s.
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(1400),
        "finished in {elapsed:?}"
    );
    assert_eq!(std::fs::read(dir.path().join("slow.bin")).unwrap(), body);
}

#[tokio::test]
async fn speed_caps_can_be_changed_and_are_validated() {
    let mock = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 128 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "cap.bin", dir.path()))
        .await
        .unwrap();

    let capped = client
        .set_download_speed(&added.id, 32 * 1024)
        .await
        .unwrap();
    assert_eq!(capped.max_bytes_per_sec, 32 * 1024);
    assert_eq!(
        client.status(&added.id).await.unwrap().max_bytes_per_sec,
        32 * 1024
    );
    let uncapped = client.set_download_speed(&added.id, 0).await.unwrap();
    assert_eq!(uncapped.max_bytes_per_sec, 0);

    expect_rpc_code(
        client.set_download_speed(&added.id, 1).await,
        CODE_INVALID_PARAMS,
    );
    expect_rpc_code(
        client.set_download_speed("dl_9", 0).await,
        CODE_DOWNLOAD_NOT_FOUND,
    );
    expect_rpc_code(
        client
            .add(AddDownloadParams {
                max_bytes_per_sec: Some(1),
                context: None,
                ..add_params(&mock, "bad.bin", dir.path())
            })
            .await,
        CODE_INVALID_PARAMS,
    );
}

#[tokio::test]
async fn queue_order_and_speed_caps_survive_a_daemon_restart() {
    let mock = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await;
    let data = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();

    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let (mut client, server) = serve(core.clone()).await;
    client.set_limits(limits(Some(1), None)).await.unwrap();
    for name in ["a.bin", "b.bin", "c.bin"] {
        let added = client
            .add(add_params(&mock, name, dir.path()))
            .await
            .unwrap();
        client.pause(&added.id).await.unwrap();
    }
    client
        .move_download("dl_3", QueuePosition::Top)
        .await
        .unwrap();
    client.set_download_speed("dl_2", 48 * 1024).await.unwrap();
    client.shutdown().await.unwrap();
    server.await.unwrap();
    assert!(core.wait_until_settled(Duration::from_secs(10)).await);

    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let restored = core.list_downloads();
    assert_eq!(ids(&restored), vec!["dl_3", "dl_1", "dl_2"]);
    assert_eq!(restored[2].max_bytes_per_sec, 48 * 1024);
}

#[tokio::test]
async fn a_download_that_hits_server_trouble_retries_by_itself() {
    let body = pattern_bytes(64 * 1024);
    // The first request (the size probe) gets a 500.
    let mock = TestServer::start(
        body.clone(),
        Mode::FailThenOk {
            status: 500,
            times: 1,
            retry_after: None,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "retry.bin", dir.path()))
        .await
        .unwrap();

    let list = wait_for(&mut client, "never went to retrying", |list| {
        status_of(list, &added.id) == DownloadStatus::Retrying
    })
    .await;
    let message = list[0].error_message.clone().unwrap_or_default();
    assert!(message.contains("retry 1 of 5"), "{message}");

    wait_for(&mut client, "the retry never completed", |list| {
        status_of(list, &added.id) == DownloadStatus::Completed
    })
    .await;
    assert_eq!(std::fs::read(dir.path().join("retry.bin")).unwrap(), body);
}

#[tokio::test]
async fn pausing_a_download_that_waits_to_retry_stops_the_retry() {
    let mock = TestServer::start(pattern_bytes(1024), Mode::Status(500)).await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "never.bin", dir.path()))
        .await
        .unwrap();
    wait_for(&mut client, "never went to retrying", |list| {
        status_of(list, &added.id) == DownloadStatus::Retrying
    })
    .await;

    let paused = client.pause(&added.id).await.unwrap();
    assert_eq!(paused.status, DownloadStatus::Paused);
    // Past the first retry delay it is still paused.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(
        client.status(&added.id).await.unwrap().status,
        DownloadStatus::Paused
    );
}

#[tokio::test]
async fn a_requested_file_name_cannot_leave_the_download_folder() {
    let body = pattern_bytes(4096);
    let mock = TestServer::start(body.clone(), Mode::Normal).await;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("inside");
    std::fs::create_dir(&dir).unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;

    let added = client
        .add(AddDownloadParams {
            filename: Some("../{downloads}/escaped.bin".to_string()),
            ..add_params(&mock, "x.bin", &dir)
        })
        .await
        .unwrap();
    let list = wait_for(&mut client, "never finished", |list| {
        status_of(list, &added.id) == DownloadStatus::Completed
    })
    .await;

    let saved = &list[0].destination;
    assert_eq!(saved.parent(), Some(dir.as_path()), "saved at {saved:?}");
    assert_eq!(std::fs::read(saved).unwrap(), body);
    assert!(!root.path().join("escaped.bin").exists());

    expect_rpc_code(
        client
            .add(AddDownloadParams {
                filename: Some("..".to_string()),
                ..add_params(&mock, "y.bin", &dir)
            })
            .await,
        CODE_INVALID_PARAMS,
    );
}

#[tokio::test]
async fn a_cancelled_download_can_be_resumed_from_its_partial_file() {
    let body = pattern_bytes(512 * 1024);
    let mock = TestServer::start(
        body.clone(),
        Mode::Throttle {
            bytes_per_sec: 256 * 1024,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "again.bin", dir.path()))
        .await
        .unwrap();
    wait_for(&mut client, "never started", |list| {
        list[0].downloaded_bytes > 0
    })
    .await;
    client.cancel(&added.id, false).await.unwrap();

    // While the engine is still stopping, resume is refused; then it is accepted.
    let start = Instant::now();
    let resumed = loop {
        match client.resume(&added.id).await {
            Ok(summary) => break summary,
            Err(e) => expect_rpc_code(Err::<(), _>(e), CODE_OPERATION_IN_PROGRESS),
        }
        assert!(start.elapsed() < WAIT_TIMEOUT, "resume never accepted");
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert_ne!(resumed.status, DownloadStatus::Cancelled);
    assert!(
        resumed.downloaded_bytes > 0,
        "kept the bytes already on disk"
    );

    wait_until_all_completed(&mut client).await;
    assert_eq!(std::fs::read(dir.path().join("again.bin")).unwrap(), body);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_overall_cap_is_shared_fairly_between_downloads() {
    const MIB: u64 = 1024 * 1024;
    let mock = TestServer::start(
        pattern_bytes(64 * MIB),
        Mode::Throttle {
            bytes_per_sec: 4 * MIB,
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    client
        .set_limits(limits(None, Some(3 * MIB)))
        .await
        .unwrap();

    // Started at different times and with different connection counts.
    for (name, connections) in [("a.bin", 8), ("b.bin", 1), ("c.bin", 4)] {
        client
            .add(AddDownloadParams {
                connections: Some(connections),
                ..add_params(&mock, name, dir.path())
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
    }

    tokio::time::sleep(Duration::from_secs(3)).await;
    let before = downloaded(&mut client).await;
    let started = Instant::now();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = downloaded(&mut client).await;
    let secs = started.elapsed().as_secs_f64();

    let rates: Vec<f64> = before
        .iter()
        .zip(&after)
        .map(|(b, a)| (a - b) as f64 / secs / MIB as f64)
        .collect();
    // Fair is judged against what the three got together: a busy test machine
    // (Windows CI runs this file's tests side by side) may not reach the cap,
    // but the cap must still be split evenly. One shared bucket, the bug this
    // guards against, gave about 1.85, 0.23 and 0.92 MiB/s here: shares
    // from 0.27 to 1.85 times even. A busy Windows runner gave 0.66 to 1.22
    // times even with the fix in place, so 0.6 to 1.4 tells the two apart.
    let total: f64 = rates.iter().sum();
    let even = total / rates.len() as f64;
    assert!(
        total >= 1.0,
        "the downloads barely moved: {rates:.2?} MiB/s"
    );
    for rate in &rates {
        assert!(
            (even * 0.6..=even * 1.4).contains(rate),
            "each should get about a third of {total:.2} MiB/s, got {rates:.2?} MiB/s"
        );
        assert!(
            *rate <= 1.35,
            "a share went over 1 MiB/s: {rates:.2?} MiB/s"
        );
    }
}

/// Bytes each download has, in queue order.
async fn downloaded(client: &mut DaemonClient) -> Vec<u64> {
    let list = client.list().await.unwrap();
    list.iter().map(|d| d.downloaded_bytes).collect()
}
