//! Downloading and checking an update from the dashboard, against a stand-in
//! GitHub and with a key made here. Nothing is installed.

use ring::signature::{Ed25519KeyPair, KeyPair};
use rustdm::testing::{Route, TestServer};
use rustdm::tools::checksum::sha256_hex;
use rustdm::update::install::{fetch, start, Checked, Kind, Step};
use rustdm::update::Sources;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

const REPO: &str = "me/rustdm";
const VERSION: &str = "0.2.0";
const PATIENCE: Duration = Duration::from_secs(20);

fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn path_of(file: &str) -> String {
    format!("/{REPO}/releases/download/v{VERSION}/{file}")
}

fn setup() -> String {
    Kind::Setup.file_name(VERSION)
}

/// A release whose list names `listed` as the setup's content, signed by
/// `signer`; the setup it really has is `served`.
async fn release(listed: &[u8], served: Route, signer: &Ed25519KeyPair) -> (TestServer, Sources) {
    let sums = format!("{}  {}\n", sha256_hex(listed), setup());
    let signature = signer.sign(sums.as_bytes()).as_ref().to_vec();
    let server = TestServer::start_routes(vec![
        (path_of("SHA256SUMS"), Route::ok(sums)),
        (path_of("SHA256SUMS.sig"), Route::ok(signature)),
        (path_of(&setup()), served),
    ])
    .await;
    let address = server.url().as_str().to_string();
    let sources = Sources {
        api_base: address.clone(),
        files_base: address,
        repo: REPO.to_string(),
        keys: vec![key(1).public_key().as_ref().try_into().unwrap()],
    };
    (server, sources)
}

async fn get(sources: &Sources, folder: &Path) -> Result<Checked, String> {
    let (steps, _seen) = mpsc::channel(64);
    let client = reqwest::Client::new();
    fetch(&client, sources, VERSION, &setup(), folder, &steps).await
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).map_or(true, |mut files| files.next().is_none())
}

#[tokio::test]
async fn a_signed_update_is_downloaded_and_older_ones_go() {
    let (_server, sources) = release(b"the setup", Route::ok("the setup"), &key(1)).await;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("updates");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("rustdm-setup-0.1.5.exe"), b"old").unwrap();

    let checked = get(&sources, &folder).await.unwrap();
    assert_eq!(checked.path(), folder.join(setup()));
    assert_eq!(std::fs::read(checked.path()).unwrap(), b"the setup");
    assert!(!folder.join("rustdm-setup-0.1.5.exe").exists());
}

#[tokio::test]
async fn a_file_that_was_swapped_in_the_release_is_refused() {
    let (_server, sources) = release(b"the setup", Route::ok("a virus"), &key(1)).await;
    let dir = tempfile::tempdir().unwrap();
    let why = get(&sources, dir.path()).await.unwrap_err();
    assert!(why.contains("damaged"), "{why}");
    assert!(is_empty(dir.path()), "it was deleted");
}

#[tokio::test]
async fn a_release_signed_with_another_key_is_refused_before_it_is_downloaded() {
    let (server, sources) = release(b"a virus", Route::ok("a virus"), &key(2)).await;
    let dir = tempfile::tempdir().unwrap();
    let why = get(&sources, dir.path()).await.unwrap_err();
    assert!(why.contains("isn't signed by rustdm"), "{why}");
    assert_eq!(
        server.requests().len(),
        2,
        "only the list and its signature"
    );
}

#[tokio::test]
async fn a_release_taken_back_says_so() {
    let (server, sources) = release(b"the setup", Route::ok("the setup"), &key(1)).await;
    server.set_route(&path_of(&setup()), Route::status(404));
    let dir = tempfile::tempdir().unwrap();
    let why = get(&sources, dir.path()).await.unwrap_err();
    assert!(why.contains("no longer on GitHub"), "{why}");
    server.set_route(&path_of("SHA256SUMS"), Route::status(503));
    let why = get(&sources, dir.path()).await.unwrap_err();
    assert!(why.contains("503"), "{why}");
}

#[tokio::test]
async fn a_stopped_update_installs_nothing() {
    let big = vec![7; 1024 * 1024];
    let slow = Route::ok(big.clone()).throttled(64 * 1024);
    let (_server, sources) = release(&big, slow, &key(1)).await;
    let dir = tempfile::tempdir().unwrap();
    let (tell, mut steps) = mpsc::channel(4);
    let job = start(Kind::Setup, VERSION.into(), sources, dir.path(), tell);
    let first = tokio::time::timeout(PATIENCE, steps.recv()).await.unwrap();
    let Some(Step::Downloading { done, total }) = first else {
        panic!("{first:?}");
    };
    assert!(done > 0);
    assert_eq!(total, Some(big.len() as u64));

    assert!(job.stop());
    let rest = async {
        let mut last = None;
        while let Some(step) = steps.recv().await {
            last = Some(step);
        }
        last
    };
    let last = tokio::time::timeout(PATIENCE, rest).await.unwrap();
    assert!(
        matches!(last, None | Some(Step::Downloading { .. })),
        "{last:?}"
    );
}

#[tokio::test]
async fn a_failed_update_says_why_as_its_last_step() {
    let (_server, sources) = release(b"the setup", Route::ok("a virus"), &key(1)).await;
    let dir = tempfile::tempdir().unwrap();
    let (tell, mut steps) = mpsc::channel(4);
    let _job = start(Kind::Setup, VERSION.into(), sources, dir.path(), tell);
    let mut last = None;
    while let Some(step) = tokio::time::timeout(PATIENCE, steps.recv()).await.unwrap() {
        assert_ne!(step, Step::Installing);
        last = Some(step);
    }
    assert!(matches!(last, Some(Step::Failed(why)) if why.contains("damaged")));
}
