//! Phase 4b: the updater against a stand-in GitHub, never the real one.

use rustdm::testing::{pattern_bytes, Route, TestServer};
use rustdm::update::{check_if_due, fetch_setup, latest_newer, release_of, Sources, UpdateState};

const REPO: &str = "me/rustdm";

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A GitHub with release `version`, whose setup file is `setup` and whose
/// published hash is `sum`.
async fn github(version: &str, setup: Vec<u8>, sum: String) -> (TestServer, Sources) {
    // The record names the server's own address, known once it runs.
    let name = format!("rustdm-setup-{version}.exe");
    let download = format!("/{REPO}/releases/download/v{version}");
    let record = |base: &str| {
        serde_json::json!({
            "tag_name": format!("v{version}"),
            "body": "Faster downloads.\nA tray icon.",
            "assets": [
                {"name": name, "browser_download_url": format!("{base}{download}/{name}")},
                {"name": format!("{name}.sha256"),
                 "browser_download_url": format!("{base}{download}/{name}.sha256")},
            ]
        })
    };
    let server = TestServer::start_routes(vec![
        (format!("{download}/{name}"), Route::ok(setup)),
        (
            format!("{download}/{name}.sha256"),
            Route::ok(format!("{sum}  {name}\n")),
        ),
    ])
    .await;
    let base = server.url().as_str().trim_end_matches('/').to_string();
    server.set_route(
        &format!("/repos/{REPO}/releases/latest"),
        Route::ok(record(&base).to_string()),
    );
    server.set_route(
        &format!("/repos/{REPO}/releases/tags/v{version}"),
        Route::ok(record(&base).to_string()),
    );
    let sources = Sources {
        api_base: base.clone(),
        download_base: base,
        repo: REPO.to_string(),
    };
    (server, sources)
}

#[tokio::test]
async fn a_newer_release_is_found_and_its_setup_file_checked() {
    let setup = pattern_bytes(300 * 1024);
    let (_server, sources) = github("0.2.0", setup.clone(), sha256_hex(&setup)).await;
    let client = reqwest::Client::new();
    let found = latest_newer(&client, &sources, "0.1.0")
        .await
        .unwrap()
        .expect("0.2.0 is newer");
    assert_eq!(found.version, "0.2.0");
    assert!(found.notes.starts_with("Faster downloads."));
    assert!(latest_newer(&client, &sources, "0.2.0")
        .await
        .unwrap()
        .is_none());

    let folder = tempfile::tempdir().unwrap();
    let path = fetch_setup(&client, &found, folder.path()).await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), setup);
    assert!(release_of(&client, &sources, "0.2.0")
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn a_setup_file_that_does_not_match_its_hash_is_deleted() {
    let setup = pattern_bytes(64 * 1024);
    let (_server, sources) = github("0.2.0", setup, "0".repeat(64)).await;
    let client = reqwest::Client::new();
    let found = latest_newer(&client, &sources, "0.1.0")
        .await
        .unwrap()
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let err = fetch_setup(&client, &found, folder.path())
        .await
        .unwrap_err();
    assert!(err.contains("doesn't match"), "{err}");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn the_daily_check_saves_what_it_found_once_a_day() {
    let setup = pattern_bytes(1024);
    let (_server, sources) = github("99.0.0", setup.clone(), sha256_hex(&setup)).await;
    let data = tempfile::tempdir().unwrap();
    check_if_due(data.path(), &sources).await;
    let state = UpdateState::load(data.path());
    assert!(state.checked_unix > 0);
    assert_eq!(state.newer_than(rustdm::VERSION).unwrap().version, "99.0.0");

    // Not due again today: a changed answer is not asked for.
    let saved = UpdateState {
        newer: None,
        ..state
    };
    saved.save(data.path()).unwrap();
    check_if_due(data.path(), &sources).await;
    assert_eq!(UpdateState::load(data.path()).newer, None);
}

#[tokio::test]
async fn rdm_update_check_says_what_is_new_and_installs_nothing() {
    use rustdm::update::cli::{run, UpdateCommand};
    let setup = pattern_bytes(1024);
    let (_server, sources) = github("99.0.0", setup.clone(), sha256_hex(&setup)).await;
    let data = tempfile::tempdir().unwrap();
    let mut out = Vec::new();
    run(UpdateCommand::Check, data.path(), &sources, &mut out)
        .await
        .unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("rustdm 99.0.0 is out"), "{text}");
    assert!(text.contains("  Faster downloads."), "{text}");
    assert!(!data.path().join("updates").exists());

    // Elsewhere the system's package is updated, never the Windows setup.
    if !cfg!(windows) {
        let mut out = Vec::new();
        run(UpdateCommand::Update, data.path(), &sources, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Install its package from https://"), "{text}");
        assert!(!data.path().join("updates").exists());
    }

    let mut out = Vec::new();
    let err = run(UpdateCommand::Undo, data.path(), &sources, &mut out)
        .await
        .unwrap_err();
    assert!(err.contains("no earlier version"), "{err}");
}

#[tokio::test]
async fn with_no_release_published_rustdm_is_up_to_date() {
    use rustdm::update::cli::{run, UpdateCommand};
    let server = TestServer::start_routes(vec![]).await;
    let base = server.url().as_str().trim_end_matches('/').to_string();
    let sources = Sources {
        api_base: base.clone(),
        download_base: base,
        repo: REPO.to_string(),
    };
    let data = tempfile::tempdir().unwrap();
    let mut out = Vec::new();
    run(UpdateCommand::Update, data.path(), &sources, &mut out)
        .await
        .unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("rustdm is up to date"), "{text}");
}
