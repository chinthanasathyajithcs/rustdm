//! N1e: a GitHub project link gives its release's files from GitHub's own
//! list, with the SHA-256 GitHub records or the project publishes.

use rustdm::cloud::CloudHosts;
use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::FindFilesParams;
use rustdm::testing::{Route, TestServer};
use serde_json::json;

fn json_route(value: serde_json::Value) -> Route {
    Route::ok(value.to_string().into_bytes()).with_header("Content-Type", "application/json")
}

fn asset(
    server: &TestServer,
    tag: &str,
    name: &str,
    size: u64,
    digest: Option<&str>,
) -> serde_json::Value {
    let url = server
        .url()
        .join(&format!("/me/tool/releases/download/{tag}/{name}"))
        .unwrap();
    let mut a = json!({ "name": name, "size": size, "browser_download_url": url.to_string() });
    if let Some(d) = digest {
        a["digest"] = json!(d);
    }
    a
}

fn core_for(server: &TestServer) -> DaemonCore {
    DaemonCore::new()
        .allowing_local_network()
        .with_cloud_hosts(CloudHosts {
            github: server.url(),
            github_api: server.url(),
            ..CloudHosts::default()
        })
}

async fn find(
    core: &DaemonCore,
    server: &TestServer,
    path: &str,
) -> Result<rustdm::find::FoundFiles, String> {
    core.find_page_files(FindFilesParams {
        url: server.url().join(path).unwrap().to_string(),
        ai: true,
        seen: None,
    })
    .await
    .map_err(|e| e.message)
}

#[tokio::test]
async fn the_newest_release_lists_its_files_with_published_hashes() {
    let server = TestServer::start_routes(Vec::new()).await;
    let gh_hash = "c".repeat(64);
    let sums_hash = "d".repeat(64);
    let sums = format!("{sums_hash}  tool-1.2-x86_64-unknown-linux-gnu.tar.gz\n");
    let release = json!({
        "tag_name": "v1.2",
        "name": "Tool 1.2",
        "published_at": "2026-12-01T10:00:00Z",
        "prerelease": false,
        "assets": [
            asset(&server, "v1.2", "tool-1.2-x86_64-pc-windows-msvc.zip", 3000, Some(&format!("sha256:{gh_hash}"))),
            asset(&server, "v1.2", "tool-1.2-x86_64-unknown-linux-gnu.tar.gz", 2500, None),
            asset(&server, "v1.2", "SHA256SUMS", sums.len() as u64, None),
        ]
    });
    server.set_route("/repos/me/tool/releases/latest", json_route(release));
    server.set_route(
        "/me/tool/releases/download/v1.2/SHA256SUMS",
        Route::ok(sums.into_bytes()),
    );

    let core = core_for(&server);
    let found = find(&core, &server, "/me/tool").await.unwrap();
    let release = found.release.clone().unwrap();
    assert_eq!(
        (
            release.project.as_str(),
            release.version.as_str(),
            release.latest
        ),
        ("me/tool", "v1.2", true)
    );
    assert_eq!(release.published.as_deref(), Some("2026-12-01"));
    assert_eq!(found.title.as_deref(), Some("me/tool v1.2"));
    let hash_of = |name: &str| {
        found
            .files
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} in {:?}", found.files))
            .sha256
            .clone()
    };
    assert_eq!(
        hash_of("tool-1.2-x86_64-pc-windows-msvc.zip"),
        Some(gh_hash)
    );
    assert_eq!(
        hash_of("tool-1.2-x86_64-unknown-linux-gnu.tar.gz"),
        Some(sums_hash)
    );
    // The checksum file itself is listed, never suggested.
    let sums_file = found.files.iter().find(|f| f.name == "SHA256SUMS").unwrap();
    assert!(!sums_file.suggested);
    // One build for this computer is suggested.
    assert_eq!(
        found.files.iter().filter(|f| f.suggested).count(),
        1,
        "{:?}",
        found.files
    );
    assert_eq!(
        found
            .files
            .iter()
            .find(|f| f.name.ends_with(".zip"))
            .unwrap()
            .size_bytes,
        Some(3000)
    );
}

#[tokio::test]
async fn a_release_link_names_its_own_release() {
    let server = TestServer::start_routes(Vec::new()).await;
    let release = json!({
        "tag_name": "v0.9",
        "prerelease": true,
        "assets": [asset(&server, "v0.9", "tool.zip", 10, None)]
    });
    server.set_route("/repos/me/tool/releases/tags/v0.9", json_route(release));
    let core = core_for(&server);
    let found = find(&core, &server, "/me/tool/releases/tag/v0.9")
        .await
        .unwrap();
    let release = found.release.unwrap();
    assert_eq!(
        (release.version.as_str(), release.latest, release.prerelease),
        ("v0.9", false, true)
    );
    assert_eq!(found.files.len(), 1);

    let missing = find(&core, &server, "/me/tool/releases/tag/v9")
        .await
        .unwrap_err();
    assert!(missing.contains("has no release v9"), "{missing}");
}

/// A release as GitHub lists it, with one file when `file` names it.
fn listed(server: &TestServer, tag: &str, test: bool, file: Option<&str>) -> serde_json::Value {
    let assets: Vec<_> = file
        .iter()
        .map(|name| asset(server, tag, name, 10, None))
        .collect();
    json!({ "tag_name": tag, "prerelease": test, "assets": assets })
}

#[tokio::test]
async fn a_newest_release_without_files_gives_the_newest_one_with_files() {
    let server = TestServer::start_routes(Vec::new()).await;
    let newest = listed(&server, "v0.5.3", false, None);
    server.set_route("/repos/me/tool/releases/latest", json_route(newest.clone()));
    server.set_route(
        "/repos/me/tool/releases",
        json_route(json!([
            listed(&server, "v0.6.0-beta", true, Some("beta.zip")),
            newest,
            listed(&server, "v0.5.2", false, Some("tool.zip")),
            listed(&server, "v0.5.1", false, Some("older.zip")),
        ])),
    );
    let core = core_for(&server);
    let found = find(&core, &server, "/me/tool").await.unwrap();
    let release = found.release.unwrap();
    assert_eq!(
        (release.version.as_str(), release.latest),
        ("v0.5.2", false)
    );
    assert_eq!(release.newest_has_no_files.as_deref(), Some("v0.5.3"));
    assert_eq!(found.title.as_deref(), Some("me/tool v0.5.2"));
    let names: Vec<_> = found.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["tool.zip"]);
}

#[tokio::test]
async fn a_test_version_is_taken_only_when_no_full_release_has_files() {
    let server = TestServer::start_routes(Vec::new()).await;
    let newest = listed(&server, "v1", false, None);
    server.set_route("/repos/me/tool/releases/latest", json_route(newest.clone()));
    server.set_route(
        "/repos/me/tool/releases",
        json_route(json!([
            newest,
            listed(&server, "v1-rc2", true, Some("rc2.zip")),
            listed(&server, "v1-rc1", true, Some("rc1.zip")),
        ])),
    );
    let core = core_for(&server);
    let release = find(&core, &server, "/me/tool")
        .await
        .unwrap()
        .release
        .unwrap();
    assert_eq!(
        (release.version.as_str(), release.latest, release.prerelease),
        ("v1-rc2", false, true)
    );
}

#[tokio::test]
async fn a_newest_release_stays_when_no_other_has_files_or_the_list_cannot_be_read() {
    for older in [Some(json!([])), None] {
        let server = TestServer::start_routes(Vec::new()).await;
        let newest = listed(&server, "v2", false, None);
        server.set_route("/repos/me/tool/releases/latest", json_route(newest));
        if let Some(list) = older {
            server.set_route("/repos/me/tool/releases", json_route(list));
        }
        let core = core_for(&server);
        let found = find(&core, &server, "/me/tool").await.unwrap();
        let release = found.release.unwrap();
        assert_eq!((release.version.as_str(), release.latest), ("v2", true));
        assert_eq!(release.newest_has_no_files, None);
        assert!(found.files.is_empty());
    }
}

#[tokio::test]
async fn a_project_with_only_test_versions_gives_the_newest_with_files() {
    let server = TestServer::start_routes(Vec::new()).await;
    server.set_route(
        "/repos/me/tool/releases",
        json_route(json!([
            listed(&server, "v0.2-beta", true, None),
            listed(&server, "v0.1-beta", true, Some("tool.zip")),
        ])),
    );
    let core = core_for(&server);
    let release = find(&core, &server, "/me/tool")
        .await
        .unwrap()
        .release
        .unwrap();
    assert_eq!(release.version, "v0.1-beta");
    assert_eq!(release.newest_has_no_files.as_deref(), Some("v0.2-beta"));
}

#[tokio::test]
async fn a_project_without_releases_says_so() {
    let server = TestServer::start_routes(Vec::new()).await;
    server.set_route("/repos/me/empty/releases", json_route(json!([])));
    let core = core_for(&server);
    let why = find(&core, &server, "/me/empty").await.unwrap_err();
    assert!(why.contains("has no releases on GitHub"), "{why}");
    assert!(why.contains("raw.githubusercontent.com"), "{why}");
    let why = find(&core, &server, "/me/nothing/releases")
        .await
        .unwrap_err();
    assert!(why.contains("isn't a GitHub project"), "{why}");
}

#[tokio::test]
async fn github_saying_slow_down_is_explained() {
    let server = TestServer::start_routes(Vec::new()).await;
    server.set_route(
        "/repos/me/tool/releases/latest",
        Route::status(403).with_header("x-ratelimit-remaining", "0"),
    );
    let core = core_for(&server);
    let why = find(&core, &server, "/me/tool").await.unwrap_err();
    assert!(why.contains("limiting"), "{why}");
}
