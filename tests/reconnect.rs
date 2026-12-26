//! `rdm reconnect` as the setup runs it: connections follow rustdm to its new
//! folder, and nothing new is connected.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

struct Home(tempfile::TempDir);

impl Home {
    /// A user with Chrome, Codex and Cursor.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in [".config/google-chrome", ".codex", ".cursor"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        Self(dir)
    }

    fn file(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    fn chrome(&self) -> PathBuf {
        let hosts = self.file(".config/google-chrome/NativeMessagingHosts");
        std::fs::read_dir(&hosts)
            .ok()
            .and_then(|mut found| found.next())
            .map_or(hosts.join("none"), |entry| entry.unwrap().path())
    }

    fn rdm(&self, program: &Path, args: &[&str]) {
        let out = Command::new(program)
            .args(args)
            .env("HOME", self.0.path())
            .env("PATH", "/nowhere")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("CODEX_HOME")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn what_was_connected_follows_rustdm_to_its_new_folder() {
    let home = Home::new();
    let old = home.file("old/rdm");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_rdm"), &old).unwrap();
    home.rdm(&old, &["browser", "install"]);
    let codex = home.file(".codex/config.toml");
    let entry = format!("[mcp_servers.rustdm]\ncommand = '{}'\n", old.display());
    std::fs::write(&codex, entry).unwrap();
    let old = old.display().to_string();
    assert!(text(&home.chrome()).contains(&old));

    let new = Path::new(env!("CARGO_BIN_EXE_rdm"));
    home.rdm(new, &["reconnect"]);

    for file in [home.chrome(), codex] {
        let text = text(&file);
        assert!(!text.contains(&old), "{text}");
        assert!(text.contains(&new.display().to_string()), "{text}");
    }
    assert!(
        !home.file(".cursor/mcp.json").exists(),
        "Cursor wasn't connected"
    );
}

#[test]
fn nothing_new_is_connected() {
    let home = Home::new();
    home.rdm(Path::new(env!("CARGO_BIN_EXE_rdm")), &["reconnect"]);
    assert!(!home.chrome().exists());
    assert!(!home.file(".codex/config.toml").exists());
    assert!(!home.file(".cursor/mcp.json").exists());
}
