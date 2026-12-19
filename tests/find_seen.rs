//! Find files on a page as the user's browser showed it: the extension's
//! "Find files on this page" sends the links it saw, and for a while rdmd
//! uses them for that page (the dashboard and AI apps alike) instead of
//! reading the page itself, which may show nothing (an encrypted paste, a
//! page built by scripts, a signed-in page).

use rustdm::daemon::DaemonCore;
use rustdm::find::links::{SeenLink, SeenPage};
use rustdm::ipc::protocol::FindFilesParams;
use rustdm::testing::{pattern_bytes, Route, TestServer};

fn html(body: &str) -> Route {
    Route::ok(body.as_bytes().to_vec()).with_header("Content-Type", "text/html; charset=utf-8")
}

async fn paste_site() -> TestServer {
    TestServer::start_routes(vec![
        (
            "/paste".to_string(),
            html("<html><title>Paste</title><body>Loading…</body></html>"),
        ),
        ("/f/a.zip".to_string(), Route::ok(pattern_bytes(300))),
    ])
    .await
}

fn params(url: &str, seen: Option<SeenPage>) -> FindFilesParams {
    FindFilesParams {
        url: url.to_string(),
        ai: false,
        seen,
    }
}

#[tokio::test]
async fn links_the_browser_saw_are_used_for_that_page() {
    let server = paste_site().await;
    let page = server.url().join("/paste").unwrap();
    let core = DaemonCore::new();

    let before = core
        .find_page_files(params(page.as_str(), None))
        .await
        .unwrap();
    assert!(before.files.is_empty(), "rustdm alone sees no links");

    let seen = SeenPage {
        title: Some("Big Game links".to_string()),
        links: vec![SeenLink {
            url: server.url().join("/f/a.zip").unwrap().to_string(),
            text: "a.zip".to_string(),
            menu: false,
            hidden: false,
        }],
    };
    let with_key = format!("{page}#secret-key");
    core.ask_find_page(params(&with_key, Some(seen))).unwrap();

    let after = core.find_page_files(params(&with_key, None)).await.unwrap();
    assert_eq!(after.title.as_deref(), Some("Big Game links"));
    let names: Vec<&str> = after.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["a.zip"], "checked like any link");
    assert_eq!(after.files[0].size_bytes, Some(300));

    let without_key = core
        .find_page_files(params(page.as_str(), None))
        .await
        .unwrap();
    assert_eq!(
        without_key.files.len(),
        1,
        "the same page, whatever follows the #"
    );
}
