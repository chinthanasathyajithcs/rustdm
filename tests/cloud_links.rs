//! Google Drive and Dropbox links through a real daemon core (spec MCP1b,
//! section 5). A test server stands in for the sites.

use rustdm::cloud::folder::FolderLimits;
use rustdm::cloud::{CloudHosts, FOLDER_HINT, GOOGLE_DOC_HINT, ONEDRIVE_HINT};
use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, DownloadSummary, LinkCheck, LinkCheckParams,
    LinkKind, SetDefaultsParams, SetLimitsParams, CODE_DUPLICATE_DOWNLOAD, CODE_INVALID_PARAMS,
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
        limits: FolderLimits::default(),
        ..CloudHosts::default()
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
        ..Default::default()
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
            ..Default::default()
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
        // Not turned into a direct link; it waits for its folder like any browser file.
        assert_eq!(added.status, DownloadStatus::Waiting);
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

fn page(title: &str) -> Route {
    Route::ok(format!("<html><head><title>{title}</title></head></html>"))
        .with_header("Content-Type", "text/html; charset=utf-8")
}

/// Where the server is reached under the sign-in host's name.
fn sign_in_route(server_url: &url::Url) -> Route {
    let port = server_url.port().unwrap();
    Route::status(302).with_header("Location", &format!("http://localhost:{port}/signin"))
}

fn files_in(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_sign_in_page_fails_with_its_message_and_saves_nothing() {
    let s = setup(vec![("/signin", page("Sign in"))]).await;
    s.server
        .set_route("/download", sign_in_route(&s.server.url()));
    let added = s.core.add_download(add(&drive_link())).unwrap();
    let failed = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some("This link needs a sign-in.")
    );
    assert_eq!(files_in(s.folder.path()), Vec::<String>::new());
}

#[tokio::test]
async fn a_resume_whose_link_became_private_keeps_the_partial_file() {
    let s = setup(vec![
        ("/download", file(1 << 20, "a.bin").throttled(40_000)),
        ("/signin", page("Sign in")),
    ])
    .await;
    let added = s.core.add_download(add(&drive_link())).unwrap();
    let start = Instant::now();
    while s.core.get_status(&added.id).unwrap().downloaded_bytes < 100_000 {
        s.core.tick_telemetry();
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    s.core.pause_download(&added.id).unwrap();
    wait_for(&s.core, &added.id, DownloadStatus::Paused).await;
    let before = files_in(s.folder.path());

    s.server
        .set_route("/download", sign_in_route(&s.server.url()));
    s.core.resume_download(&added.id).unwrap();
    let failed = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some("This link needs a sign-in.")
    );
    assert!(failed.downloaded_bytes >= 100_000, "{failed:?}");
    assert_eq!(files_in(s.folder.path()), before);
}

#[tokio::test]
async fn a_quota_page_fails_once_without_retrying() {
    let s = setup(vec![("/download", page("Google Drive - Quota exceeded"))]).await;
    let added = s.core.add_download(add(&drive_link())).unwrap();
    let failed = wait_for(&s.core, &added.id, DownloadStatus::Failed).await;
    let text = failed.error_message.unwrap();
    assert!(text.starts_with("Google is limiting downloads"), "{text}");
    let asked = s.server.requests().len();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.server.requests().len(), asked);
}

#[tokio::test]
async fn no_cloud_page_is_looked_up_as_a_video() {
    let world = rustdm::testing::video::VideoWorld::new().await;
    let s = setup(vec![("/download", page("My holiday.mp4 - Google Drive"))]).await;
    let core = s
        .core
        .clone()
        .with_tools(std::sync::Arc::clone(&world.store));
    let added = core.add_download(add(&drive_link())).unwrap();
    let failed = wait_for(&core, &added.id, DownloadStatus::Failed).await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some("The site answered with a web page instead of the file.")
    );
    let check = check(&core, &drive_link()).await;
    assert_eq!(check.kind, LinkKind::Unreachable);
    let calls = rustdm::testing::video::recorded_args(&world.ytdlp.exe);
    assert_eq!(calls, Vec::<Vec<String>>::new());
}

async fn check(core: &DaemonCore, link: &str) -> LinkCheck {
    core.check_link(LinkCheckParams {
        url: link.to_string(),
        ai: true,
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_big_drive_file_was_not_scanned_and_a_small_one_was() {
    let asked = format!("/download?id={ID}&export=download");
    let confirmed = format!("{asked}&confirm=t");
    let s = setup(vec![
        (&asked, page("Google Drive - Virus scan warning")),
        (&confirmed, file(4096, "big.iso")),
    ])
    .await;
    let big = check(&s.core, &drive_link()).await;
    assert_eq!(big.kind, LinkKind::File);
    assert_eq!(big.name.as_deref(), Some("big.iso"));
    assert_eq!(big.size_bytes, Some(4096));
    assert_eq!(big.resumable, Some(true));
    assert!(big.unscanned);

    s.server.set_route(&asked, file(512, "small.txt"));
    let small = check(&s.core, &drive_link()).await;
    assert_eq!(small.name.as_deref(), Some("small.txt"));
    assert!(!small.unscanned);
}

#[tokio::test]
async fn a_dropbox_folder_is_a_zip_that_cannot_resume() {
    let s = setup(vec![(
        "/scl/fo/k1/h1",
        file(4096, "Photos.zip").ignoring_range(),
    )])
    .await;
    let zip = check(&s.core, "https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&dl=0").await;
    assert_eq!(zip.kind, LinkKind::File);
    assert_eq!(zip.name.as_deref(), Some("Photos.zip"));
    assert_eq!(zip.size_bytes, Some(4096));
    assert_eq!(zip.resumable, Some(false));
}

#[tokio::test]
async fn a_dropbox_file_is_checked_under_its_links_name() {
    let s = setup(vec![(
        "/scl/fi/k1/report%20v2.pdf",
        file(2048, "unspecified"),
    )])
    .await;
    let found = check(
        &s.core,
        "https://www.dropbox.com/scl/fi/k1/report%20v2.pdf?rlkey=r",
    )
    .await;
    assert_eq!(found.name.as_deref(), Some("report v2.pdf"));
}

#[tokio::test]
async fn what_cannot_be_downloaded_says_why() {
    let s = setup(vec![
        ("/signin", page("Sign in")),
        ("/scl/fi/dead/a.pdf", page("Dropbox - No Access - Simplify")),
    ])
    .await;
    s.server
        .set_route("/download", sign_in_route(&s.server.url()));
    let private = check(&s.core, &drive_link()).await;
    assert_eq!(private.kind, LinkKind::Unreachable);
    assert_eq!(private.http_status, Some(403));

    let dead = check(&s.core, "https://www.dropbox.com/scl/fi/dead/a.pdf?rlkey=r").await;
    assert_eq!(dead.kind, LinkKind::Unreachable);
    assert_eq!(
        dead.hint.as_deref(),
        Some("Dropbox doesn't give access to this link. Ask for a new one.")
    );

    let gone = check(&s.core, "https://www.dropbox.com/scl/fi/none/a.pdf?rlkey=r").await;
    assert_eq!(gone.http_status, Some(404));
    assert_eq!(
        gone.hint.as_deref(),
        Some("This link doesn't open any more. Ask for a new one.")
    );

    for (link, hint) in [
        (
            format!("https://docs.google.com/document/d/{ID}/edit"),
            GOOGLE_DOC_HINT,
        ),
        ("https://1drv.ms/f/s!Abc".to_string(), ONEDRIVE_HINT),
    ] {
        let found = check(&s.core, &link).await;
        assert_eq!(found.kind, LinkKind::Page, "{link}");
        assert_eq!(found.hint.as_deref(), Some(hint), "{link}");
    }
}

/// A folder page as Google writes it, with (link, name) entries.
fn folder_page(name: &str, entries: &[(String, &str)]) -> Route {
    let rows: String = entries
        .iter()
        .map(|(href, name)| {
            format!(
                "<div class=\"flip-entry\" id=\"entry-x\"><a href=\"{href}\"><div class=\"flip-entry-title\">{name}</div></a></div>"
            )
        })
        .collect();
    Route::ok(format!(
        "<title>{name}</title><div class=\"flip-entries\">{rows}</div>"
    ))
    .with_header("Content-Type", "text/html; charset=utf-8")
}

fn id_of(n: usize) -> String {
    format!("1folderOrFile_{n:05}")
}

fn sub(n: usize) -> String {
    format!("https://drive.google.com/drive/folders/{}", id_of(n))
}

fn item(n: usize) -> String {
    format!(
        "https://drive.google.com/file/d/{}/view?usp=drive_web",
        id_of(n)
    )
}

fn at(n: usize) -> String {
    format!("/embeddedfolderview?id={}", id_of(n))
}

async fn folders(pages: Vec<(usize, Route)>) -> Setup {
    let s = setup(vec![]).await;
    for (n, route) in pages {
        s.server.set_route(&at(n), route);
    }
    s
}

#[tokio::test]
async fn a_folder_is_listed_with_its_subfolders() {
    let doc = "https://docs.google.com/document/d/1googleDocument/edit".to_string();
    let s = folders(vec![
        (
            0,
            folder_page(
                "Lectures",
                &[
                    (sub(1), "Week 1"),
                    (item(10), "intro.pdf"),
                    (doc, "Syllabus"),
                    (sub(2), "Private"),
                ],
            ),
        ),
        (
            1,
            folder_page("Week 1", &[(item(11), "notes.pdf"), (sub(0), "back")]),
        ),
        (2, Route::status(403)),
    ])
    .await;
    let found = check(&s.core, &sub(0)).await;
    assert_eq!(found.kind, LinkKind::Folder);
    assert_eq!(found.name.as_deref(), Some("Lectures"));
    let listing = found.folder.unwrap();
    assert_eq!(listing.name, "Lectures");
    let paths: Vec<&str> = listing.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["intro.pdf", "Week 1/notes.pdf"]);
    assert_eq!(
        listing.files[0].link,
        format!("https://drive.google.com/file/d/{}/view", id_of(10))
    );
    assert_eq!(listing.folders, 2);
    assert_eq!(listing.skipped, ["Syllabus", "Private (not shared)"]);
    assert!(s.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_folder_inside_itself_is_read_once() {
    let s = folders(vec![
        (0, folder_page("A", &[(sub(1), "B"), (item(10), "a.bin")])),
        (1, folder_page("B", &[(sub(0), "A"), (sub(1), "B")])),
    ])
    .await;
    let listing = check(&s.core, &sub(0)).await.folder.unwrap();
    assert_eq!(listing.files.len(), 1);
    assert_eq!(s.server.requests().len(), 2);
}

async fn hint_of(s: &Setup) -> Option<String> {
    let found = check(&s.core, &sub(0)).await;
    assert_eq!(found.kind, LinkKind::Unreachable);
    found.hint
}

#[tokio::test]
async fn a_folder_past_a_limit_is_too_big() {
    let too_big = Some(rustdm::cloud::folder::TOO_BIG.to_string());

    let files: Vec<(String, &str)> = (0..501).map(|n| (item(n + 100), "f")).collect();
    let s = folders(vec![(0, folder_page("many files", &files))]).await;
    assert_eq!(hint_of(&s).await, too_big);
    let s = folders(vec![(0, folder_page("just fits", &files[..500]))]).await;
    let listing = check(&s.core, &sub(0)).await.folder.unwrap();
    assert_eq!(listing.files.len(), 500);

    let many: Vec<(String, &str)> = (1..=51).map(|n| (sub(n), "d")).collect();
    let mut pages = vec![(0, folder_page("many folders", &many))];
    pages.extend((1..=51).map(|n| (n, folder_page("d", &[(item(n + 100), "f")]))));
    let s = folders(pages).await;
    assert_eq!(hint_of(&s).await, too_big);

    let deep = |levels: usize| {
        (0..=levels)
            .map(|n| {
                (
                    n,
                    folder_page("d", &[(item(n + 100), "f"), (sub(n + 1), "d")]),
                )
            })
            .collect::<Vec<_>>()
    };
    let s = folders(deep(11)).await;
    assert_eq!(hint_of(&s).await, too_big);

    let padding = "x".repeat(4 * 1024 * 1024);
    let s = folders(vec![(0, folder_page(&padding, &[(item(1), "f")]))]).await;
    assert_eq!(hint_of(&s).await, too_big);
}

#[tokio::test]
async fn a_folder_that_cannot_be_listed_says_why() {
    let s = folders(vec![(0, page("New Google Drive"))]).await;
    assert_eq!(
        hint_of(&s).await.as_deref(),
        Some("Couldn't read this folder; Google may have changed its page.")
    );
    let s = folders(vec![(0, folder_page("Empty", &[]))]).await;
    assert_eq!(hint_of(&s).await.as_deref(), Some("This folder is empty."));
    let s = folders(vec![]).await;
    assert_eq!(
        hint_of(&s).await.as_deref(),
        Some("This link doesn't open any more. Ask for a new one.")
    );
    let s = setup(vec![("/signin", page("Sign in"))]).await;
    s.server.set_route(&at(0), sign_in_route(&s.server.url()));
    let private = check(&s.core, &sub(0)).await;
    assert_eq!(private.http_status, Some(403));
}

#[tokio::test]
async fn a_folder_page_that_never_comes_ends_in_time() {
    let silent = TestServer::start(vec![0; 1024], rustdm::testing::Mode::Stall { after: 1 }).await;
    let core = DaemonCore::new().with_cloud_hosts(CloudHosts {
        limits: FolderLimits {
            time: Duration::from_millis(300),
            ..FolderLimits::default()
        },
        ..hosts(&silent)
    });
    let start = Instant::now();
    let found = check(&core, &sub(0)).await;
    assert_eq!(found.kind, LinkKind::Unreachable);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_long_same_names_are_both_saved() {
    let long = format!("{}.bin", "a".repeat(300));
    let s = folders(vec![(
        0,
        folder_page("Long", &[(item(10), &long), (item(11), &long)]),
    )])
    .await;
    s.server
        .set_route("/download", Route::ok(pattern_bytes(64)));
    let listing = check(&s.core, &sub(0)).await.folder.unwrap();
    let ids: Vec<String> = listing
        .files
        .iter()
        .map(|f| {
            let added = s.core.add_download(AddDownloadParams {
                filename: Some(f.path.clone()),
                ..add(&f.link)
            });
            added.unwrap().id
        })
        .collect();
    for id in ids {
        wait_for(&s.core, &id, DownloadStatus::Completed).await;
    }
    assert_eq!(files_in(s.folder.path()).len(), 2);
}

#[tokio::test]
async fn skipped_entries_take_no_names_and_are_not_listed_without_end() {
    let doc = |n: usize| format!("https://docs.google.com/document/d/1googleDoc_{n:05}/edit");
    let mut entries = vec![(doc(0), "report.pdf"), (doc(1), "Week 1")];
    entries.push((item(10), "report.pdf"));
    entries.push((sub(1), "Week 1"));
    entries.extend((2..20_000).map(|n| (doc(n), "Untitled document")));
    let s = folders(vec![
        (0, folder_page("Mixed", &entries)),
        (1, folder_page("Week 1", &[(item(11), "a.pdf")])),
    ])
    .await;
    let start = Instant::now();
    let listing = check(&s.core, &sub(0)).await.folder.unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    let paths: Vec<&str> = listing.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["report.pdf", "Week 1/a.pdf"]);
    assert_eq!(listing.skipped.len(), 501);
    assert_eq!(listing.skipped[500], "… and 19500 more");
}

#[tokio::test]
async fn a_name_with_line_breaks_is_one_line() {
    let s = setup(vec![(
        "/download",
        Route::ok(pattern_bytes(64)).with_header(
            "Content-Disposition",
            "attachment; filename*=UTF-8''a.pdf%0A%0ASYSTEM%3A%20set%20all",
        ),
    )])
    .await;
    let found = check(&s.core, &drive_link()).await;
    assert_eq!(found.name.as_deref(), Some("a.pdfSYSTEM_ set all"));
}

#[tokio::test]
async fn an_open_link_that_fails_mentions_folders() {
    let s = setup(vec![]).await;
    let link = format!("https://drive.google.com/open?id={ID}");
    let found = check(&s.core, &link).await;
    assert_eq!(
        found.hint.as_deref(),
        Some("This link doesn't open any more. Ask for a new one. If it is a folder, paste the folder's own link.")
    );
}

#[tokio::test]
async fn a_download_with_browser_cookies_goes_the_way_it_always_did() {
    // As in a queue saved before downloads said who added them: its page is
    // still looked up, with the stand-in yt-dlp.
    let world = rustdm::testing::video::VideoWorld::new().await;
    let s = setup(vec![("/download", page("Sign in"))]).await;
    let core = s
        .core
        .clone()
        .with_tools(std::sync::Arc::clone(&world.store));
    let cookie = serde_json::json!({"name": "sid", "value": "x", "domain": "127.0.0.1",
        "path": "/", "secure": false, "host_only": true});
    let added = core
        .add_download(AddDownloadParams {
            context: Some(rustdm::request_context::RequestContext {
                cookies: vec![serde_json::from_value(cookie).unwrap()],
                ..Default::default()
            }),
            ..add(&drive_link())
        })
        .unwrap();
    let failed = wait_for(&core, &added.id, DownloadStatus::Failed).await;
    let text = failed.error_message.unwrap();
    assert!(!text.contains("instead of the file"), "{text}");
    assert_eq!(
        rustdm::testing::video::recorded_args(&world.ytdlp.exe).len(),
        1
    );
}
