//! Phase 3: a browser download waits for the user to pick its folder
//! ("Ask where to save"), `download.place` starts it there, and "Sort by file
//! type" puts new downloads in a folder for their type.

mod common;

use common::*;
use rustdm::file_type::FileType;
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

fn image(server: &TestServer, name: &str) -> AddDownloadParams {
    AddDownloadParams {
        filename: Some(name.to_string()),
        ..browser(server.url().join(name).unwrap().as_str())
    }
}

/// Start `id` in `folder`, with the tick on or off.
fn place(s: &Setup, id: &str, folder: &std::path::Path, remember: bool) {
    s.core
        .place_download(PlaceParams {
            id: id.to_string(),
            folder: folder.to_path_buf(),
            remember,
            ..Default::default()
        })
        .unwrap();
}

#[tokio::test]
async fn a_remembered_folder_is_offered_for_the_next_files_of_that_type() {
    let s = setup();
    let server = small_file().await;
    let usual = s.core.get_defaults().folder;
    let wallpapers = s.folder.path().join("wallpapers");
    let first = s.core.add_download(image(&server, "1.jpg")).unwrap();
    let waiting = s.core.add_download(image(&server, "2.png")).unwrap();
    let archive = s.core.add_download(image(&server, "3.zip")).unwrap();
    assert_eq!(first.destination, usual);

    place(&s, &first.id, &wallpapers, true);

    let folder_of = |id: &str| s.core.get_status(id).unwrap().destination;
    assert_eq!(folder_of(&waiting.id), wallpapers, "it already waited");
    assert_eq!(folder_of(&archive.id), usual, "another type");
    wait_for(&s.core, &first.id, DownloadStatus::Completed).await;
    let next = s.core.add_download(image(&server, "4.jpg")).unwrap();
    assert_eq!(next.destination, wallpapers);
    let kept = restarted(&s).get_defaults().offered_folder(FileType::Image);
    assert_eq!(kept, wallpapers, "after rustdm starts again too");

    // Unticked, another folder is for this one download only.
    place(&s, &next.id, &s.folder.path().join("once"), false);
    let after = s.core.add_download(image(&server, "5.jpg")).unwrap();
    assert_eq!(after.destination, wallpapers);

    // The usual folder again: nothing is remembered any more.
    place(&s, &after.id, &usual, true);
    assert!(s.core.get_defaults().remembered.is_empty());
}

#[tokio::test]
async fn without_asking_a_file_goes_straight_to_the_remembered_folder() {
    let s = setup();
    let server = small_file().await;
    let wallpapers = s.folder.path().join("wallpapers");
    let first = s.core.add_download(image(&server, "1.jpg")).unwrap();
    place(&s, &first.id, &wallpapers, true);
    wait_for(&s.core, &first.id, DownloadStatus::Completed).await;
    s.core
        .set_defaults(SetDefaultsParams {
            ask_where_to_save: Some(false),
            ..Default::default()
        })
        .unwrap();

    let second = s.core.add_download(image(&server, "2.jpg")).unwrap();

    let done = wait_for(&s.core, &second.id, DownloadStatus::Completed).await;
    assert_eq!(done.destination, wallpapers.join("2.jpg"));
}

#[tokio::test]
async fn an_offered_folder_that_cannot_be_used_is_the_boxs_to_say() {
    let s = setup();
    let server = small_file().await;
    let usual = s.folder.path().join("usual");
    std::fs::create_dir(&usual).unwrap();
    s.core
        .set_defaults(SetDefaultsParams {
            folder: Some(usual.clone()),
            ..Default::default()
        })
        .unwrap();
    std::fs::remove_dir(&usual).unwrap();
    std::fs::write(&usual, b"a file now").unwrap();

    let added = s.core.add_download(image(&server, "1.jpg")).unwrap();
    assert_eq!(added.status, DownloadStatus::Waiting);

    let refused = s.core.place_download(PlaceParams {
        id: added.id.clone(),
        folder: usual,
        ..Default::default()
    });
    assert!(refused.is_err());
    place(&s, &added.id, &s.folder.path().join("other"), false);
    wait_for(&s.core, &added.id, DownloadStatus::Completed).await;
}
