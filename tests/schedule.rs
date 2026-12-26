//! N1d: downloads that start and pause at a set time, speed caps that end by
//! themselves, and the room left on a drive.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::{DaemonCore, DaemonServer};
use rustdm::ipc::client::{ClientError, DaemonClient};
use rustdm::ipc::protocol::{
    ActivityAction, ActivityList, AddDownloadParams, AddedBy, DaemonLimits, DiskSpace,
    DownloadStatus, DownloadSummary, SetDefaultsParams, CODE_INVALID_PARAMS,
};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use rustdm::when::now_unix;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);
const WAIT_TIMEOUT: Duration = Duration::from_secs(15);
const SLOW: u64 = 32 * 1024;

async fn serve(core: DaemonCore) -> (DaemonClient, tokio::task::JoinHandle<()>) {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let endpoint = IpcEndpoint::test_endpoint(&format!("schedule_{id}"));
    let server = DaemonServer::bind_with_core(&endpoint, core)
        .await
        .expect("bind daemon");
    let task = tokio::spawn(async move {
        server.run().await.unwrap();
    });
    let client = DaemonClient::connect(&endpoint).await.expect("connect");
    (client, task)
}

async fn slow_server() -> TestServer {
    TestServer::start(
        pattern_bytes(4 * 1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: SLOW,
        },
    )
    .await
}

fn add_params(mock: &TestServer, name: &str, dir: &Path) -> AddDownloadParams {
    AddDownloadParams {
        url: mock.url().join(name).unwrap().to_string(),
        destination: Some(dir.to_path_buf()),
        filename: Some(name.to_string()),
        connections: Some(1),
        ..Default::default()
    }
}

async fn wait_for_status(client: &mut DaemonClient, id: &str, want: DownloadStatus) {
    let start = Instant::now();
    loop {
        let d = client.status(id).await.unwrap();
        if d.status == want {
            return;
        }
        assert!(
            start.elapsed() < WAIT_TIMEOUT,
            "{id} never became {want:?}: {d:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_download_with_a_start_time_waits_for_it_then_starts() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let at = now_unix() + 2;
    let added = client
        .add(AddDownloadParams {
            start_at: Some(at),
            ..add_params(&mock, "later.bin", dir.path())
        })
        .await
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Queued);
    assert_eq!(added.schedule.unwrap().start_at, Some(at));

    tokio::time::sleep(Duration::from_millis(800)).await;
    let d = client.status(&added.id).await.unwrap();
    assert_eq!(d.status, DownloadStatus::Queued, "started early");

    wait_for_status(&mut client, &added.id, DownloadStatus::Active).await;
    assert_eq!(client.status(&added.id).await.unwrap().schedule, None);
}

#[tokio::test]
async fn a_later_start_puts_a_running_download_back_in_line_and_resume_starts_it_now() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "run.bin", dir.path()))
        .await
        .unwrap();
    wait_for_status(&mut client, &added.id, DownloadStatus::Active).await;

    let later = now_unix() + 3600;
    let d = client.schedule(&added.id, Some(later), None).await.unwrap();
    assert_eq!(d.status, DownloadStatus::Queued);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let d = client.status(&added.id).await.unwrap();
    assert_eq!(d.status, DownloadStatus::Queued, "{d:?}");

    // Resume means now.
    client.resume(&added.id).await.unwrap();
    wait_for_status(&mut client, &added.id, DownloadStatus::Active).await;
}

#[tokio::test]
async fn a_paused_download_starts_at_its_time_and_pauses_at_its_pause_time() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "window.bin", dir.path()))
        .await
        .unwrap();
    client.pause(&added.id).await.unwrap();
    wait_for_status(&mut client, &added.id, DownloadStatus::Paused).await;

    let now = now_unix();
    let d = client
        .schedule(&added.id, Some(now + 1), Some(now + 3))
        .await
        .unwrap();
    assert_eq!(d.status, DownloadStatus::Queued);
    wait_for_status(&mut client, &added.id, DownloadStatus::Active).await;
    wait_for_status(&mut client, &added.id, DownloadStatus::Paused).await;
    assert_eq!(client.status(&added.id).await.unwrap().schedule, None);
}

#[tokio::test]
async fn times_out_of_order_or_already_passed_are_refused() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "bad.bin", dir.path()))
        .await
        .unwrap();
    let now = now_unix();
    for (start, pause) in [(Some(now + 60), Some(now + 30)), (None, Some(now - 10))] {
        match client.schedule(&added.id, start, pause).await {
            Err(ClientError::Rpc(e)) => assert_eq!(e.code, CODE_INVALID_PARAMS, "{e:?}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_timed_cap_gives_back_the_cap_from_before() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(add_params(&mock, "cap.bin", dir.path()))
        .await
        .unwrap();
    client
        .set_download_speed(&added.id, 64 * 1024)
        .await
        .unwrap();
    let capped: DownloadSummary = client
        .call(
            "download.set_speed",
            Some(json!({ "id": added.id, "max_bytes_per_sec": 20 * 1024, "for_secs": 1 })),
        )
        .await
        .unwrap();
    assert_eq!(capped.max_bytes_per_sec, 20 * 1024);
    let timed = capped.schedule.unwrap().speed_until.unwrap();
    assert_eq!(timed.then_bytes_per_sec, 64 * 1024);

    let all: DaemonLimits = client
        .call(
            "daemon.set_limits",
            Some(json!({ "max_bytes_per_sec": 100 * 1024, "speed_for_secs": 1 })),
        )
        .await
        .unwrap();
    assert_eq!(all.speed_until.unwrap().then_bytes_per_sec, 0);

    tokio::time::sleep(Duration::from_millis(2500)).await;
    let d = client.status(&added.id).await.unwrap();
    assert_eq!(d.max_bytes_per_sec, 64 * 1024);
    assert_eq!(d.schedule, None);
    let limits = client.get_limits().await.unwrap();
    assert_eq!((limits.max_bytes_per_sec, limits.speed_until), (0, None));
}

#[tokio::test]
async fn set_times_survive_a_restart() {
    let mock = slow_server().await;
    let data = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let (mut client, server) = serve(core.clone()).await;
    let at = now_unix() + 3600;
    let added = client
        .add(AddDownloadParams {
            start_at: Some(at),
            ..add_params(&mock, "kept.bin", dir.path())
        })
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    server.await.unwrap();
    assert!(core.wait_until_settled(Duration::from_secs(10)).await);

    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let (mut client, _server) = serve(core).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let d = client.status(&added.id).await.unwrap();
    assert_eq!(d.status, DownloadStatus::Queued);
    assert_eq!(d.schedule.unwrap().start_at, Some(at));
}

#[tokio::test]
async fn disk_space_counts_what_is_still_coming_to_the_drive() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(AddDownloadParams {
            size_hint: Some(5 << 30),
            start_at: Some(now_unix() + 3600),
            ..add_params(&mock, "big.bin", dir.path())
        })
        .await
        .unwrap();
    let space: DiskSpace = client
        .call("disk.space", Some(json!({ "folder": dir.path() })))
        .await
        .unwrap();
    assert!(space.free_bytes > 0);
    assert_eq!(space.incoming_bytes, 5 << 30, "{added:?}");
}

#[tokio::test]
async fn an_ai_s_schedule_and_caps_are_written_down() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut client, _server) = serve(DaemonCore::new()).await;
    let added = client
        .add(AddDownloadParams {
            added_by: Some(AddedBy::Ai),
            ai_app: Some("Claude".into()),
            ..add_params(&mock, "ai.bin", dir.path())
        })
        .await
        .unwrap();
    let at = now_unix() + 3600;
    let ai = |extra: serde_json::Value| {
        let mut v = json!({ "id": added.id, "by": "ai", "ai_app": "Claude" });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let _: DownloadSummary = client
        .call("download.schedule", Some(ai(json!({ "start_at": at }))))
        .await
        .unwrap();
    let _: DownloadSummary = client
        .call(
            "download.set_speed",
            Some(ai(
                json!({ "max_bytes_per_sec": 50 * 1024, "for_secs": 600 }),
            )),
        )
        .await
        .unwrap();
    let _: DownloadSummary = client
        .call("download.move", Some(ai(json!({ "position": "top" }))))
        .await
        .unwrap();
    let _: DaemonLimits = client
        .call(
            "daemon.set_limits",
            Some(json!({ "max_bytes_per_sec": 1 << 20, "by": "ai", "ai_app": "Claude" })),
        )
        .await
        .unwrap();

    let log: ActivityList = client.call("activity.list", None).await.unwrap();
    let actions: Vec<&ActivityAction> = log.entries.iter().map(|e| &e.action).collect();
    assert!(actions.contains(&&ActivityAction::Scheduled {
        start_at: Some(at),
        pause_at: None
    }));
    assert!(actions.contains(&&ActivityAction::SpeedCap {
        bytes_per_sec: 50 * 1024,
        for_secs: Some(600)
    }));
    assert!(actions.contains(&&ActivityAction::MovedFirst));
    let all = log
        .entries
        .iter()
        .find(|e| e.download_id.is_none() && matches!(e.action, ActivityAction::SpeedCap { .. }))
        .expect("the cap on all downloads");
    assert_eq!(all.name, "all downloads");
}

/// How far ahead of a planned start rustdm keeps the computer awake.
const HOURS: u64 = 3600;

#[tokio::test]
async fn a_download_running_or_planned_for_tonight_needs_the_computer_awake() {
    let mock = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    assert!(!core.needs_the_computer(now_unix()), "nothing to do");

    let planned = |hours: u64| AddDownloadParams {
        start_at: Some(now_unix() + hours * HOURS),
        ..add_params(&mock, &format!("in_{hours}.bin"), dir.path())
    };
    let next_week = core.add_download(planned(24 * 7)).unwrap().id;
    assert!(!core.needs_the_computer(now_unix()), "a week is too long");
    let tonight = core.add_download(planned(11)).unwrap().id;
    assert!(core.needs_the_computer(now_unix()), "planned for tonight");
    for id in [next_week, tonight] {
        core.pause_download(&id).unwrap();
    }
    assert!(!core.needs_the_computer(now_unix()), "all are paused");

    let running = core
        .add_download(add_params(&mock, "now.bin", dir.path()))
        .unwrap()
        .id;
    assert!(core.needs_the_computer(now_unix()), "one is running");
    core.set_defaults(SetDefaultsParams {
        keep_awake: Some(false),
        ..Default::default()
    })
    .unwrap();
    assert!(!core.needs_the_computer(now_unix()), "turned off");
    core.pause_download(&running).unwrap();
}
