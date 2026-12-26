//! rustdm on a Linux desktop: the tray process on a session bus of its own,
//! and an older daemon that still runs after its package was updated.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const RDM: &str = env!("CARGO_BIN_EXE_rdm");

struct Desktop {
    dir: tempfile::TempDir,
}

impl Desktop {
    /// With a `notify-send` that writes down what it was asked to show.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let shown = dir.path().join("shown");
        write_program(
            &bin.join("notify-send"),
            &format!("echo \"$@\" >> '{}'", shown.display()),
        );
        Self { dir }
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("s")
    }

    fn command(&self, program: &str) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(program);
        command
            .env("HOME", self.dir.path())
            .env("RUSTDM_DATA_DIR", self.dir.path().join("data"))
            .env("PATH", format!("{}/bin:{path}", self.dir.path().display()))
            .env("RDM", RDM)
            .env("S", self.socket());
        command
    }

    fn rdm(&self, args: &[&str], envs: &[(&str, &str)]) -> String {
        let out = self
            .command(RDM)
            .arg("--endpoint")
            .arg(self.socket())
            .args(args)
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        text_of(out)
    }

    /// Run `script` with a session bus that has no tray, as plain GNOME has
    /// none and as every desktop has none while it is still starting. `None`
    /// where there is no D-Bus to test with.
    fn on_a_bus(&self, script: &str) -> Option<String> {
        let out = self
            .command("dbus-run-session")
            .args(["--", "sh", "-c", script])
            .output();
        match out {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            out => Some(text_of(out.unwrap())),
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.rdm(&["daemon", "stop"], &[]);
    }
}

fn write_program(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn text_of(out: Output) -> String {
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    text + &String::from_utf8_lossy(&out.stderr)
}

#[test]
fn an_older_daemon_is_started_again_as_this_version() {
    let desktop = Desktop::new();
    let old = [("RUSTDM_TEST_VERSION", "0.0.1")];
    assert!(desktop.rdm(&["daemon", "start"], &old).contains("0.0.1"));

    let now = desktop.rdm(&["daemon", "start"], &[]);
    let this = format!("rustdm {} is running", rustdm::VERSION);
    assert!(now.contains(&this), "{now}");
    let status = desktop.rdm(&["daemon", "status"], &[]);
    assert!(status.contains(&this), "{status}");
}

#[test]
fn a_newer_daemon_is_left_alone() {
    let desktop = Desktop::new();
    let newer = [("RUSTDM_TEST_VERSION", "99.0.0")];
    desktop.rdm(&["daemon", "start"], &newer);
    let status = desktop.rdm(&["daemon", "start"], &[]);
    assert!(status.contains("99.0.0"), "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_tray_the_notifications_still_come() {
    use rustdm::testing::{pattern_bytes, Mode, TestServer};
    let server = TestServer::start(pattern_bytes(64 * 1024), Mode::Normal).await;
    let desktop = Desktop::new();
    desktop.rdm(&["daemon", "start"], &[]);
    let url = server.url().to_string();
    let script = format!(
        "\"$RDM\" --endpoint \"$S\" tray & t=$!; sleep 3; \
         kill -0 $t && echo waits; \
         \"$RDM\" --endpoint \"$S\" add '{url}' --dir \"$HOME\" --name got.bin; sleep 5; \
         kill $t"
    );
    let Some(said) = desktop.on_a_bus(&script) else {
        return;
    };
    assert!(said.contains("waits"), "the tray gave up: {said}");
    let shown = std::fs::read_to_string(desktop.dir.path().join("shown")).unwrap_or_default();
    assert!(shown.contains("got.bin"), "{shown:?} {said}");
}

#[test]
fn a_new_tray_takes_over_from_the_one_of_an_earlier_login() {
    let desktop = Desktop::new();
    desktop.rdm(&["daemon", "start"], &[]);
    let script = "\"$RDM\" --endpoint \"$S\" tray & old=$!; sleep 1; \
                  \"$RDM\" --endpoint \"$S\" tray & new=$!; sleep 4; \
                  kill -0 $old 2>/dev/null || echo old-ended; \
                  kill -0 $new && echo new-runs; kill $new";
    let Some(said) = desktop.on_a_bus(script) else {
        return;
    };
    assert!(said.contains("old-ended"), "{said}");
    assert!(said.contains("new-runs"), "{said}");
}
