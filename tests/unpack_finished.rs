//! Archives that unpack by themselves: asked for one download before it is
//! finished, or for every download in Settings.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{
    AddDownloadParams, DownloadStatus, DownloadSummary, SetDefaultsParams, UnpackParams,
    UnpackState,
};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);
/// Slow enough that the download is still running when the test looks.
const SLOW: Mode = Mode::Throttle {
    bytes_per_sec: 20_000,
};

/// A zip with one file, big enough to take a moment from a slow server.
fn zip_bytes() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("inside.bin", stored).unwrap();
    zip.write_all(&pattern_bytes(20_000)).unwrap();
    zip.finish().unwrap();
    out.into_inner()
}

fn add(core: &DaemonCore, server: &TestServer, name: &str, dir: &Path) -> String {
    let params = AddDownloadParams {
        url: server.url().join(&format!("/{name}")).unwrap().to_string(),
        destination: Some(dir.to_path_buf()),
        connections: Some(1),
        ..Default::default()
    };
    core.add_download(params).unwrap().id
}

fn unpack(core: &DaemonCore, id: &str) -> DownloadSummary {
    core.unpack_by(UnpackParams {
        id: id.to_string(),
        password: None,
        by: None,
        ai_app: None,
    })
    .unwrap()
}

fn unpack_every_archive(core: &DaemonCore) {
    core.set_defaults(SetDefaultsParams {
        unpack_finished: Some(true),
        ..Default::default()
    })
    .unwrap();
}

async fn wait_until(
    core: &DaemonCore,
    id: &str,
    done: impl Fn(&DownloadSummary) -> bool,
) -> DownloadSummary {
    let deadline = Instant::now() + WAIT;
    loop {
        let summary = core.get_status(id).unwrap();
        if done(&summary) {
            return summary;
        }
        assert!(Instant::now() < deadline, "{summary:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn completed(d: &DownloadSummary) -> bool {
    d.status == DownloadStatus::Completed
}

/// Unpacking was tried and has ended, well or not.
fn tried(d: &DownloadSummary) -> bool {
    d.unpack
        .as_ref()
        .is_some_and(|u| !matches!(u, UnpackState::Running { .. }))
}

#[tokio::test]
async fn a_download_asked_for_while_it_runs_is_unpacked_when_it_is_finished() {
    let server = TestServer::start(zip_bytes(), SLOW).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    let id = add(&core, &server, "tool.zip", dir.path());

    let asked = unpack(&core, &id);
    assert!(asked.unpack_when_done);
    assert_eq!(asked.unpack, None);

    let done = wait_until(&core, &id, tried).await;
    let folder = dir.path().join("tool");
    assert_eq!(
        done.unpack,
        Some(UnpackState::Done {
            folder: folder.clone(),
            files: 1
        })
    );
    assert!(!done.unpack_when_done, "it is done, not planned");
    assert!(folder.join("inside.bin").is_file());
}

#[tokio::test]
async fn asking_again_takes_it_back() {
    let server = TestServer::start(zip_bytes(), SLOW).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    let id = add(&core, &server, "tool.zip", dir.path());
    assert!(unpack(&core, &id).unpack_when_done);
    assert!(!unpack(&core, &id).unpack_when_done);

    let done = wait_until(&core, &id, completed).await;
    assert_eq!(done.unpack, None);
}

#[tokio::test]
async fn with_the_setting_on_every_archive_is_unpacked_and_other_files_are_not() {
    let server = TestServer::start(zip_bytes(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    let before = add(&core, &server, "off.zip", dir.path());
    let off = wait_until(&core, &before, completed).await;
    assert_eq!(off.unpack, None, "off unless turned on");

    unpack_every_archive(&core);
    let zip = add(&core, &server, "on.zip", dir.path());
    let other = add(&core, &server, "on.bin", dir.path());
    let done = wait_until(&core, &zip, tried).await;
    assert!(matches!(done.unpack, Some(UnpackState::Done { .. })));
    let other = wait_until(&core, &other, completed).await;
    assert_eq!(other.unpack, None);
}

#[tokio::test]
async fn a_set_waits_for_every_part_and_is_unpacked_once_from_the_first() {
    let quick = TestServer::start(pattern_bytes(1000), Mode::Normal).await;
    let slow = TestServer::start(pattern_bytes(12_000), SLOW).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    unpack_every_archive(&core);
    let second = add(&core, &slow, "game.7z.002", dir.path());
    let first = add(&core, &quick, "game.7z.001", dir.path());

    wait_until(&core, &first, completed).await;
    assert_eq!(core.get_status(&first).unwrap().unpack, None, "too early");
    wait_until(&core, &second, completed).await;
    // These aren't real parts, so it fails (or there is no 7-Zip here).
    wait_until(&core, &first, tried).await;
    assert_eq!(core.get_status(&second).unwrap().unpack, None);
}

#[tokio::test]
async fn an_old_entry_with_the_same_name_is_not_a_part() {
    let broken = TestServer::start(zip_bytes(), Mode::Status(404)).await;
    let works = TestServer::start(zip_bytes(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    unpack_every_archive(&core);
    let failed = add(&core, &broken, "tool.zip", dir.path());
    wait_until(&core, &failed, |d| d.status == DownloadStatus::Failed).await;

    let id = add(&core, &works, "tool.zip", dir.path());
    let done = wait_until(&core, &id, tried).await;
    assert!(
        matches!(done.unpack, Some(UnpackState::Done { .. })),
        "{done:?}"
    );
}

#[tokio::test]
async fn a_newer_file_with_the_same_name_is_unpacked_too() {
    let server = TestServer::start(zip_bytes(), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    unpack_every_archive(&core);
    // Which entry was taken used to depend on the order of a map.
    for _ in 0..6 {
        let id = add(&core, &server, "tool.zip", dir.path());
        let done = wait_until(&core, &id, tried).await;
        assert!(
            matches!(done.unpack, Some(UnpackState::Done { .. })),
            "{done:?}"
        );
        std::fs::remove_file(dir.path().join("tool.zip")).unwrap();
    }
}

#[tokio::test]
async fn a_file_that_turns_out_to_be_no_archive_says_so() {
    let server = TestServer::start(pattern_bytes(9_000), SLOW).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    let id = add(&core, &server, "book.pdf", dir.path());
    unpack(&core, &id);
    let done = wait_until(&core, &id, tried).await;
    assert!(
        matches!(&done.unpack, Some(UnpackState::Failed { error }) if error.contains("isn't an archive")),
        "{done:?}"
    );
}

#[tokio::test]
async fn the_wish_is_still_there_after_a_restart() {
    let server = TestServer::start(zip_bytes(), SLOW).await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let start = || DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let core = start();
    let id = add(&core, &server, "tool.zip", dir.path());
    unpack(&core, &id);
    core.pause_download(&id).unwrap();
    wait_until(&core, &id, |d| d.status == DownloadStatus::Paused).await;
    drop(core);

    let core = start();
    assert!(core.get_status(&id).unwrap().unpack_when_done);
    core.resume_download(&id).unwrap();
    let done = wait_until(&core, &id, tried).await;
    assert!(matches!(done.unpack, Some(UnpackState::Done { .. })));
}
