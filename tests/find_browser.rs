//! Pages only a real browser gets through: a paste of part links whose file
//! names sit after the `#`, each on a site that answers with a browser check
//! (Cloudflare's `cf-mitigated: challenge`). rustdm can't and doesn't get
//! past the check: it names the parts, groups them, and says the browser must
//! open them.

use rustdm::engine::build_client;
use rustdm::error::Error;
use rustdm::find::page::BROWSER_STEPS;
use rustdm::find::{find_files, find_in_links, links, names::Computer};
use rustdm::probe::probe;
use rustdm::testing::{pattern_bytes, Route, TestServer};

fn html(body: &str) -> Route {
    Route::ok(body.as_bytes().to_vec()).with_header("Content-Type", "text/html; charset=utf-8")
}

fn browser_check() -> Route {
    Route::status(403)
        .with_header("cf-mitigated", "challenge")
        .with_header("Content-Type", "text/html; charset=UTF-8")
}

const PASTE: &str = r#"<html><head><title>Big Game links</title></head><body>
<a href="/f/pz8s3hqei9jc#Big_Game_--_site_--_.part01.rar">https://host/f/pz8s3hqei9jc#Big_Game_--_site_--_.part01.rar</a>
<a href="/f/u5ivwasasiyf#Big_Game_--_site_--_.part02.rar">https://host/f/u5ivwasasiyf#Big_Game_--_site_--_.part02.rar</a>
<a href="/f/s9lepdtb8h68#Big_Game_--_site_--_.part04.rar">https://host/f/s9lepdtb8h68#Big_Game_--_site_--_.part04.rar</a>
<a href="/about">About</a>
</body></html>"#;

async fn paste_site() -> TestServer {
    TestServer::start_routes(vec![
        ("/paste".to_string(), html(PASTE)),
        ("/f/pz8s3hqei9jc".to_string(), browser_check()),
        ("/f/u5ivwasasiyf".to_string(), browser_check()),
        ("/f/s9lepdtb8h68".to_string(), browser_check()),
    ])
    .await
}

#[tokio::test]
async fn part_pages_behind_a_browser_check_are_named_and_left_for_the_browser() {
    let server = paste_site().await;
    let found = find_files(&build_client(), &server.url().join("/paste").unwrap())
        .await
        .unwrap();

    assert!(found.files.is_empty() && found.sets.is_empty(), "{found:?}");
    let names: Vec<&str> = found.host_pages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Big_Game_--_site_--_.part01.rar",
            "Big_Game_--_site_--_.part02.rar",
            "Big_Game_--_site_--_.part04.rar"
        ],
        "the name after # is the file's"
    );
    assert!(found.host_pages[0].url.ends_with("/f/pz8s3hqei9jc"));
    assert_eq!(
        found.skipped.unreachable, 0,
        "a browser check is not a dead link"
    );
    assert_eq!(found.skipped.pages, 1, "about");
}

#[tokio::test]
async fn a_browser_check_is_its_own_error() {
    let server = paste_site().await;
    let url = server.url().join("/f/pz8s3hqei9jc").unwrap();
    let error = probe(&build_client(), &url).await.unwrap_err();
    assert!(matches!(error, Error::BrowserCheck), "{error:?}");
    assert!(error.to_string().contains("browser"), "{error}");
}

#[tokio::test]
async fn a_page_behind_a_browser_check_or_a_sign_in_says_what_to_do() {
    let server = TestServer::start_routes(vec![
        ("/checked".to_string(), browser_check()),
        ("/members".to_string(), Route::status(403)),
        ("/gone".to_string(), Route::status(404)),
    ])
    .await;
    let error = |path: &'static str| {
        let page = server.url().join(path).unwrap();
        async move { find_files(&build_client(), &page).await.unwrap_err() }
    };
    assert_eq!(
        error("/checked").await,
        format!("the site checks for a real browser first. {BROWSER_STEPS}")
    );
    assert_eq!(
        error("/members").await,
        format!("the page answered 403. {BROWSER_STEPS}")
    );
    assert_eq!(error("/gone").await, "the page answered 404");
}

#[tokio::test]
async fn a_busy_page_is_tried_again() {
    let busy = html(r#"<a href="/f/a.zip">a.zip</a>"#).failing_first(2, 503);
    let server = TestServer::start_routes(vec![
        ("/busy".to_string(), busy),
        ("/f/a.zip".to_string(), Route::ok(pattern_bytes(10))),
        (
            "/closed".to_string(),
            Route::status(429).with_header("Retry-After", "3600"),
        ),
    ])
    .await;
    let found = find_files(&build_client(), &server.url().join("/busy").unwrap())
        .await
        .unwrap();
    assert_eq!(found.files.len(), 1);

    let started = std::time::Instant::now();
    let error = find_files(&build_client(), &server.url().join("/closed").unwrap())
        .await
        .unwrap_err();
    assert_eq!(error, "the site is busy (429); try again in a while");
    assert!(started.elapsed().as_secs() < 5, "an hour is not waited for");
}

/// A page whose scripts draw its links: with no file for this computer,
/// the answer says the browser may show more.
#[tokio::test]
async fn a_page_built_by_scripts_without_a_file_for_this_computer_is_told() {
    let script = "<script>self.__next_f=self.__next_f||[]</script>";
    let mine = if cfg!(windows) { "app.exe" } else { "app.deb" };
    let file = |name: &str| format!(r#"<a href="/f/{name}">{name}</a>"#);
    let route = |path: &str, body: String| (path.to_string(), html(&body));
    let server = TestServer::start_routes(vec![
        route("/empty", script.to_string()),
        route("/source", script.to_string() + &file("app.tar.gz")),
        route("/mine", script.to_string() + &file(mine)),
        route("/papers", script.to_string() + &file("paper.pdf")),
        route("/plain", file("app.tar.gz")),
        ("/f/app.tar.gz".to_string(), Route::ok(pattern_bytes(10))),
        ("/f/paper.pdf".to_string(), Route::ok(pattern_bytes(10))),
        (format!("/f/{mine}"), Route::ok(pattern_bytes(10))),
    ])
    .await;
    for (path, expected) in [
        ("/empty", true),
        ("/source", true),
        ("/mine", false),
        ("/papers", false),
        ("/plain", false),
    ] {
        let page = server.url().join(path).unwrap();
        let found = find_files(&build_client(), &page).await.unwrap();
        assert_eq!(found.more_in_browser, expected, "{path}");
    }
    let page = server.url().join("/empty").unwrap();
    let seen = links::seen_links(&page, &links::SeenPage::default());
    let found = find_in_links(&build_client(), &page, seen, |_| false, Computer::this()).await;
    assert!(!found.more_in_browser, "the browser already read it");
}
