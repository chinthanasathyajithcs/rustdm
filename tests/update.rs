//! Looking for a newer rustdm, against a stand-in GitHub, never the real one.

use rustdm::testing::{Route, TestServer};
use rustdm::update::{check_if_due, latest, Latest, Sources, UpdateState, CHECK_EVERY_SECS};

const REPO: &str = "me/rustdm";
const HOUR: u64 = 60 * 60;
/// 2026-12-20T10:00:00Z, when the stand-in's release came out.
const OUT_AT: &str = "2026-12-20T10:00:00Z";
const OUT_UNIX: u64 = 1_797_760_800;

/// The release record GitHub gives for `version`, with `files` to download.
fn record(version: &str, published_at: &str, files: &[String]) -> Route {
    let assets: Vec<_> = files
        .iter()
        .map(|name| serde_json::json!({ "name": name }))
        .collect();
    let release = serde_json::json!({
        "tag_name": format!("v{version}"),
        "body": "Faster downloads.\nA tray icon.",
        "published_at": published_at,
        "assets": assets,
    });
    Route::ok(release.to_string())
}

/// The files of a release for every system.
fn all_files(version: &str) -> Vec<String> {
    vec![
        format!("rustdm-setup-{version}.exe"),
        format!("rustdm-setup-{version}.exe.sha256"),
        format!("rustdm_{version}_amd64.deb"),
        format!("rustdm-{version}.x86_64.rpm"),
        "SHA256SUMS".to_string(),
        "SHA256SUMS.sig".to_string(),
    ]
}

fn latest_path() -> String {
    format!("/repos/{REPO}/releases/latest")
}

async fn github(routes: Vec<(String, Route)>) -> (TestServer, Sources) {
    let server = TestServer::start_routes(routes).await;
    let address = server.url().as_str().trim_end_matches('/').to_string();
    let sources = Sources {
        api_base: address.clone(),
        files_base: address,
        repo: REPO.to_string(),
        keys: Vec::new(),
    };
    (server, sources)
}

/// A GitHub whose newest release is `version`, out since `OUT_AT`.
async fn github_with(version: &str) -> (TestServer, Sources) {
    let route = record(version, OUT_AT, &all_files(version));
    github(vec![(latest_path(), route)]).await
}

#[tokio::test]
async fn a_release_is_told_about_once_it_is_sixteen_hours_old() {
    let (_server, sources) = github_with("0.2.0").await;
    let client = reqwest::Client::new();
    let ready = OUT_UNIX + 16 * HOUR;

    let early = latest(&client, &sources, "0.1.0", ready - 1).await.unwrap();
    assert_eq!(early, Latest::NotYet { until: ready });

    let Latest::Newer(found) = latest(&client, &sources, "0.1.0", ready).await.unwrap() else {
        panic!("0.2.0 has been out for 16 hours");
    };
    assert_eq!(found.version, "0.2.0");
    assert!(found.notes.starts_with("Faster downloads."));
    assert_eq!(
        found.page(),
        "https://github.com/chinthanasathyajithcs/rustdm/releases/tag/v0.2.0"
    );

    let same = latest(&client, &sources, "0.2.0", ready).await.unwrap();
    assert_eq!(same, Latest::NothingNewer);
}

#[tokio::test]
async fn a_release_without_a_file_for_this_system_is_not_told_about() {
    let others: Vec<String> = all_files("0.2.0")
        .into_iter()
        .filter(|name| cfg!(windows) != name.contains("setup"))
        .collect();
    let route = record("0.2.0", OUT_AT, &others);
    let (_server, sources) = github(vec![(latest_path(), route)]).await;
    let client = reqwest::Client::new();
    let found = latest(&client, &sources, "0.1.0", OUT_UNIX + 48 * HOUR).await;
    assert_eq!(found.unwrap(), Latest::NothingNewer);
}

#[tokio::test]
async fn a_release_that_is_not_signed_is_not_told_about() {
    for missing in ["SHA256SUMS", "SHA256SUMS.sig"] {
        let mut files = all_files("0.2.0");
        files.retain(|name| name != missing);
        let route = record("0.2.0", OUT_AT, &files);
        let (_server, sources) = github(vec![(latest_path(), route)]).await;
        let client = reqwest::Client::new();
        let found = latest(&client, &sources, "0.1.0", OUT_UNIX + 48 * HOUR).await;
        assert_eq!(found.unwrap(), Latest::NothingNewer, "without {missing}");
    }
}

#[tokio::test]
async fn a_release_without_a_readable_date_is_an_error() {
    let route = record("0.2.0", "yesterday", &all_files("0.2.0"));
    let (_server, sources) = github(vec![(latest_path(), route)]).await;
    let found = latest(&reqwest::Client::new(), &sources, "0.1.0", OUT_UNIX).await;
    assert!(found.unwrap_err().contains("unreadable"));
}

#[tokio::test]
async fn with_no_release_published_there_is_nothing_newer() {
    let (_server, sources) = github(vec![]).await;
    let found = latest(&reqwest::Client::new(), &sources, "0.1.0", OUT_UNIX).await;
    assert_eq!(found.unwrap(), Latest::NothingNewer);
}

#[tokio::test]
async fn the_daily_check_saves_what_it_found_once_a_day() {
    let (_server, sources) = github_with("99.0.0").await;
    let data = tempfile::tempdir().unwrap();
    let now = OUT_UNIX + 20 * HOUR;
    check_if_due(data.path(), &sources, now).await;
    let state = UpdateState::load(data.path());
    assert_eq!(state.checked_unix, now);
    assert_eq!(state.newer_than(rustdm::VERSION).unwrap().version, "99.0.0");

    // Not due again today: a changed answer is not asked for.
    let cleared = UpdateState {
        newer: None,
        ..state
    };
    cleared.save(data.path()).unwrap();
    check_if_due(data.path(), &sources, now + HOUR).await;
    assert_eq!(UpdateState::load(data.path()).newer, None);
    check_if_due(data.path(), &sources, now + CHECK_EVERY_SECS).await;
    assert!(UpdateState::load(data.path()).newer.is_some());
}

#[tokio::test]
async fn a_young_release_is_looked_at_again_when_its_sixteen_hours_are_over() {
    let (_server, sources) = github_with("99.0.0").await;
    let data = tempfile::tempdir().unwrap();
    let ready = OUT_UNIX + 16 * HOUR;
    check_if_due(data.path(), &sources, OUT_UNIX + 15 * HOUR).await;
    let state = UpdateState::load(data.path());
    assert_eq!(state.newer, None, "too young to tell about");
    assert_eq!(state.look_again_unix, Some(ready));

    // An hour later, not a day later.
    check_if_due(data.path(), &sources, ready).await;
    let state = UpdateState::load(data.path());
    assert_eq!(state.newer.unwrap().version, "99.0.0");
    assert_eq!(state.look_again_unix, None);
}

#[tokio::test]
async fn a_release_taken_back_within_sixteen_hours_is_never_told_about() {
    let (server, sources) = github_with("99.0.0").await;
    let data = tempfile::tempdir().unwrap();
    check_if_due(data.path(), &sources, OUT_UNIX + HOUR).await;
    let older = record("0.0.1", OUT_AT, &all_files("0.0.1"));
    server.set_route(&latest_path(), older);
    check_if_due(data.path(), &sources, OUT_UNIX + 16 * HOUR).await;
    let state = UpdateState::load(data.path());
    assert_eq!((state.newer, state.look_again_unix), (None, None));
}

#[tokio::test]
async fn a_failed_check_is_tried_again() {
    let (server, sources) = github_with("99.0.0").await;
    let unreadable = Route::ok("not a release");
    server.set_route(&latest_path(), unreadable);
    let data = tempfile::tempdir().unwrap();
    let now = OUT_UNIX + 20 * HOUR;
    check_if_due(data.path(), &sources, now).await;
    assert_eq!(UpdateState::load(data.path()).checked_unix, 0);
    server.set_route(
        &latest_path(),
        record("99.0.0", OUT_AT, &all_files("99.0.0")),
    );
    check_if_due(data.path(), &sources, now + HOUR).await;
    assert!(UpdateState::load(data.path()).newer.is_some());
}
