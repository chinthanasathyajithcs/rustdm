//! The real Google Drive, by hand only: CI never contacts it. At most 1 MB.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{AddDownloadParams, DownloadStatus, LinkCheckParams, LinkKind};
use std::time::{Duration, Instant};

fn core(dir: &std::path::Path) -> DaemonCore {
    DaemonCore::with_store(QueueStore::in_dir(dir)).unwrap()
}

#[tokio::test]
#[ignore = "touches Google Drive; run by hand"]
async fn gdowns_public_folder_of_100_files_lists_100() {
    let dir = tempfile::tempdir().unwrap();
    let found = core(dir.path())
        .check_link(LinkCheckParams {
            url: "https://drive.google.com/drive/folders/1gd3xLkmjT8IckN6WtMbyFZvLR4exRIkn"
                .to_string(),
            ai: true,
        })
        .await
        .unwrap();
    assert_eq!(found.kind, LinkKind::Folder, "{found:?}");
    assert_eq!(found.folder.unwrap().files.len(), 100);
}

#[tokio::test]
#[ignore = "touches Google Drive; run by hand"]
async fn a_small_public_file_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path());
    let added = core
        .add_download(AddDownloadParams {
            url:
                "https://drive.google.com/file/d/1cKSdgtWrPgvEsBGmjWALOH33taGyVXKb/view?usp=sharing"
                    .to_string(),
            destination: Some(dir.path().join("files")),
            filename: None,
            connections: None,
            max_bytes_per_sec: None,
            context: None,
            quality: None,
            added_by: None,
            choice_id: None,
            page: None,
            ..Default::default()
        })
        .unwrap();
    let start = Instant::now();
    while core.get_status(&added.id).unwrap().status != DownloadStatus::Completed {
        assert!(start.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let saved = std::fs::read(dir.path().join("files").join("spam.txt")).unwrap();
    assert_eq!(saved.len(), 5);
}

#[tokio::test]
#[ignore = "touches Google Drive; run by hand"]
async fn a_big_public_file_was_not_scanned() {
    let dir = tempfile::tempdir().unwrap();
    let found = core(dir.path())
        .check_link(LinkCheckParams {
            url: "https://drive.google.com/file/d/1l_5RK28JRL19wpT22B-DY9We3TVXnnQQ/view"
                .to_string(),
            ai: true,
        })
        .await
        .unwrap();
    assert_eq!(found.size_bytes, Some(498_881_336), "{found:?}");
    assert_eq!(found.resumable, Some(true));
    assert!(found.unscanned);
}
