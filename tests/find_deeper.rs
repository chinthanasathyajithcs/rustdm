//! Finding files one step deeper: a link that opens a page with the real
//! download link on it (a "download" button page, a file host's page that
//! sends you on by itself, a mirror page), end to end against a local server.

use rustdm::engine::build_client;
use rustdm::find::{find_files, find_files_except, MAX_MIDDLE_PAGES};
use rustdm::testing::{pattern_bytes, Route, TestServer};

fn html(body: &str) -> Route {
    Route::ok(body.as_bytes().to_vec()).with_header("Content-Type", "text/html; charset=utf-8")
}

const PAGE: &str = r#"<!doctype html>
<html><head><title>Tool 1.0</title></head><body>
<nav><a href="/">Home</a></nav>
<p><a href="/download/7">Download</a></p>
<p><a href="/go/9">Mirror 2</a></p>
<p><a href="/host/file/x/tool-docs.pdf/file">tool-docs.pdf</a></p>
<p><a href="/host/file/y/game.rar/file">game.rar</a></p>
<p><a href="/download/deep">Download (old)</a></p>
</body></html>"#;

const BUTTON_PAGE: &str = r#"<html><body>
<a href="https://ad.doubleclick.net/click">DOWNLOAD NOW</a>
<a href="/">Home</a>
<p>Your download starts soon. <a href="/cdn/tool-1.0.zip">Click here if it doesn't</a></p>
</body></html>"#;

const MIRROR_PAGE: &str = r#"<html><body>
<a href="/mirror2/tool-1.0.zip">Start download</a>
</body></html>"#;

const SENDS_ON_PAGE: &str = r#"<html><head>
<meta http-equiv="Refresh" content="3; url=/cdn/tool-docs.pdf">
</head><body>Your file is on its way.</body></html>"#;

const DEEP_PAGE: &str = r#"<html><body>
<a href="/download/deeper">Download</a>
</body></html>"#;

async fn tool_site() -> TestServer {
    let route = |path: &str, route: Route| (path.to_string(), route);
    TestServer::start_routes(vec![
        route("/posts/tool", html(PAGE)),
        route("/download/7", html(BUTTON_PAGE)),
        route("/go/9", html(MIRROR_PAGE)),
        route("/host/file/x/tool-docs.pdf/file", html(SENDS_ON_PAGE)),
        route(
            "/host/file/y/game.rar/file",
            html("<html>Wait 30 seconds, then solve the captcha.</html>"),
        ),
        route("/download/deep", html(DEEP_PAGE)),
        route(
            "/download/deeper",
            html(r#"<a href="/cdn/never.zip">never.zip</a>"#),
        ),
        route("/cdn/tool-1.0.zip", Route::ok(pattern_bytes(700))),
        route("/mirror2/tool-1.0.zip", Route::ok(pattern_bytes(700))),
        route("/cdn/tool-docs.pdf", Route::ok(pattern_bytes(200))),
        route("/cdn/never.zip", Route::ok(pattern_bytes(10))),
    ])
    .await
}

#[tokio::test]
async fn files_behind_a_download_page_are_found_one_step_deeper() {
    let server = tool_site().await;
    let page = server.url().join("/posts/tool").unwrap();
    let found = find_files(&build_client(), &page).await.unwrap();

    let names: Vec<&str> = found.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["tool-1.0.zip", "tool-docs.pdf"]);

    let zip = &found.files[0];
    assert!(zip.url.ends_with("/cdn/tool-1.0.zip"), "{}", zip.url);
    assert_eq!(zip.size_bytes, Some(700));
    assert_eq!(zip.link_text, "Click here if it doesn't");
    assert!(
        zip.via.as_deref().unwrap().ends_with("/download/7"),
        "{:?}",
        zip.via
    );
    assert_eq!(
        zip.mirrors.len(),
        1,
        "the 'Mirror 2' page has the same file"
    );
    assert!(zip.mirrors[0].ends_with("/mirror2/tool-1.0.zip"));

    let docs = &found.files[1];
    assert!(
        docs.url.ends_with("/cdn/tool-docs.pdf"),
        "the page sends on"
    );
    assert!(docs
        .via
        .as_deref()
        .unwrap()
        .ends_with("/tool-docs.pdf/file"));

    assert_eq!(found.host_pages.len(), 1, "only the captcha page is left");
    assert_eq!(found.host_pages[0].name, "game.rar");

    let skipped = &found.skipped;
    assert_eq!(skipped.pages, 1, "home");
    assert_eq!(
        skipped.not_files, 1,
        "the old page leads only to another page"
    );
    assert!(
        !found.files.iter().any(|f| f.name == "never.zip"),
        "never two steps deep"
    );
}

#[tokio::test]
async fn a_file_found_directly_is_not_listed_again_from_a_deeper_page() {
    let page = r#"<a href="/cdn/a.zip">a.zip</a> <a href="/download/1">Download</a>"#;
    let server = TestServer::start_routes(vec![
        ("/page".to_string(), html(page)),
        (
            "/download/1".to_string(),
            html(r#"<a href="/cdn/a.zip">Download a.zip</a>"#),
        ),
        ("/cdn/a.zip".to_string(), Route::ok(pattern_bytes(50))),
    ])
    .await;
    let found = find_files(&build_client(), &server.url().join("/page").unwrap())
        .await
        .unwrap();
    assert_eq!(found.files.len(), 1);
    assert!(found.files[0].via.is_none(), "it was on the page itself");
    assert!(
        found.files[0].mirrors.is_empty(),
        "{:?}",
        found.files[0].mirrors
    );
    assert_eq!(found.skipped.not_files, 0, "the download page had the file");
}

#[tokio::test]
async fn only_the_first_download_pages_are_opened() {
    let extra = 2;
    let count = MAX_MIDDLE_PAGES + extra;
    let links: String = (0..count)
        .map(|n| format!(r#"<a href="/download/{n}">Download {n}</a>"#))
        .collect();
    let mut routes = vec![("/page".to_string(), html(&links))];
    for n in 0..count {
        routes.push((
            format!("/download/{n}"),
            html(&format!(r#"<a href="/cdn/file{n}.zip">file{n}.zip</a>"#)),
        ));
        routes.push((format!("/cdn/file{n}.zip"), Route::ok(pattern_bytes(10))));
    }
    let server = TestServer::start_routes(routes).await;
    let found = find_files(&build_client(), &server.url().join("/page").unwrap())
        .await
        .unwrap();
    assert_eq!(found.files.len(), MAX_MIDDLE_PAGES);
    assert_eq!(found.files[0].name, "file0.zip", "page order is kept");
    assert_eq!(found.skipped.not_files, extra, "the pages not opened");
}

#[tokio::test]
async fn links_the_caller_may_not_open_stay_closed_on_a_deeper_page() {
    let server = tool_site().await;
    let page = server.url().join("/posts/tool").unwrap();
    let found = find_files_except(&build_client(), &page, |url| {
        url.path().starts_with("/cdn/")
    })
    .await
    .unwrap();

    assert!(
        !found.files.iter().any(|f| f.url.contains("/cdn/")),
        "{:?}",
        found.files
    );
    assert_eq!(found.files.len(), 1, "only the mirror is allowed");
    assert!(found.skipped.local >= 2, "{:?}", found.skipped);
}

#[tokio::test]
async fn a_page_named_after_a_file_already_found_is_left_out() {
    let page = r#"<a href="/files/a.zip">a.zip</a>
        <a href="/files/a.zip/stats/timeline">Stats</a>"#;
    let server = TestServer::start_routes(vec![
        ("/page".to_string(), html(page)),
        ("/files/a.zip".to_string(), Route::ok(pattern_bytes(50))),
        (
            "/files/a.zip/stats/timeline".to_string(),
            html("<html>Downloads per day</html>"),
        ),
    ])
    .await;
    let found = find_files(&build_client(), &server.url().join("/page").unwrap())
        .await
        .unwrap();
    assert_eq!(found.files.len(), 1);
    assert!(found.host_pages.is_empty(), "{:?}", found.host_pages);
    assert_eq!(found.skipped.pages, 1, "the stats page");
}

#[tokio::test]
async fn pages_in_the_sites_menu_are_opened_only_when_the_page_has_no_files() {
    let menu = r#"<nav><a href="/downloads/">Downloads</a></nav>"#;
    let newest = html(r#"<a href="/cdn/app-9.0.zip">App 9.0</a>"#);
    let server = TestServer::start_routes(vec![
        (
            "/old".to_string(),
            html(&format!(r#"{menu}<a href="/cdn/app-1.0.zip">App 1.0</a>"#)),
        ),
        ("/empty".to_string(), html(menu)),
        ("/downloads/".to_string(), newest),
        ("/cdn/app-1.0.zip".to_string(), Route::ok(pattern_bytes(10))),
        ("/cdn/app-9.0.zip".to_string(), Route::ok(pattern_bytes(20))),
    ])
    .await;
    let names_on = |path: &'static str| {
        let page = server.url().join(path).unwrap();
        async move {
            let found = find_files(&build_client(), &page).await.unwrap();
            let names: Vec<String> = found.files.into_iter().map(|f| f.name).collect();
            (names, found.skipped.pages)
        }
    };
    assert_eq!(names_on("/old").await, (vec!["app-1.0.zip".to_string()], 1));
    assert_eq!(names_on("/empty").await.0, ["app-9.0.zip"]);
}
