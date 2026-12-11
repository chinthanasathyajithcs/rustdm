//! Helpers shared by the Ask-me and activity tests: a daemon core with a
//! saved queue and its own download folder, AI adds, and waiting for states.
#![allow(dead_code)]

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, DownloadSummary, RefreshLinkParams,
    SetDefaultsParams,
};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const BIG: u64 = 1024 * 1024;

pub struct Setup {
    pub data: tempfile::TempDir,
    pub folder: tempfile::TempDir,
    pub core: DaemonCore,
}

/// A core saving to its own folder, whose download folder is `folder`. Test
/// servers run on 127.0.0.1, so the home-network rule is off.
pub fn setup() -> Setup {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = core_in(&data, &folder);
    Setup { data, folder, core }
}

/// Another core over the same saved queue: rdmd started again.
pub fn restarted(s: &Setup) -> DaemonCore {
    core_in(&s.data, &s.folder)
}

fn core_in(data: &tempfile::TempDir, folder: &tempfile::TempDir) -> DaemonCore {
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .allowing_local_network();
    core.set_defaults(SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ..SetDefaultsParams::default()
    })
    .unwrap();
    core
}

pub fn set_ask_me(core: &DaemonCore, on: bool) {
    core.set_defaults(SetDefaultsParams {
        ask_before_ai_downloads: Some(on),
        ..SetDefaultsParams::default()
    })
    .unwrap();
}

pub fn yours(url: &str, folder: Option<PathBuf>) -> AddDownloadParams {
    AddDownloadParams {
        url: url.to_string(),
        destination: folder,
        ..Default::default()
    }
}

pub fn ai(url: &str, folder: Option<PathBuf>) -> AddDownloadParams {
    AddDownloadParams {
        added_by: Some(AddedBy::Ai),
        ai_app: Some("codex".to_string()),
        ..yours(url, folder)
    }
}

pub fn refresh(id: &str, url: &str) -> RefreshLinkParams {
    RefreshLinkParams {
        id: id.to_string(),
        new_url: url.to_string(),
        ai_app: Some("codex".to_string()),
    }
}

/// A big file served slowly (with ranges), so a test can pause it part way.
pub async fn slow_big() -> TestServer {
    TestServer::start(
        pattern_bytes(BIG),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await
}

/// A file of `BIG` bytes served fast, with ranges, at any path.
pub async fn fast_big() -> TestServer {
    TestServer::start(pattern_bytes(BIG), Mode::Normal).await
}

pub async fn wait_until(
    core: &DaemonCore,
    id: &str,
    done: impl Fn(&DownloadSummary) -> bool,
) -> DownloadSummary {
    let start = Instant::now();
    loop {
        core.tick_telemetry();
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

pub async fn wait_for(core: &DaemonCore, id: &str, status: DownloadStatus) -> DownloadSummary {
    wait_until(core, id, |d| d.status == status).await
}

/// `params` added and paused once part of it is saved.
pub async fn paused_part_way(core: &DaemonCore, params: AddDownloadParams) -> DownloadSummary {
    let added = core.add_download(params).unwrap();
    wait_until(core, &added.id, |d| {
        d.downloaded_bytes > 0 && d.total_bytes.is_some()
    })
    .await;
    core.pause_download(&added.id).unwrap();
    wait_for(core, &added.id, DownloadStatus::Paused).await
}
