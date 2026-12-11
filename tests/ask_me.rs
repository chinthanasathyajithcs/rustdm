//! Ask-me (spec MCP2b, section 4): every AI download, and every new link an
//! AI gives, waits for the user's OK.

mod common;

use common::*;
use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{AddDownloadParams, DownloadStatus, SetDefaultsParams, WaitReason};
use rustdm::testing::{pattern_bytes, Mode, TestServer};

async fn small_file() -> TestServer {
    TestServer::start(pattern_bytes(4096), Mode::Normal).await
}

#[tokio::test]
async fn with_ask_me_off_an_ai_download_starts() {
    let s = setup();
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    assert_ne!(added.status, DownloadStatus::Waiting);
    assert_eq!(added.wait_reason, None);
}

#[tokio::test]
async fn with_ask_me_on_an_ai_download_waits_ask_me() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert_eq!(added.wait_reason, Some(WaitReason::AskMe));
}

#[tokio::test]
async fn a_blocked_folder_is_still_refused_with_ask_me_on() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let blocked = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .allowing_local_network()
        .with_ai_blocked_folders(vec![blocked.path().to_path_buf()]);
    core.set_defaults(SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ask_before_ai_downloads: Some(true),
        ..SetDefaultsParams::default()
    })
    .unwrap();
    let server = small_file().await;
    let refused = core.add_download(ai(
        server.url().as_str(),
        Some(blocked.path().to_path_buf()),
    ));
    assert!(refused.is_err(), "{refused:?}");
}

#[tokio::test]
async fn outside_the_folder_still_waits_outside_folder_with_ask_me_on() {
    let s = setup();
    set_ask_me(&s.core, true);
    let elsewhere = tempfile::tempdir().unwrap();
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(
            server.url().as_str(),
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap();
    assert!(
        matches!(added.wait_reason, Some(WaitReason::OutsideFolder { .. })),
        "{added:?}"
    );
}

#[tokio::test]
async fn your_own_download_never_waits_for_ask_me() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(yours(server.url().as_str(), None))
        .unwrap();
    assert_ne!(added.status, DownloadStatus::Waiting);
}

#[tokio::test]
async fn turning_ask_me_on_leaves_queued_downloads_alone() {
    let s = setup();
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    set_ask_me(&s.core, true);
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn turning_ask_me_off_releases_nothing() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    set_ask_me(&s.core, false);
    let still = s.core.get_status(&added.id).unwrap();
    assert_eq!(still.wait_reason, Some(WaitReason::AskMe));
    s.core.allow_download(&added.id).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn toggling_ask_me_keeps_an_outside_folder_reason() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(
            server.url().as_str(),
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap();
    set_ask_me(&s.core, true);
    set_ask_me(&s.core, false);
    let still = s.core.get_status(&added.id).unwrap();
    assert!(matches!(
        still.wait_reason,
        Some(WaitReason::OutsideFolder { .. })
    ));
    s.core.allow_download(&added.id).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn with_ask_me_on_a_new_link_waits_with_its_host() {
    let s = setup();
    let old = slow_big().await;
    let paused = paused_part_way(&s.core, ai(old.url().as_str(), None)).await;
    set_ask_me(&s.core, true);
    let new = fast_big().await;
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    assert_eq!(answer.download.status, DownloadStatus::Waiting);
    assert_eq!(
        answer.download.wait_reason,
        Some(WaitReason::NewLink {
            host: "127.0.0.1".to_string()
        })
    );
}

#[tokio::test]
async fn with_ask_me_off_a_new_link_continues() {
    let s = setup();
    let old = slow_big().await;
    let paused = paused_part_way(&s.core, ai(old.url().as_str(), None)).await;
    let new = fast_big().await;
    s.core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    wait_for(&s.core, &paused.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn a_users_own_download_waits_after_a_new_link_too() {
    let s = setup();
    let old = slow_big().await;
    let paused = paused_part_way(&s.core, yours(old.url().as_str(), None)).await;
    set_ask_me(&s.core, true);
    let new = fast_big().await;
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    assert!(matches!(
        answer.download.wait_reason,
        Some(WaitReason::NewLink { .. })
    ));
}

// The request id (spec MCP2b, 4.6).

fn in_request(
    params: rustdm::ipc::protocol::AddDownloadParams,
) -> rustdm::ipc::protocol::AddDownloadParams {
    rustdm::ipc::protocol::AddDownloadParams {
        request: Some("r1".to_string()),
        ..params
    }
}

#[tokio::test]
async fn an_ai_download_keeps_its_request_id() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(in_request(ai(server.url().as_str(), None)))
        .unwrap();
    assert_eq!(added.request.as_deref(), Some("r1"));
}

#[tokio::test]
async fn the_request_id_survives_a_restart() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(in_request(ai(server.url().as_str(), None)))
        .unwrap();
    let again = restarted(&s);
    assert_eq!(
        again.get_status(&added.id).unwrap().request.as_deref(),
        Some("r1")
    );
}

#[tokio::test]
async fn your_own_download_has_no_request_id() {
    let s = setup();
    let server = small_file().await;
    let added = s
        .core
        .add_download(in_request(yours(server.url().as_str(), None)))
        .unwrap();
    assert_eq!(added.request, None);
}

// The size the AI app already checked, shown until rdmd learns the real one.

#[tokio::test]
async fn a_waiting_ai_download_shows_the_size_the_app_checked() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = s
        .core
        .add_download(AddDownloadParams {
            size_hint: Some(4096),
            ..ai(server.url().as_str(), None)
        })
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert_eq!(added.total_bytes, Some(4096));
    assert_eq!(s.core.activity_list().entries[0].size_bytes, Some(4096));
    let after = restarted(&s);
    assert_eq!(after.get_status(&added.id).unwrap().total_bytes, Some(4096));
}

#[tokio::test]
async fn the_real_size_wins_over_the_apps_guess() {
    let s = setup();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = s
        .core
        .add_download(AddDownloadParams {
            size_hint: Some(9),
            ..ai(server.url().as_str(), None)
        })
        .unwrap();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.total_bytes, Some(4096));
}
