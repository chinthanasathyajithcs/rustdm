//! Google Drive and Dropbox links through a real daemon core (spec MCP1b,
//! section 5). A test server stands in for the sites.

use rustdm::cloud::{CloudHosts, FOLDER_HINT, GOOGLE_DOC_HINT, ONEDRIVE_HINT};
use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, DownloadSummary, SetDefaultsParams,
    SetLimitsParams, CODE_DUPLICATE_DOWNLOAD, CODE_INVALID_PARAMS,
};
use rustdm::testing::{pattern_bytes, Route, TestServer};
use std::time::{Duration, Instant};

const ID: &str = "1AbC-def_GHIjklMNOpqrSTUvwxYZ01234";

struct Setup {
    _data: tempfile::TempDir,
    folder: tempfile::TempDir,
    core: DaemonCore,
    server: TestServer,
}

fn hosts(server: &TestServer) -> CloudHosts {
    CloudHosts {
        drive_files: server.url(),
        drive_folders: server.url(),
        dropbox: server.url(),
        sign_in: "localhost".to_string(),
    }
}

async fn setup(routes: Vec<(&str, Route)>) -> Setup {
    let server = TestServer::start_routes(
        routes
            .into_iter()
            .map(|(path, route)| (path.to_string(), route))
            .collect(),
    )
    .await;
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .allowing_local_network()
        .with_cloud_hosts(hosts(&server));
    core.set_defaults(SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    Setup {
        _data: data,
        folder,
        core,
        server,
    }
}

fn drive_link() -> String {
    format!("https://drive.google.com/file/d/{ID}/view?usp=sharing")
}

fn add(url: &str) -> AddDownloadParams {
    AddDownloadParams {
        url: url.to_string(),
        destination: None,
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

fn file(len: u64, name: &str) -> Route {
    Route::ok(pattern_bytes(len)).with_header(
        "Content-Disposition",
        &format!("attachment; filename=\"{name}\""),
    )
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
async fn a_drive_link_downloads_the_file() {
    let s = setup(vec![("/download", file(4096, "notes.pdf"))]).await;
    let added = s.core.add_download(add(&drive_link())).unwrap();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.filename, "notes.pdf");
    let saved = std::fs::read(s.folder.path().join("notes.pdf")).unwrap();
    assert_eq!(saved, pattern_bytes(4096));
}

#[tokio::test]
async fn a_dropbox_file_is_named_from_its_link() {
    let s = setup(vec![(
        "/scl/fi/k1/report%20v2.pdf",
        Route::ok(pattern_bytes(2048))
            .with_header("Content-Disposition", "attachment; filename=unspecified"),
    )])
    .await;
    let link = "https://www.dropbox.com/scl/fi/k1/report%20v2.pdf?rlkey=r&dl=0";
    let added = s.core.add_download(add(link)).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert!(s.folder.path().join("report v2.pdf").exists());
}

#[tokio::test]
async fn two_forms_of_one_drive_link_are_one_download() {
    let s = setup(vec![("/download", file(4096, "a.bin").throttled(512))]).await;
    s.core.add_download(add(&drive_link())).unwrap();
    let again = format!("https://drive.google.com/open?id={ID}");
    let refused = s.core.add_download(add(&again)).unwrap_err();
    assert_eq!(refused.code, CODE_DUPLICATE_DOWNLOAD);
}

#[tokio::test]
async fn a_name_the_user_gave_wins() {
    let s = setup(vec![("/scl/fi/k1/a.pdf", file(1024, "unspecified"))]).await;
    let added = s
        .core
        .add_download(AddDownloadParams {
            filename: Some("mine.pdf".to_string()),
            ..add("https://www.dropbox.com/scl/fi/k1/a.pdf?rlkey=r")
        })
        .unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert!(s.folder.path().join("mine.pdf").exists());
}

#[tokio::test]
async fn folders_docs_and_onedrive_are_refused_with_their_hint() {
    let s = setup(vec![]).await;
    for (link, hint) in [
        (
            format!("https://drive.google.com/drive/folders/{ID}"),
            FOLDER_HINT,
        ),
        (
            format!("https://docs.google.com/document/d/{ID}/edit"),
            GOOGLE_DOC_HINT,
        ),
        ("https://1drv.ms/f/s!Abc".to_string(), ONEDRIVE_HINT),
    ] {
        let refused = s.core.add_download(add(&link)).unwrap_err();
        assert_eq!(refused.code, CODE_INVALID_PARAMS, "{link}");
        assert_eq!(refused.message, hint, "{link}");
    }
    assert!(s.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_browser_add_is_left_alone() {
    // One slow download holds the only slot, so nothing here reaches the real sites.
    let s = setup(vec![(
        "/slow.bin",
        Route::ok(pattern_bytes(1 << 20)).throttled(1024),
    )])
    .await;
    s.core
        .set_limits(SetLimitsParams {
            max_active: Some(1),
            max_bytes_per_sec: None,
        })
        .unwrap();
    let slow = s.server.url().join("/slow.bin").unwrap();
    s.core.add_download(add(slow.as_str())).unwrap();
    for link in [drive_link(), "https://1drv.ms/f/s!Abc".to_string()] {
        let added = s
            .core
            .add_download(AddDownloadParams {
                added_by: Some(AddedBy::Browser),
                ..add(&link)
            })
            .unwrap();
        assert_eq!(added.url, link);
        assert_eq!(added.status, DownloadStatus::Queued);
    }
}

#[tokio::test]
async fn an_ai_drive_download_outside_the_folder_waits() {
    let s = setup(vec![("/download", file(4096, "notes.pdf"))]).await;
    let elsewhere = tempfile::tempdir().unwrap();
    let added = s
        .core
        .add_download(AddDownloadParams {
            destination: Some(elsewhere.path().join("x")),
            added_by: Some(AddedBy::Ai),
            ..add(&drive_link())
        })
        .unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert!(added.url.contains("/download?id="), "{}", added.url);
    assert!(s.server.requests().is_empty());
}
