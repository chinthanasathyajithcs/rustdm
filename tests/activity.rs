//! The AI activity log (spec MCP2b, section 6): what rdmd writes down when an
//! AI app acts, and what it leaves out.

mod common;

use common::*;
use rustdm::daemon::server::DaemonServer;
use rustdm::ipc::client::DaemonClient;
use rustdm::ipc::protocol::{
    ActivityAction, ActivityEntry, AddedBy, CancelDownloadParams, ControlParams, DownloadStatus,
    WaitReason,
};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::request_context::{ContextCookie, RequestContext};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::sync::atomic::{AtomicUsize, Ordering};

fn log(s: &Setup) -> Vec<ActivityEntry> {
    s.core.activity_list().entries
}

fn actions(s: &Setup) -> Vec<ActivityAction> {
    log(s).into_iter().map(|e| e.action).collect()
}

fn by_ai(id: &str) -> ControlParams {
    ControlParams {
        id: id.to_string(),
        by: Some(AddedBy::Ai),
        ai_app: Some("codex".to_string()),
    }
}

fn by_you(id: &str) -> ControlParams {
    ControlParams {
        id: id.to_string(),
        by: None,
        ai_app: None,
    }
}

async fn small_file() -> TestServer {
    TestServer::start(pattern_bytes(4096), Mode::Normal).await
}

#[tokio::test]
async fn an_ai_add_that_starts_is_logged_added() {
    let s = setup();
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().join("/a.bin").unwrap().as_str(), None))
        .unwrap();
    let entries = log(&s);
    assert_eq!(entries.len(), 1, "{entries:?}");
    let e = &entries[0];
    assert_eq!(e.action, ActivityAction::Added);
    assert_eq!(e.app.as_deref(), Some("codex"));
    assert_eq!(e.download_id.as_deref(), Some(added.id.as_str()));
    assert_eq!(e.name, added.filename);
    assert!(e.at_ms > 0);
}

#[tokio::test]
async fn an_ai_add_that_waits_is_logged_with_its_reason() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    s.core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    assert_eq!(
        actions(&s),
        vec![ActivityAction::Waiting {
            reason: WaitReason::AskMe
        }]
    );
}

fn with_cookie(url: &str) -> rustdm::ipc::protocol::AddDownloadParams {
    rustdm::ipc::protocol::AddDownloadParams {
        context: Some(RequestContext {
            cookies: vec![ContextCookie {
                name: "sid".into(),
                value: "x".into(),
                domain: "files.example".into(),
                path: "/".into(),
                secure: true,
                host_only: false,
                expires: None,
            }],
            ..Default::default()
        }),
        ..ai(url, None)
    }
}

#[tokio::test]
async fn a_refused_ai_add_is_logged_without_an_id() {
    let s = setup();
    let refused = s
        .core
        .add_download(with_cookie("https://files.example/x/report.pdf"));
    assert!(refused.is_err());
    let entries = log(&s);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(matches!(entries[0].action, ActivityAction::Refused { .. }));
    assert_eq!(entries[0].download_id, None);
    assert_eq!(entries[0].name, "report.pdf");
    assert_eq!(entries[0].app.as_deref(), Some("codex"));
}

#[tokio::test]
async fn a_refused_link_without_a_path_is_named_by_its_host() {
    let s = setup();
    let _ = s.core.add_download(with_cookie("https://files.example/"));
    assert_eq!(log(&s)[0].name, "files.example");
}

#[tokio::test]
async fn your_own_add_is_not_logged() {
    let s = setup();
    let server = small_file().await;
    s.core
        .add_download(yours(server.url().as_str(), None))
        .unwrap();
    assert!(log(&s).is_empty());
}

#[tokio::test]
async fn ai_pause_resume_and_cancel_are_logged_with_the_app() {
    let s = setup();
    let server = slow_big().await;
    let paused = paused_part_way(&s.core, yours(server.url().as_str(), None)).await;
    s.core.resume_by(by_ai(&paused.id)).unwrap();
    s.core.pause_by(by_ai(&paused.id)).unwrap();
    s.core
        .cancel_by(CancelDownloadParams {
            id: paused.id.clone(),
            delete_partial: true,
            by: Some(AddedBy::Ai),
            ai_app: Some("codex".to_string()),
        })
        .unwrap();
    assert_eq!(
        actions(&s),
        vec![
            ActivityAction::Cancelled,
            ActivityAction::Paused,
            ActivityAction::Resumed
        ]
    );
    assert!(log(&s).iter().all(|e| e.app.as_deref() == Some("codex")));
}

#[tokio::test]
async fn the_same_without_by_is_not_logged() {
    let s = setup();
    let server = slow_big().await;
    let paused = paused_part_way(&s.core, yours(server.url().as_str(), None)).await;
    s.core.resume_by(by_you(&paused.id)).unwrap();
    s.core.pause_by(by_you(&paused.id)).unwrap();
    assert!(log(&s).is_empty(), "{:?}", log(&s));
}

#[tokio::test]
async fn a_failed_pause_logs_nothing() {
    let s = setup();
    assert!(s.core.pause_by(by_ai("dl_404")).is_err());
    assert!(log(&s).is_empty());
}

#[tokio::test]
async fn allow_by_the_ai_logs_the_app() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    s.core.allow_by(by_ai(&added.id)).unwrap();
    let newest = &log(&s)[0];
    assert_eq!(newest.action, ActivityAction::Allowed);
    assert_eq!(newest.app.as_deref(), Some("codex"));
}

#[tokio::test]
async fn allow_by_you_on_an_ai_download_logs_allowed_by_you() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    s.core.allow_by(by_you(&added.id)).unwrap();
    let newest = &log(&s)[0];
    assert_eq!(newest.action, ActivityAction::Allowed);
    assert_eq!(newest.app, None);
}

#[tokio::test]
async fn allowing_your_own_download_after_an_ai_new_link_logs_allowed_by_you() {
    let s = setup();
    let old = slow_big().await;
    let paused = paused_part_way(&s.core, yours(old.url().as_str(), None)).await;
    set_ask_me(&s.core, true);
    let new = fast_big().await;
    s.core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    s.core.allow_by(by_you(&paused.id)).unwrap();
    let newest = &log(&s)[0];
    assert_eq!(newest.action, ActivityAction::Allowed);
    assert_eq!(newest.app, None);
}

#[tokio::test]
async fn a_new_link_is_logged_with_its_host_and_whether_it_waits() {
    let s = setup();
    let old = slow_big().await;
    let paused = paused_part_way(&s.core, ai(old.url().as_str(), None)).await;
    set_ask_me(&s.core, true);
    let new = fast_big().await;
    s.core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    assert_eq!(
        log(&s)[0].action,
        ActivityAction::NewLink {
            host: "127.0.0.1".to_string(),
            waiting: true
        }
    );
    s.core.allow_by(by_you(&paused.id)).unwrap();
    s.core.pause_by(by_you(&paused.id)).unwrap();
    set_ask_me(&s.core, false);
    wait_for(&s.core, &paused.id, DownloadStatus::Paused).await;
    s.core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    assert_eq!(
        log(&s)[0].action,
        ActivityAction::NewLink {
            host: "127.0.0.1".to_string(),
            waiting: false
        }
    );
}

#[tokio::test]
async fn an_unnamed_ai_is_logged_as_ai() {
    let s = setup();
    let server = small_file().await;
    let params = rustdm::ipc::protocol::AddDownloadParams {
        ai_app: None,
        ..ai(server.url().as_str(), None)
    };
    s.core.add_download(params).unwrap();
    assert_eq!(log(&s)[0].app.as_deref(), Some("AI"));
}

#[tokio::test]
async fn the_log_survives_a_restart() {
    let s = setup();
    let server = small_file().await;
    s.core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    let again = restarted(&s);
    assert_eq!(again.activity_list().entries, log(&s));
}

static NEXT: AtomicUsize = AtomicUsize::new(1);

#[tokio::test]
async fn activity_list_is_newest_first_over_ipc() {
    let s = setup();
    // Slow, so the downloads are still running when the test pauses one.
    let server = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await;
    let first = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    let second = s
        .core
        .add_download(ai(server.url().join("/b.bin").unwrap().as_str(), None))
        .unwrap();
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let endpoint = IpcEndpoint::test_endpoint(&format!("activity_{}_{n}", std::process::id()));
    let daemon = DaemonServer::bind_with_core(&endpoint, s.core.clone())
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = daemon.run().await;
    });
    let mut client = DaemonClient::connect(&endpoint).await.unwrap();
    let ids: Vec<_> = client
        .activity_list()
        .await
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.download_id.unwrap())
        .collect();
    assert_eq!(ids, vec![second.id, first.id]);
    // An older client's pause, without `by`, still works and isn't logged.
    client.pause(&ids_first(&s)).await.unwrap();
    assert_eq!(log(&s).len(), 2);
}

fn ids_first(s: &Setup) -> String {
    log(s).last().unwrap().download_id.clone().unwrap()
}

#[tokio::test]
async fn allowing_your_download_after_an_ai_home_network_link_logs_allowed_by_you() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    // The home-network rule on: the test servers' 127.0.0.1 counts as home.
    let core = rustdm::daemon::DaemonCore::with_store(
        rustdm::daemon::queue_store::QueueStore::in_dir(data.path()),
    )
    .unwrap();
    core.set_defaults(rustdm::ipc::protocol::SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    let old = slow_big().await;
    let paused = paused_part_way(&core, yours(old.url().as_str(), None)).await;
    let new = fast_big().await;
    let answer = core
        .refresh_link(refresh(&paused.id, new.url().as_str()))
        .await
        .unwrap();
    assert!(matches!(
        answer.download.wait_reason,
        Some(WaitReason::LocalNetwork { .. })
    ));
    core.allow_by(by_you(&paused.id)).unwrap();
    let newest = &core.activity_list().entries[0];
    assert_eq!(newest.action, ActivityAction::Allowed);
    assert_eq!(newest.app, None);
}

#[tokio::test]
async fn an_ai_resume_that_leaves_a_download_waiting_is_not_logged() {
    let s = setup();
    set_ask_me(&s.core, true);
    let server = small_file().await;
    let added = s
        .core
        .add_download(ai(server.url().as_str(), None))
        .unwrap();
    let still = s.core.resume_by(by_ai(&added.id)).unwrap();
    assert_eq!(still.status, DownloadStatus::Waiting);
    assert_eq!(
        actions(&s),
        vec![ActivityAction::Waiting {
            reason: WaitReason::AskMe
        }]
    );
}

#[tokio::test]
async fn an_ai_pause_of_a_paused_download_is_not_logged() {
    let s = setup();
    let server = slow_big().await;
    let paused = paused_part_way(&s.core, yours(server.url().as_str(), None)).await;
    s.core.pause_by(by_ai(&paused.id)).unwrap();
    assert!(log(&s).is_empty(), "{:?}", log(&s));
}
