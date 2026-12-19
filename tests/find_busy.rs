//! Checking a page's links without overloading the sites they are on.

use rustdm::engine::build_client;
use rustdm::find::find_files;
use rustdm::testing::{pattern_bytes, Route, TestServer};
use std::time::{Duration, Instant};

const LINKS: usize = 30;

/// A page with `LINKS` files, each answered by `file`.
async fn site(file: impl Fn(usize) -> Route) -> TestServer {
    let links: String = (0..LINKS)
        .map(|n| format!(r#"<a href="/f/{n}/tool.pdf">{n}</a>"#))
        .collect();
    let page = Route::ok(links.into_bytes()).with_header("Content-Type", "text/html");
    let mut routes = vec![("/page".to_string(), page)];
    routes.extend((0..LINKS).map(|n| (format!("/f/{n}/tool.pdf"), file(n))));
    TestServer::start_routes(routes).await
}

#[tokio::test]
async fn a_site_that_says_wait_is_waited_for() {
    let server =
        site(|n| Route::ok(pattern_bytes(100 + n as u64)).failing_first(usize::from(n == 3), 429))
            .await;
    let page = server.url().join("/page").unwrap();
    let found = find_files(&build_client(), &page).await.unwrap();
    assert_eq!(found.files.len(), LINKS);
    assert_eq!((found.skipped.busy, found.skipped.unreachable), (0, 0));
}

#[tokio::test]
async fn a_site_that_stays_busy_is_left_alone_and_its_links_are_not_called_dead() {
    let server = site(|_| Route::status(429)).await;
    let page = server.url().join("/page").unwrap();
    let started = Instant::now();
    let found = find_files(&build_client(), &page).await.unwrap();
    assert_eq!((found.skipped.busy, found.skipped.unreachable), (LINKS, 0));
    let asked = server.requests().len() - 1;
    assert!(asked < LINKS / 2, "asked {asked} times");
    assert!(started.elapsed() < Duration::from_secs(15));
}
