//! A set whose parts are added one after the other: asked for too early, it
//! is unpacked once the last part is here. In a file of its own, because it
//! puts a stand-in for 7-Zip on the PATH.
#![cfg(unix)]

use rustdm::daemon::DaemonCore;
use rustdm::ipc::protocol::{AddDownloadParams, DownloadSummary, UnpackParams, UnpackState};
use rustdm::testing::{pattern_bytes, Mode, TestServer};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

/// Complains like 7-Zip while part 2 isn't there, else makes one file.
const STAND_IN: &str = r#"#!/bin/sh
for a in "$@"; do case "$a" in -o*) out="${a#-o}" ;; *) archive="$a" ;; esac; done
if [ ! -f "${archive%.001}.002" ]; then echo "ERROR: Unexpected end of archive"; exit 2; fi
mkdir -p "$out" && echo inside > "$out/inside.txt"
"#;

fn add(core: &DaemonCore, server: &TestServer, name: &str, dir: &Path) -> String {
    let params = AddDownloadParams {
        url: server.url().join(&format!("/{name}")).unwrap().to_string(),
        destination: Some(dir.to_path_buf()),
        ..Default::default()
    };
    core.add_download(params).unwrap().id
}

async fn wait_until(
    core: &DaemonCore,
    id: &str,
    done: impl Fn(&DownloadSummary) -> bool,
) -> DownloadSummary {
    let deadline = Instant::now() + WAIT;
    loop {
        let summary = core.get_status(id).unwrap();
        if done(&summary) {
            return summary;
        }
        assert!(Instant::now() < deadline, "{summary:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_set_asked_for_too_early_is_unpacked_when_its_last_part_is_here() {
    let tools = tempfile::tempdir().unwrap();
    let program = tools.path().join("7z");
    std::fs::write(&program, STAND_IN).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", tools.path().display()));

    let server = TestServer::start(pattern_bytes(1000), Mode::Normal).await;
    let dir = tempfile::tempdir().unwrap();
    let core = DaemonCore::new();
    let first = add(&core, &server, "game.7z.001", dir.path());
    core.unpack_by(UnpackParams {
        id: first.clone(),
        password: None,
        by: None,
        ai_app: None,
    })
    .unwrap();
    let early = wait_until(&core, &first, |d| {
        matches!(d.unpack, Some(UnpackState::Failed { .. }))
    })
    .await;
    assert!(early.unpack_when_done, "{early:?}");

    add(&core, &server, "game.7z.002", dir.path());
    let done = wait_until(&core, &first, |d| {
        matches!(d.unpack, Some(UnpackState::Done { .. }))
    })
    .await;
    assert!(!done.unpack_when_done);
    assert!(dir.path().join("game").join("inside.txt").is_file());
}
