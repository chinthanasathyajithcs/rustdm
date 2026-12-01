//! The rules rdmd keeps for downloads Claude adds (spec MCP1, section 4), and
//! the "from the internet" mark every finished download gets.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{AddDownloadParams, DownloadStatus, DownloadSummary};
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
