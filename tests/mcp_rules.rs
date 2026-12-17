//! The rules rdmd keeps for downloads Claude adds (spec MCP1, section 4), and
//! the "from the internet" mark every finished download gets.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, CancelDownloadParams, ChecksumState, DownloadStatus,
    DownloadSummary, LinkCheckParams, LinkKind, RefreshLinkParams, SetDefaultsParams, WaitReason,
    CODE_ALREADY_DOWNLOADED, CODE_INVALID_PARAMS, CODE_REFRESH_REFUSED,
};
use rustdm::request_context::{ContextCookie, RequestContext};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Setup {
    _data: tempfile::TempDir,
    folder: tempfile::TempDir,
    core: DaemonCore,
}

fn setup() -> Setup {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    Setup {
        _data: data,
        folder,
        core,
    }
}

fn setup_with(build: impl FnOnce(DaemonCore) -> DaemonCore) -> Setup {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = build(DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap());
    core.set_defaults(SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ..SetDefaultsParams::default()
    })
    .unwrap();
    Setup {
        _data: data,
        folder,
        core,
    }
}

/// Test servers run on 127.0.0.1, which an AI download would wait on.
fn setup_allowing_local() -> Setup {
    setup_with(DaemonCore::allowing_local_network)
}

fn add_params(url: &str, folder: Option<PathBuf>) -> AddDownloadParams {
    AddDownloadParams {
        url: url.to_string(),
        destination: folder,
        filename: None,
        connections: None,
        max_bytes_per_sec: None,
        context: None,
        quality: None,
        added_by: None,
        choice_id: None,
        page: None,
        ..Default::default()
    }
}

async fn wait_until(
    core: &DaemonCore,
    id: &str,
    done: impl Fn(&DownloadSummary) -> bool,
) -> DownloadSummary {
    let start = Instant::now();
    loop {
        let summary = core.get_status(id).unwrap();
        if done(&summary) {
            return summary;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{id} never got there: {summary:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for(core: &DaemonCore, id: &str, status: DownloadStatus) -> DownloadSummary {
    let start = Instant::now();
    loop {
        let summary = core.get_status(id).unwrap();
        if summary.status == status {
            return summary;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{id} never became {status:?}: {summary:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_completed_download_gets_the_from_the_internet_mark_where_windows_has_one() {
    let s = setup();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = format!("{}?token=secret", server.url());
    let added = s
        .core
        .add_download(add_params(&url, Some(s.folder.path().to_path_buf())))
        .unwrap();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    let file = s.folder.path().join(&done.filename);
    assert_eq!(std::fs::read(&file).unwrap().len(), 4096);
    if cfg!(windows) {
        let stream = std::fs::read_to_string(format!("{}:Zone.Identifier", file.display()));
        let text = stream.expect("the mark is written");
        assert!(text.contains("ZoneId=3"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }
}

fn ai(url: &str, folder: Option<PathBuf>) -> AddDownloadParams {
    AddDownloadParams {
        added_by: Some(AddedBy::Ai),
        ..add_params(url, folder)
    }
}

/// A core whose download folder is `folder`, with `blocked` as the system
/// folders. The test server runs on 127.0.0.1, so the home-network rule is
/// off unless `local_rule` is set.
fn ai_core(s: &Setup, blocked: Vec<PathBuf>, local_rule: bool) -> DaemonCore {
    let core = DaemonCore::with_store(QueueStore::in_dir(s._data.path()))
        .unwrap()
        .with_ai_blocked_folders(blocked);
    let core = if local_rule {
        core
    } else {
        core.allowing_local_network()
    };
    core.set_defaults(SetDefaultsParams {
        folder: Some(s.folder.path().to_path_buf()),
        ..SetDefaultsParams::default()
    })
    .unwrap();
    core
}

#[tokio::test]
async fn an_ai_download_with_cookies_is_refused() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    let cookie: ContextCookie = serde_json::from_value(serde_json::json!({
        "name": "sid", "value": "x", "domain": "127.0.0.1", "path": "/",
        "secure": false, "host_only": true
    }))
    .unwrap();
    let params = AddDownloadParams {
        context: Some(RequestContext {
            cookies: vec![cookie],
            referer: None,
            user_agent: None,
            title: None,
        }),
        ..ai("http://127.0.0.1:9/a.bin", None)
    };
    let err = core.add_download(params).unwrap_err();
    assert_eq!(err.code, CODE_INVALID_PARAMS);
    assert!(
        err.message.contains("never carry a browser sign-in"),
        "{}",
        err.message
    );
    assert!(core.list_downloads().is_empty());
}

#[tokio::test]
async fn an_ai_download_into_a_blocked_folder_is_refused() {
    let s = setup();
    let system = tempfile::tempdir().unwrap();
    let core = ai_core(&s, vec![system.path().to_path_buf()], false);
    let err = core
        .add_download(ai(
            "http://127.0.0.1:9/a.bin",
            Some(system.path().join("Startup")),
        ))
        .unwrap_err();
    assert!(
        err.message.contains("can't go into this folder"),
        "{}",
        err.message
    );
    assert!(core.list_downloads().is_empty());
}

#[tokio::test]
async fn an_ai_download_outside_the_download_folder_waits_without_a_slot() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let core = ai_core(&s, Vec::new(), false);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = core
        .add_download(ai(
            server.url().as_str(),
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert_eq!(
        added.wait_reason,
        Some(WaitReason::OutsideFolder {
            // Shown worked out: on Windows a short name such as RUNNER~1 becomes the full one.
            folder: rustdm::daemon::ai_rules::normalise(elsewhere.path())
        })
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        core.get_status(&added.id).unwrap().status,
        DownloadStatus::Waiting
    );
    assert!(server.requests().is_empty(), "nothing was fetched");

    // Pause and resume leave it waiting; only allow starts it.
    core.pause_download(&added.id).unwrap();
    core.resume_download(&added.id).unwrap();
    assert_eq!(
        core.get_status(&added.id).unwrap().status,
        DownloadStatus::Waiting
    );
    let allowed = core.allow_download(&added.id).unwrap();
    assert_eq!(allowed.wait_reason, None);
    let done = wait_for(&core, &added.id, DownloadStatus::Completed).await;
    assert!(elsewhere.path().join(&done.filename).exists());
}

#[tokio::test]
async fn an_ai_download_from_the_home_network_waits() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), true);
    let added = core
        .add_download(ai("http://127.0.0.1:9/a.bin", None))
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert_eq!(
        added.wait_reason,
        Some(WaitReason::LocalNetwork {
            host: "127.0.0.1".to_string()
        })
    );
}

#[tokio::test]
async fn an_ai_download_inside_the_download_folder_starts() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = core
        .add_download(ai(server.url().as_str(), Some(s.folder.path().join("sub"))))
        .unwrap();
    assert_eq!(added.added_by, Some(AddedBy::Ai));
    wait_for(&core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn a_download_not_from_ai_ignores_every_ai_rule() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let core = ai_core(&s, Vec::new(), true);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = core
        .add_download(add_params(
            server.url().as_str(),
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap();
    assert_ne!(added.status, DownloadStatus::Waiting);
    wait_for(&core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn allow_on_a_download_that_is_not_waiting_is_refused() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = core.add_download(ai(server.url().as_str(), None)).unwrap();
    let err = core.allow_download(&added.id).unwrap_err();
    assert_eq!(err.code, CODE_INVALID_PARAMS);
    assert!(err.message.contains("not waiting"), "{}", err.message);
}

#[tokio::test]
async fn a_waiting_download_stays_waiting_after_a_restart() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let id = {
        let core = ai_core(&s, Vec::new(), false);
        core.add_download(ai(
            "http://example.invalid/a.bin",
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap()
        .id
    };
    let core = ai_core(&s, Vec::new(), false);
    let back = core.get_status(&id).unwrap();
    assert_eq!(back.status, DownloadStatus::Waiting);
    assert!(back.wait_reason.is_some());
}

#[tokio::test]
async fn a_link_check_describes_a_file_and_adds_nothing() {
    let s = setup();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = server.url().join("/files/report.pdf").unwrap();
    let check = s
        .core
        .check_link(LinkCheckParams {
            url: url.to_string(),
            ai: false,
        })
        .await
        .unwrap();
    assert_eq!(check.kind, LinkKind::File);
    assert_eq!(check.name.as_deref(), Some("report.pdf"));
    assert_eq!(check.size_bytes, Some(4096));
    assert_eq!(check.resumable, Some(true));
    assert!(s.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_link_check_says_a_sign_in_link_is_unreachable_with_its_status() {
    let s = setup();
    let server = TestServer::start(Vec::new(), Mode::Status(403)).await;
    let check = s
        .core
        .check_link(LinkCheckParams {
            url: server.url().to_string(),
            ai: false,
        })
        .await
        .unwrap();
    assert_eq!(check.kind, LinkKind::Unreachable);
    assert_eq!(check.http_status, Some(403));
}

#[tokio::test]
async fn a_link_check_of_a_web_page_without_a_video_says_page() {
    let s = setup();
    let server = TestServer::start(
        b"<html><body>hello</body></html>".to_vec(),
        Mode::ContentType("text/html".to_string()),
    )
    .await;
    let check = s
        .core
        .check_link(LinkCheckParams {
            url: server.url().to_string(),
            ai: false,
        })
        .await
        .unwrap();
    assert_eq!(check.kind, LinkKind::Page);
}

#[tokio::test]
async fn cancel_then_resume_of_a_waiting_download_waits_again() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let core = ai_core(&s, Vec::new(), false);
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let added = core
        .add_download(ai(
            server.url().as_str(),
            Some(elsewhere.path().to_path_buf()),
        ))
        .unwrap();
    core.cancel_download(CancelDownloadParams {
        id: added.id.clone(),
        delete_partial: true,
        by: None,
        ai_app: None,
    })
    .unwrap();
    let back = core.resume_download(&added.id).unwrap();
    assert_eq!(back.status, DownloadStatus::Waiting, "only allow starts it");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.requests().is_empty(), "nothing was fetched");
}

#[tokio::test]
async fn an_ai_download_to_a_network_path_is_refused_without_touching_it() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    for folder in [
        r"\\attacker.example\share",
        "//attacker.example/share",
        r"\\?\UNC\host\share",
    ] {
        let err = core
            .add_download(ai("https://example.com/a.bin", Some(PathBuf::from(folder))))
            .unwrap_err();
        assert!(
            err.message.contains("network path"),
            "{folder}: {}",
            err.message
        );
    }
    assert!(core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_waiting_link_is_not_added_twice() {
    let s = setup();
    let elsewhere = tempfile::tempdir().unwrap();
    let core = ai_core(&s, Vec::new(), false);
    let params = ai(
        "https://example.invalid/a.bin",
        Some(elsewhere.path().to_path_buf()),
    );
    core.add_download(params.clone()).unwrap();
    assert!(core.add_download(params).is_err());
}

#[tokio::test]
async fn the_waiting_folder_is_shown_worked_out() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    let outside = s.folder.path().join("x").join("..").join("..");
    let added = core
        .add_download(ai("https://example.invalid/a.bin", Some(outside)))
        .unwrap();
    let Some(WaitReason::OutsideFolder { folder }) = added.wait_reason else {
        panic!("{added:?}");
    };
    assert!(!folder.to_string_lossy().contains(".."), "{folder:?}");
}

#[tokio::test]
async fn a_browser_add_never_carries_on_an_ai_download_with_its_cookies() {
    let s = setup();
    let core = ai_core(&s, Vec::new(), false);
    let server = TestServer::start(Vec::new(), Mode::Status(403)).await;
    let url = server.url().to_string();
    let ai_add = core.add_download(ai(&url, None)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(
        core.get_status(&ai_add.id).unwrap().status,
        DownloadStatus::Failed | DownloadStatus::Paused
    ) {
        assert!(Instant::now() < deadline, "the AI download never stopped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let cookie: ContextCookie = serde_json::from_value(serde_json::json!({
        "name": "sid", "value": "x", "domain": "127.0.0.1", "path": "/",
        "secure": false, "host_only": true
    }))
    .unwrap();
    let browser = core
        .add_download(AddDownloadParams {
            added_by: Some(AddedBy::Browser),
            context: Some(RequestContext {
                cookies: vec![cookie],
                referer: None,
                user_agent: None,
                title: None,
            }),
            ..add_params(&url, None)
        })
        .unwrap();
    assert_ne!(browser.id, ai_add.id, "a new download, not Claude's");
    assert_eq!(
        core.get_status(&ai_add.id).unwrap().added_by,
        Some(AddedBy::Ai)
    );
}

#[tokio::test]
async fn an_ai_download_keeps_the_app_name() {
    let s = setup();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let folder = Some(s.folder.path().to_path_buf());
    let ai = s
        .core
        .add_download(AddDownloadParams {
            added_by: Some(AddedBy::Ai),
            ai_app: Some("codex\u{7}".to_string()),
            ..add_params(server.url().as_str(), folder.clone())
        })
        .unwrap();
    assert_eq!(ai.ai_app.as_deref(), Some("codex"));
    let mine = s
        .core
        .add_download(AddDownloadParams {
            ai_app: Some("codex".to_string()),
            ..add_params(&format!("{}?mine", server.url()), folder)
        })
        .unwrap();
    assert_eq!(mine.ai_app, None);
}

#[tokio::test]
async fn an_old_queue_file_loads_without_the_new_fields() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("old.bin");
    std::fs::write(&file, b"old").unwrap();
    let old = serde_json::json!({
        "version": 1,
        "next_id": 1,
        "limits": { "max_active": 3, "max_bytes_per_sec": 0 },
        "downloads": [{
            "id": "dl_1",
            "url": "https://example.com/old.bin",
            "directory": folder.path(),
            "requested_name": null,
            "filename": "old.bin",
            "output": file,
            "connections": 8,
            "status": "completed",
            "total_bytes": 3,
            "downloaded_bytes": 3,
            "error_message": null
        }]
    });
    std::fs::write(
        data.path().join("queue.json"),
        serde_json::to_vec(&old).unwrap(),
    )
    .unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let loaded = core.get_status("dl_1").unwrap();
    assert_eq!(loaded.status, DownloadStatus::Completed);
    assert_eq!(loaded.checksum, None);
    assert_eq!(loaded.ai_app, None);
}

const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn ai_add(url: &str, folder: &std::path::Path, sha256: Option<&str>) -> AddDownloadParams {
    AddDownloadParams {
        added_by: Some(AddedBy::Ai),
        sha256: sha256.map(str::to_string),
        ..add_params(url, Some(folder.to_path_buf()))
    }
}

#[tokio::test]
async fn sha256_is_trimmed_and_lowered() {
    let s = setup();
    let pasted = format!("  {}  ", HASH.to_uppercase());
    let added = s
        .core
        .add_download(ai_add(
            "https://example.com/a.bin",
            s.folder.path(),
            Some(&pasted),
        ))
        .unwrap();
    let queue = QueueStore::in_dir(s._data.path()).load().unwrap().unwrap();
    let saved = queue.downloads.iter().find(|d| d.id == added.id).unwrap();
    assert_eq!(saved.sha256.as_deref(), Some(HASH));
}

#[tokio::test]
async fn a_sha256_that_is_not_64_hex_digits_is_refused() {
    let s = setup();
    let err = s
        .core
        .add_download(ai_add(
            "https://example.com/a.bin",
            s.folder.path(),
            Some("abc"),
        ))
        .unwrap_err();
    assert_eq!(err.code, CODE_INVALID_PARAMS);
    assert!(
        err.message.ends_with("sha256 must be 64 hex digits."),
        "{}",
        err.message
    );
    assert!(s.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_browser_download_takes_no_sha256_and_the_users_own_does() {
    let s = setup();
    let with_hash = |url: &str, added_by| AddDownloadParams {
        sha256: Some(HASH.to_string()),
        added_by,
        ..add_params(url, Some(s.folder.path().to_path_buf()))
    };
    let err = s
        .core
        .add_download(with_hash(
            "https://example.com/a.bin",
            Some(AddedBy::Browser),
        ))
        .unwrap_err();
    assert_eq!(err.code, CODE_INVALID_PARAMS);
    // From the dashboard's file list (N1e): the project's published hash.
    let mine = s
        .core
        .add_download(with_hash("https://example.com/b.bin", None))
        .unwrap();
    assert_eq!(mine.added_by, None);
}

const BODY_LEN: u64 = 64 * 1024;

fn sha_of(bytes: &[u8]) -> String {
    rustdm::tools::checksum::sha256_hex(bytes)
}

async fn checked_add(s: &Setup, url: &str, sha256: &str) -> DownloadSummary {
    s.core
        .add_download(ai_add(url, s.folder.path(), Some(sha256)))
        .unwrap()
}

#[tokio::test]
async fn a_matching_file_ends_verified() {
    let s = setup_allowing_local();
    let body = pattern_bytes(BODY_LEN);
    let server = TestServer::start(body.clone(), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &sha_of(&body)).await;
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
}

#[tokio::test]
async fn a_file_that_does_not_match_fails_and_is_kept() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(BODY_LEN), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &"0".repeat(64)).await;
    let failed = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert_eq!(failed.checksum, Some(ChecksumState::Mismatch));
    let file = s.folder.path().join(&failed.filename);
    assert_eq!(
        failed.error_message.as_deref(),
        Some(
            format!(
                "The file doesn't match the checksum you gave; it was kept at {} so you can look.",
                file.display()
            )
            .as_str()
        )
    );
    assert_eq!(std::fs::read(&file).unwrap().len() as u64, BODY_LEN);
}

#[tokio::test]
async fn resume_after_a_mismatch_starts_a_new_copy() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(BODY_LEN), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &"0".repeat(64)).await;
    let first = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    let kept = s.folder.path().join(&first.filename);
    s.core.resume_download(&added.id).unwrap();
    let again = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert_ne!(again.filename, first.filename);
    assert_eq!(again.checksum, Some(ChecksumState::Mismatch));
    assert_eq!(std::fs::read(&kept).unwrap().len() as u64, BODY_LEN);
    let copy = s.folder.path().join(&again.filename);
    assert_eq!(std::fs::read(&copy).unwrap().len() as u64, BODY_LEN);
}

#[tokio::test]
async fn pausing_while_checking_keeps_the_file_and_resume_only_hashes() {
    let hold = std::sync::Arc::new(tokio::sync::Notify::new());
    let s = setup_with(|core| core.allowing_local_network().with_check_hold(hold.clone()));
    let body = pattern_bytes(BODY_LEN);
    let server = TestServer::start(body.clone(), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &sha_of(&body)).await;
    let checking = wait_until(&s.core, &added.id, |d| {
        d.checksum == Some(ChecksumState::Checking)
    })
    .await;
    assert_eq!(checking.step.as_deref(), Some("Checking the file…"));
    s.core.pause_download(&added.id).unwrap();
    let paused = wait_for(&s.core, &added.id, DownloadStatus::Paused).await;
    let file = s.folder.path().join(&paused.filename);
    assert_eq!(std::fs::read(&file).unwrap().len() as u64, BODY_LEN);
    drop(server);
    s.core.resume_download(&added.id).unwrap();
    hold.notify_one();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
    assert_eq!(done.filename, paused.filename);
}

#[tokio::test]
async fn a_restart_while_checking_hashes_again() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let body = pattern_bytes(BODY_LEN);
    let file = folder.path().join("done.bin");
    std::fs::write(&file, &body).unwrap();
    let saved = serde_json::json!({
        "version": 1,
        "next_id": 1,
        "limits": { "max_active": 3, "max_bytes_per_sec": 0 },
        "downloads": [{
            "id": "dl_1",
            "url": "http://127.0.0.1:9/done.bin",
            "directory": folder.path(),
            "requested_name": null,
            "filename": "done.bin",
            "output": file,
            "connections": 8,
            "status": "active",
            "total_bytes": BODY_LEN,
            "downloaded_bytes": BODY_LEN,
            "error_message": null,
            "added_by": "ai",
            "sha256": sha_of(&body),
            "checksum": "checking"
        }]
    });
    std::fs::write(
        data.path().join("queue.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    core.schedule();
    let done = wait_for(&core, "dl_1", DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
    assert_eq!(done.downloaded_bytes, BODY_LEN);
}

async fn finished(s: &Setup, url: &str) -> DownloadSummary {
    let added = s
        .core
        .add_download(add_params(url, Some(s.folder.path().to_path_buf())))
        .unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await
}

#[tokio::test]
async fn an_ai_add_of_a_finished_link_answers_already_downloaded() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = server.url().to_string();
    let mine = finished(&s, &url).await;
    let err = s
        .core
        .add_download(ai_add(&format!("{url}#again"), s.folder.path(), None))
        .unwrap_err();
    assert_eq!(err.code, CODE_ALREADY_DOWNLOADED);
    let data = err.data.unwrap();
    let file = s.folder.path().join(&mine.filename);
    assert_eq!(data["path"], serde_json::json!(file));
    assert_eq!(data["size_bytes"], 4096);
    assert_eq!(data["id"], mine.id);
    assert_eq!(s.core.list_downloads().len(), 1);
}

#[tokio::test]
async fn a_finished_link_whose_file_is_gone_downloads_again() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = server.url().to_string();
    let mine = finished(&s, &url).await;
    std::fs::remove_file(s.folder.path().join(&mine.filename)).unwrap();
    let again = s
        .core
        .add_download(ai_add(&url, s.folder.path(), None))
        .unwrap();
    wait_for(&s.core, &again.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn again_downloads_a_second_copy() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = server.url().to_string();
    let mine = finished(&s, &url).await;
    let second = s
        .core
        .add_download(AddDownloadParams {
            again: true,
            ..ai_add(&url, s.folder.path(), None)
        })
        .unwrap();
    let done = wait_for(&s.core, &second.id, DownloadStatus::Completed).await;
    assert_ne!(done.filename, mine.filename);
}

#[tokio::test]
async fn a_browser_add_of_a_finished_link_downloads_as_today() {
    let s = setup_allowing_local();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let url = server.url().to_string();
    finished(&s, &url).await;
    let again = s
        .core
        .add_download(add_params(&url, Some(s.folder.path().to_path_buf())))
        .unwrap();
    wait_for(&s.core, &again.id, DownloadStatus::Completed).await;
}

const BIG: u64 = 1024 * 1024;

/// A big file served slowly (with ranges), so a test can pause it part way.
async fn slow_big() -> TestServer {
    TestServer::start(
        pattern_bytes(BIG),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await
}

/// A file of `len` bytes served fast, with ranges, at any path.
async fn fast_big(len: u64) -> TestServer {
    TestServer::start(pattern_bytes(len), Mode::Normal).await
}

/// Wait until part of the download is saved and its size is known. Progress
/// only moves when the daemon's telemetry ticks, so tick it here.
async fn some_saved(core: &DaemonCore, id: &str) {
    let start = Instant::now();
    loop {
        core.tick_telemetry();
        let d = core.get_status(id).unwrap();
        if d.downloaded_bytes > 0 && d.total_bytes.is_some() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{id} never started: {d:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// An AI download of `url`, paused once some of it is saved.
async fn paused_part_way(s: &Setup, url: &str) -> DownloadSummary {
    let added = s
        .core
        .add_download(ai_add(url, s.folder.path(), None))
        .unwrap();
    some_saved(&s.core, &added.id).await;
    s.core.pause_download(&added.id).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Paused).await
}

fn refresh(id: &str, url: &str) -> RefreshLinkParams {
    RefreshLinkParams {
        id: id.to_string(),
        new_url: url.to_string(),
        ai_app: Some("test-app".to_string()),
    }
}

/// `url` with its host written as `localhost`: another site to rustdm.
fn on_localhost(url: &url::Url) -> String {
    let mut other = url.clone();
    other.set_host(Some("localhost")).unwrap();
    other.to_string()
}

#[tokio::test]
async fn a_paused_download_continues_from_a_new_link_on_the_same_site() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    let new = fast_big(BIG).await;
    let new_link = format!("{}?v=2", new.url().join("/big.iso").unwrap());
    // Same host (127.0.0.1), another port: still the same site.
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, &new_link))
        .await
        .unwrap();
    assert!(!answer.mirror);
    let done = wait_for(&s.core, &paused.id, DownloadStatus::Completed).await;
    let file = s.folder.path().join(&done.filename);
    assert_eq!(std::fs::read(&file).unwrap(), pattern_bytes(BIG));
    let ranged = new
        .requests()
        .iter()
        .filter(|r| r.method == "GET")
        .all(|r| r.range.is_some());
    assert!(ranged, "{:?}", new.requests());
}

#[tokio::test]
async fn a_mirror_with_another_etag_continues() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    let mirror = fast_big(BIG).await;
    mirror.set_etag("\"mirror\"");
    let link = on_localhost(&mirror.url().join("/big.iso").unwrap());
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, &link))
        .await
        .unwrap();
    assert!(answer.mirror);
    let done = wait_for(&s.core, &paused.id, DownloadStatus::Completed).await;
    let file = s.folder.path().join(&done.filename);
    assert_eq!(std::fs::read(&file).unwrap(), pattern_bytes(BIG));
}

#[tokio::test]
async fn the_same_site_with_another_etag_still_fails_as_changed() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    let new = fast_big(BIG).await;
    new.set_etag("\"v2\"");
    let link = new.url().join("/big.iso").unwrap().to_string();
    s.core
        .refresh_link(refresh(&paused.id, &link))
        .await
        .unwrap();
    let failed = wait_for(&s.core, &paused.id, DownloadStatus::Failed).await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some("server file changed between sessions")
    );
}

#[tokio::test]
async fn a_different_size_is_refused() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let old_link = old.url().join("/big.iso").unwrap().to_string();
    let paused = paused_part_way(&s, &old_link).await;
    let other = fast_big(2 * BIG).await;
    let link = other.url().join("/other.iso").unwrap().to_string();
    let err = s
        .core
        .refresh_link(refresh(&paused.id, &link))
        .await
        .unwrap_err();
    assert_eq!(err.code, CODE_REFRESH_REFUSED);
    assert_eq!(
        err.message,
        "that link is a different file (2.0 MiB; the download is 1.0 MiB)."
    );
    assert_eq!(s.core.get_status(&paused.id).unwrap().url, old_link);
}

#[tokio::test]
async fn a_mirror_without_ranges_says_it_starts_over() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    let mirror = TestServer::start(pattern_bytes(BIG), Mode::IgnoreRange).await;
    let link = on_localhost(&mirror.url().join("/big.iso").unwrap());
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, &link))
        .await
        .unwrap();
    assert!(answer.starts_over);
    let done = wait_for(&s.core, &paused.id, DownloadStatus::Completed).await;
    let file = s.folder.path().join(&done.filename);
    assert_eq!(std::fs::read(&file).unwrap(), pattern_bytes(BIG));
}

#[tokio::test]
async fn a_ranged_link_does_not_start_over() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    let new = fast_big(BIG).await;
    let link = new.url().join("/big.iso").unwrap().to_string();
    let answer = s
        .core
        .refresh_link(refresh(&paused.id, &link))
        .await
        .unwrap();
    assert!(!answer.starts_over);
}

/// A server that holds its one answer (a file of `BIG` bytes, with ranges)
/// until `release` is notified; `asked` is notified when the request is in.
async fn held_server(
    asked: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let link = format!(
        "http://localhost:{}/big.iso",
        listener.local_addr().unwrap().port()
    );
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 4096];
        let _ = conn.read(&mut request).await;
        asked.notify_one();
        release.notified().await;
        let answer = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/{BIG}\r\nContent-Length: 1\r\nAccept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\n\r\nx"
        );
        let _ = conn.write_all(answer.as_bytes()).await;
    });
    link
}

#[tokio::test]
async fn a_download_resumed_while_the_new_link_is_looked_at_keeps_its_link() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let old_link = old.url().join("/big.iso").unwrap().to_string();
    let paused = paused_part_way(&s, &old_link).await;
    let asked = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let link = held_server(asked.clone(), release.clone()).await;

    let (refreshed, _) = tokio::join!(s.core.refresh_link(refresh(&paused.id, &link)), async {
        asked.notified().await;
        s.core.resume_download(&paused.id).unwrap();
        release.notify_one();
    });

    let err = refreshed.unwrap_err();
    assert_eq!(err.code, CODE_REFRESH_REFUSED);
    assert!(
        err.message.contains("only a paused or failed download"),
        "{}",
        err.message
    );
    assert_eq!(s.core.get_status(&paused.id).unwrap().url, old_link);
}

#[tokio::test]
async fn refresh_refuses_a_running_download() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let link = old.url().join("/big.iso").unwrap().to_string();
    let added = s
        .core
        .add_download(ai_add(&link, s.folder.path(), None))
        .unwrap();
    some_saved(&s.core, &added.id).await;
    let err = s
        .core
        .refresh_link(refresh(&added.id, &link))
        .await
        .unwrap_err();
    assert_eq!(err.code, CODE_REFRESH_REFUSED);
    assert!(
        err.message.contains("only a paused or failed download"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn a_local_network_link_waits_for_the_ok() {
    let s = setup_allowing_local();
    let old = slow_big().await;
    let paused = paused_part_way(&s, old.url().join("/big.iso").unwrap().as_str()).await;
    // The same queue file, read by a core that keeps the home-network rule.
    drop(old);
    let core = DaemonCore::with_store(QueueStore::in_dir(s._data.path())).unwrap();
    let new = fast_big(BIG).await;
    let link = new.url().join("/big.iso").unwrap().to_string();
    let answer = core.refresh_link(refresh(&paused.id, &link)).await.unwrap();
    assert_eq!(answer.download.status, DownloadStatus::Waiting);
    assert_eq!(
        answer.download.wait_reason,
        Some(WaitReason::LocalNetwork {
            host: "127.0.0.1".to_string()
        })
    );
    // A home-network link is never opened before the user's OK.
    assert!(new.requests().is_empty(), "{:?}", new.requests());
}

#[tokio::test]
async fn a_new_link_after_a_mismatch_downloads_a_new_copy() {
    let s = setup_allowing_local();
    let right = vec![7u8; BODY_LEN as usize];
    let wrong = TestServer::start(pattern_bytes(BODY_LEN), Mode::Normal).await;
    let added = checked_add(&s, wrong.url().as_str(), &sha_of(&right)).await;
    let first = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert_eq!(first.checksum, Some(ChecksumState::Mismatch));
    let mirror = TestServer::start(right.clone(), Mode::Normal).await;
    let link = on_localhost(&mirror.url());
    let answer = s
        .core
        .refresh_link(refresh(&added.id, &link))
        .await
        .unwrap();
    // A new copy: nothing of the mismatched one carries over.
    assert_eq!(answer.download.checksum, None);
    assert_eq!(answer.download.downloaded_bytes, 0);
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
    assert_ne!(done.filename, first.filename);
    let kept = s.folder.path().join(&first.filename);
    assert_eq!(std::fs::read(kept).unwrap(), pattern_bytes(BODY_LEN));
    assert_eq!(
        std::fs::read(s.folder.path().join(&done.filename)).unwrap(),
        right
    );
}

// Made unreadable with Unix permissions.
#[cfg(unix)]
#[tokio::test]
async fn resume_after_a_failed_check_only_checks_again() {
    let hold = std::sync::Arc::new(tokio::sync::Notify::new());
    let s = setup_with(|core| {
        core.allowing_local_network()
            .with_check_hold(hold.clone())
            .with_recheck_after(Duration::from_millis(10))
    });
    let body = pattern_bytes(BODY_LEN);
    let server = TestServer::start(body.clone(), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &sha_of(&body)).await;
    let checking = wait_until(&s.core, &added.id, |d| {
        d.checksum == Some(ChecksumState::Checking)
    })
    .await;
    let file = s.folder.path().join(&checking.filename);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    hold.notify_one();
    let failed = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert!(
        failed
            .error_message
            .as_deref()
            .is_some_and(|m| m.starts_with("Couldn't check the file")),
        "{failed:?}"
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let asked = server.requests().len();
    s.core.resume_download(&added.id).unwrap();
    hold.notify_one();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
    assert_eq!(done.filename, checking.filename);
    assert_eq!(server.requests().len(), asked, "it downloaded again");
}

#[tokio::test]
async fn a_check_whose_file_is_gone_downloads_without_the_old_state() {
    let hold = std::sync::Arc::new(tokio::sync::Notify::new());
    let s = setup_with(|core| core.allowing_local_network().with_check_hold(hold.clone()));
    let body = pattern_bytes(BODY_LEN);
    let server = TestServer::start(body.clone(), Mode::Normal).await;
    let added = checked_add(&s, server.url().as_str(), &sha_of(&body)).await;
    let checking = wait_until(&s.core, &added.id, |d| {
        d.checksum == Some(ChecksumState::Checking)
    })
    .await;
    s.core.pause_download(&added.id).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Paused).await;
    std::fs::remove_file(s.folder.path().join(&checking.filename)).unwrap();
    s.core.resume_download(&added.id).unwrap();
    assert_eq!(s.core.get_status(&added.id).unwrap().checksum, None);
    hold.notify_one();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.checksum, Some(ChecksumState::Verified));
}
