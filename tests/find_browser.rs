//! Pages only a real browser gets through: a paste of part links whose file
//! names sit after the `#`, each on a site that answers with a browser check
//! (Cloudflare's `cf-mitigated: challenge`). rustdm can't and doesn't get
//! past the check: it names the parts, groups them, and says the browser must
//! open them.

use rustdm::engine::build_client;
use rustdm::error::Error;
use rustdm::find::find_files;
use rustdm::probe::probe;
use rustdm::testing::{Route, TestServer};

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
