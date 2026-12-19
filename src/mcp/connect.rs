//! The files that connect an AI app to rustdm by hand (`rdm mcp files`): the
//! Claude Desktop extension, the `mcpServers` JSON most AI apps read, and a
//! text file that says what to do with them. The setup makes them in the
//! install folder, so there is always a way in when an app can't be set up
//! by itself, or is one rustdm doesn't know.

use super::apps::with_server;
use super::extension::{self, BUNDLE_FILE};
use super::install::Places;
use serde_json::json;
use std::path::{Path, PathBuf};

/// The folder the files are in, inside the install or the data folder.
pub const FILES_FOLDER: &str = "ai-apps";
/// The config for any app that reads `mcpServers`.
pub const CONFIG_FILE: &str = "mcp.json";
pub const HOW_TO_FILE: &str = "How to connect.txt";

/// The folder the setup filled beside `exe`.
fn made_by_setup(exe: &Path) -> Option<PathBuf> {
    let folder = exe.with_file_name(FILES_FOLDER);
    [BUNDLE_FILE, CONFIG_FILE, HOW_TO_FILE]
        .iter()
        .all(|file| folder.join(file).is_file())
        .then_some(folder)
}

/// The folder with the files, ready to use: the setup's, else one made now in
/// the user's rustdm folder, which is always writable.
pub fn ready_folder(places: &Places, exe: &Path) -> Result<PathBuf, String> {
    if let Some(folder) = made_by_setup(exe) {
        return Ok(folder);
    }
    let folder = match &places.local_appdata {
        Some(local) => local.join("rustdm"),
        None => crate::daemon::queue_store::default_data_dir(),
    }
    .join(FILES_FOLDER);
    write_files(&folder, exe)?;
    Ok(folder)
}

/// Make the files in `folder`, for an AI app to run `exe mcp`.
pub fn write_files(folder: &Path, exe: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
    std::fs::create_dir_all(folder).map_err(failed)?;
    extension::write_bundle(&folder.join(BUNDLE_FILE), exe)?;
    let config = config_text(exe)?;
    std::fs::write(folder.join(CONFIG_FILE), &config).map_err(failed)?;
    std::fs::write(folder.join(HOW_TO_FILE), how_to(exe, &config)).map_err(failed)
}

/// `{"mcpServers": {"rustdm": …}}`.
pub fn config_text(exe: &Path) -> Result<String, String> {
    let config = with_server(json!({}), exe);
    serde_json::to_string_pretty(&config)
        .map(|text| text + "\n")
        .map_err(|e| e.to_string())
}

/// How to add the extension in Claude Desktop without rustdm's help.
pub fn claude_desktop_steps(bundle: &Path) -> String {
    format!(
        "In Claude Desktop, open Settings → Extensions → Advanced settings → Install Extension… and choose {}",
        bundle.display()
    )
}

fn how_to(exe: &Path, config: &str) -> String {
    let exe = exe.display();
    let text = format!(
        "\
Connect an AI app to rustdm
===========================

Claude Desktop
  1. Open Settings -> Extensions -> Advanced settings -> Install Extension...
  2. Choose {BUNDLE_FILE} in this folder and click Install.
  3. Quit Claude Desktop fully and open it again.

Claude Code
  Run this in a terminal:
  claude mcp add --scope user rustdm -- \"{exe}\" mcp

Any other AI app
  Open the app's MCP settings and add a local (stdio) server:
    Name:      rustdm
    Command:   {exe}
    Arguments: mcp

  If the app has a config file with \"mcpServers\" in it, {CONFIG_FILE} in this
  folder is ready to use. If the file already lists other servers, copy only
  the \"rustdm\" part into its \"mcpServers\":

{config}
Restart the AI app afterwards. Then ask it: \"What is rustdm downloading?\"
"
    );
    // Notepad of older Windows versions shows bare line feeds as one line.
    if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Program Files\rustdm\rdm.exe")
    }

    #[test]
    fn the_files_run_this_rdm_and_say_how_to_use_them() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("new").join(FILES_FOLDER);
        write_files(&folder, &exe()).unwrap();

        assert!(folder.join(BUNDLE_FILE).is_file());
        let config: Value =
            serde_json::from_slice(&std::fs::read(folder.join(CONFIG_FILE)).unwrap()).unwrap();
        assert_eq!(
            config,
            json!({ "mcpServers": { "rustdm": {
                "command": r"C:\Program Files\rustdm\rdm.exe", "args": ["mcp"]
            }}})
        );
        let text = std::fs::read_to_string(folder.join(HOW_TO_FILE)).unwrap();
        for part in [
            "Install Extension...",
            BUNDLE_FILE,
            r#"claude mcp add --scope user rustdm -- "C:\Program Files\rustdm\rdm.exe" mcp"#,
            r"Command:   C:\Program Files\rustdm\rdm.exe",
            r#""command": "C:\\Program Files\\rustdm\\rdm.exe""#,
        ] {
            assert!(text.contains(part), "{part} is missing:\n{text}");
        }
    }

    #[test]
    fn the_setups_folder_is_used_when_it_is_whole_else_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("program").join("rdm.exe");
        let places = Places {
            local_appdata: Some(dir.path().join("Local")),
            ..Places::default()
        };
        let users = dir.path().join("Local").join("rustdm").join(FILES_FOLDER);
        assert_eq!(ready_folder(&places, &exe).unwrap(), users);
        assert!(users.join(CONFIG_FILE).is_file());

        let setups = exe.with_file_name(FILES_FOLDER);
        write_files(&setups, &exe).unwrap();
        assert_eq!(ready_folder(&places, &exe).unwrap(), setups);

        std::fs::remove_file(setups.join(BUNDLE_FILE)).unwrap();
        assert_eq!(ready_folder(&places, &exe).unwrap(), users);
    }
}
