//! Phase 3: a browser download waits for the user to pick its folder
//! ("Ask where to save"), `download.place` starts it there, and "Sort by file
//! type" puts new downloads in a folder for their type.

mod common;

use common::*;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, PlaceParams, SetDefaultsParams, WaitReason,
};
use rustdm::testing::{pattern_bytes, Mode, TestServer};

async fn small_file() -> TestServer {
    TestServer::start(pattern_bytes(4096), Mode::Normal).await
}

fn browser(url: &str) -> AddDownloadParams {
    AddDownloadParams {
        url: url.to_string(),
        added_by: Some(AddedBy::Browser),
        filename: Some("from-browser.bin".to_string()),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_browser_download_waits_for_its_folder_and_starts_where_it_is_placed() {
    let s = setup();
    let server = small_file().await;
    let added = s.core.add_download(browser(server.url().as_str())).unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);
    assert_eq!(added.wait_reason, Some(WaitReason::ChooseFolder));
    assert!(
        s.core.allow_download(&added.id).is_err(),
        "a plain OK does not pick a folder"
    );

    let mine = s.folder.path().join("picked");
    let placed = s
        .core
        .place_download(PlaceParams {
            id: added.id.clone(),
            folder: mine.clone(),
            filename: Some("renamed.bin".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_ne!(placed.status, DownloadStatus::Waiting);
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(done.destination, mine.join("renamed.bin"));
    assert_eq!(std::fs::read(mine.join("renamed.bin")).unwrap().len(), 4096);

    let again = s.core.place_download(PlaceParams {
        id: added.id,
        folder: mine,
        ..Default::default()
    });
    assert!(again.is_err(), "it no longer waits");
}

#[tokio::test]
async fn with_ask_where_to_save_off_a_browser_download_starts() {
    let s = setup();
    s.core
        .set_defaults(SetDefaultsParams {
            ask_where_to_save: Some(false),
            ..Default::default()
        })
        .unwrap();
    let server = small_file().await;
    let added = s.core.add_download(browser(server.url().as_str())).unwrap();
    assert_ne!(added.status, DownloadStatus::Waiting);
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
}

#[tokio::test]
async fn your_own_download_never_waits_for_a_folder() {
    let s = setup();
    let server = small_file().await;
    let added = s
        .core
        .add_download(AddDownloadParams {
            url: server.url().to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(added.wait_reason, None);
}

#[tokio::test]
async fn sorting_by_type_saves_into_the_type_folder() {
    let s = setup();
    s.core
        .set_defaults(SetDefaultsParams {
            sort_by_type: Some(true),
            ..Default::default()
        })
        .unwrap();
    let server = small_file().await;
    let added = s
        .core
        .add_download(AddDownloadParams {
            url: server.url().to_string(),
            filename: Some("tune.mp3".to_string()),
            ..Default::default()
        })
        .unwrap();
    let done = wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
    assert_eq!(
        done.destination,
        s.folder.path().join("Music").join("tune.mp3")
    );
}
