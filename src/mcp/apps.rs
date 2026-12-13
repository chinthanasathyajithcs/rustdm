//! Setting up the other AI apps to use rustdm: Codex (`config.toml`), Cursor
//! (`mcp.json`) and Antigravity (`mcp_config.json`, the editor's and the
//! command line's). Each is set up only where it is installed; every file is
//! backed up before it changes.

use super::install::{
    replace_file, same_program, state_of, update_json_file, without_server, AiApp, PlaceReport,
    PlaceState, Places, ASK_RULE_TOOL, SERVER_NAME,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The apps set up through their own files.
pub const FILE_APPS: [AiApp; 3] = [AiApp::Codex, AiApp::Cursor, AiApp::Antigravity];

/// Codex's table for rustdm, and the tables under it.
const CODEX_TABLE: &str = "mcp_servers.rustdm";

/// The config files `app` reads, where the app is installed.
/// Links are followed, and a file two places share comes once.
pub fn files(places: &Places, app: AiApp) -> Vec<PathBuf> {
    let Some(home) = places.user_profile.as_ref() else {
        return Vec::new();
    };
    let found = |folder: PathBuf, file: &str| folder.is_dir().then(|| folder.join(file));
    match app {
        AiApp::Codex => {
            let folder = places
                .codex_home
                .clone()
                .unwrap_or_else(|| home.join(".codex"));
            found(folder, "config.toml").into_iter().collect()
        }
        AiApp::Cursor => found(home.join(".cursor"), "mcp.json")
            .into_iter()
            .collect(),
        // The editor's file, then the command line's.
        AiApp::Antigravity => [
            found(home.join(".gemini").join("antigravity"), "mcp_config.json"),
            found(home.join(".gemini").join("config"), "mcp_config.json"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        AiApp::Desktop | AiApp::Code => Vec::new(),
    }
    .into_iter()
    .map(|file| real_file(&file))
    .fold(Vec::new(), |mut kept, file| {
        if !kept.contains(&file) {
            kept.push(file);
        }
        kept
    })
}

/// The file a link points to, so it is changed (and counted) once and the link
/// stays: Antigravity's editor file can be a link to its command line's.
fn real_file(file: &Path) -> PathBuf {
    match std::fs::canonicalize(file) {
        Ok(real) => crate::daemon::ai_rules::without_verbatim_prefix(&real),
        Err(_) => file.to_path_buf(),
    }
}

/// `mcpServers.rustdm` running this `rdm`.
pub fn with_server(mut config: Value, exe: &Path) -> Value {
    if let Some(map) = config.as_object_mut() {
        let servers = map.entry("mcpServers").or_insert_with(|| json!({}));
        if let Some(servers) = servers.as_object_mut() {
            let command = exe.to_string_lossy();
            servers.insert(
                SERVER_NAME.to_string(),
                json!({ "command": command, "args": ["mcp"] }),
            );
        }
    }
    config
}

/// Where rustdm is set up for each of the file apps.
pub fn status(places: &Places, exe: &Path) -> Vec<PlaceReport> {
    FILE_APPS
        .into_iter()
        .flat_map(|app| app_status(places, app, exe))
        .collect()
}

fn app_status(places: &Places, app: AiApp, exe: &Path) -> Vec<PlaceReport> {
    let files = files(places, app);
    if files.is_empty() {
        return vec![PlaceReport {
            app,
            file: None,
            state: PlaceState::NotInstalled,
        }];
    }
    files
        .into_iter()
        .map(|file| PlaceReport {
            app,
            state: match app {
                AiApp::Codex => codex_state(&file, exe),
                _ => state_of(&file, exe),
            },
            file: Some(file),
        })
        .collect()
}

/// Set up `app`; one line per file, or one saying it isn't installed.
pub fn install(places: &Places, app: AiApp, exe: &Path) -> Vec<String> {
    let files = files(places, app);
    if files.is_empty() {
        return vec![format!("{}: not found on this computer.", app.name())];
    }
    files
        .iter()
        .map(|file| {
            let done = match app {
                AiApp::Codex => change_codex(file, |text| codex_with(text, exe)),
                _ => update_json_file(file, |config| with_server(config, exe)),
            };
            match done {
                Ok(_) if app == AiApp::Codex => format!(
                    "Codex: set up in {}; it asks before allow_download. Restart Codex to load it.",
                    file.display()
                ),
                Ok(_) => format!(
                    "{}: set up in {}. Restart {} to load it.",
                    app.name(),
                    file.display(),
                    app.name()
                ),
                Err(why) => format!(
                    "{}: {} could not be read ({why}); left as it is.",
                    app.name(),
                    file.display()
                ),
            }
        })
        .collect()
}

/// Take rustdm out of `app`'s files; a line for each file that changed.
pub fn uninstall(places: &Places, app: AiApp) -> Vec<String> {
    files(places, app)
        .iter()
        .filter(|file| file.exists())
        .filter_map(|file| {
            let done = match app {
                AiApp::Codex => change_codex(file, codex_without),
                _ => update_json_file(file, without_server),
            };
            match done {
                Ok(true) => Some(format!("{}: removed from {}", app.name(), file.display())),
                Ok(false) => None,
                Err(why) => Some(format!(
                    "{}: {} could not be read ({why}); left as it is.",
                    app.name(),
                    file.display()
                )),
            }
        })
        .collect()
}

/// Set up every file app that is installed.
pub fn install_all(places: &Places, exe: &Path) -> Vec<String> {
    FILE_APPS
        .into_iter()
        .filter(|app| !files(places, *app).is_empty())
        .flat_map(|app| install(places, app, exe))
        .collect()
}

pub fn uninstall_all(places: &Places) -> Vec<String> {
    FILE_APPS
        .into_iter()
        .flat_map(|app| uninstall(places, app))
        .collect()
}

fn codex_state(file: &Path, exe: &Path) -> PlaceState {
    match std::fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PlaceState::NotSetUp,
        Err(e) => PlaceState::Unreadable { why: e.to_string() },
        Ok(bytes) => match codex_command(&String::from_utf8_lossy(&bytes)) {
            None => PlaceState::NotSetUp,
            Some(path) if same_program(&path, exe) => PlaceState::SetUp,
            Some(path) => PlaceState::Stale { path },
        },
    }
}

/// Change Codex's `config.toml` as text, so the user's own lines and comments
/// stay as they are. Returns whether it changed.
fn change_codex(file: &Path, change: impl FnOnce(&str) -> String) -> Result<bool, String> {
    let old = match std::fs::read(file) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let before = match &old {
        Some(bytes) => std::str::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_string())?,
        None => "",
    };
    let after = change(before);
    if after == before {
        return Ok(false);
    }
    replace_file(file, old.as_deref(), &after)?;
    Ok(true)
}

/// A TOML table header's name: `mcp_servers.rustdm` for `[mcp_servers.rustdm]`.
fn header(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if !line.starts_with('[') {
        return None;
    }
    let name = line.trim_start_matches('[').split(']').next()?;
    Some(name.trim())
}

fn is_ours(table: &str) -> bool {
    table == CODEX_TABLE || table.starts_with(&format!("{CODEX_TABLE}."))
}

/// The text without rustdm's tables.
pub fn codex_without(text: &str) -> String {
    let mut skipping = false;
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            if let Some(table) = header(line) {
                skipping = is_ours(table);
            }
            !skipping
        })
        .collect();
    if kept.len() == text.lines().count() {
        return text.to_string();
    }
    let joined = kept.join("\n");
    let trimmed = joined.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// The text with rustdm's tables at the end, running this `rdm`; Codex asks
/// before every `allow_download`.
pub fn codex_with(text: &str, exe: &Path) -> String {
    let base = codex_without(text);
    let mut out = base.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!(
        "[{CODEX_TABLE}]\ncommand = {}\nargs = [\"mcp\"]\n\n[{CODEX_TABLE}.tools.{ASK_RULE_TOOL}]\napproval_mode = \"prompt\"\n",
        toml_string(&exe.to_string_lossy())
    ));
    out
}

/// The command in rustdm's Codex table, if there is one.
pub fn codex_command(text: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        if let Some(table) = header(line) {
            inside = table == CODEX_TABLE;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "command" {
            return parse_toml_string(value);
        }
    }
    None
}

/// A literal string ('C:\x') when it can be one, else a basic one.
fn toml_string(text: &str) -> String {
    if text.contains('\'') || text.contains('\n') {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("'{text}'")
    }
}

fn parse_toml_string(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('\'') {
        return rest.split('\'').next().map(str::to_string);
    }
    let rest = value.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// Whether `file` (an app's JSON file) has rustdm in it; used by tests.
#[cfg(test)]
fn json_command(file: &Path) -> Option<String> {
    use super::install::{read_file_json, server_command};
    read_file_json(file)
        .ok()
        .flatten()
        .as_ref()
        .and_then(server_command)
}

#[cfg(test)]
mod tests {
    use super::super::install::read_file_json;
    use super::*;

    struct Home {
        _dir: tempfile::TempDir,
        places: Places,
        profile: PathBuf,
    }

    fn home(folders: &[&str]) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("user");
        for folder in folders {
            std::fs::create_dir_all(profile.join(folder)).unwrap();
        }
        let places = Places {
            user_profile: Some(profile.clone()),
            ..Places::default()
        };
        Home {
            _dir: dir,
            places,
            profile,
        }
    }

    const RDM: &str = r"C:\Users\u\rustdm\rdm.exe";

    #[test]
    fn only_installed_apps_have_files() {
        let h = home(&[".codex", ".gemini/antigravity"]);
        assert_eq!(files(&h.places, AiApp::Cursor), Vec::<PathBuf>::new());
        assert_eq!(
            files(&h.places, AiApp::Codex),
            vec![h.profile.join(".codex").join("config.toml")]
        );
        assert_eq!(files(&h.places, AiApp::Antigravity).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_changed_once_and_stays_a_link() {
        let h = home(&[".gemini/antigravity", ".gemini/config"]);
        let real = h.profile.join(".gemini/config/mcp_config.json");
        let link = h.profile.join(".gemini/antigravity/mcp_config.json");
        std::fs::write(&real, r#"{"mcpServers":{}}"#).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let found = files(&h.places, AiApp::Antigravity);
        assert_eq!(found, vec![std::fs::canonicalize(&real).unwrap()]);
        assert_eq!(
            install(&h.places, AiApp::Antigravity, Path::new(RDM)).len(),
            1
        );
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(json_command(&link).as_deref(), Some(RDM));
    }

    #[test]
    fn codex_home_wins_over_the_usual_folder() {
        let h = home(&["elsewhere"]);
        let places = Places {
            codex_home: Some(h.profile.join("elsewhere")),
            ..h.places.clone()
        };
        assert_eq!(
            files(&places, AiApp::Codex),
            vec![h.profile.join("elsewhere").join("config.toml")]
        );
    }

    #[test]
    fn codex_gets_its_table_and_the_ask_rule_and_keeps_the_rest() {
        let text = "model = \"gpt\"\n# mine\n[mcp_servers.other]\ncommand = 'x'\n";
        let out = codex_with(text, Path::new(RDM));
        assert!(out.starts_with(text), "{out}");
        assert!(
            out.contains(
                "[mcp_servers.rustdm]\ncommand = 'C:\\Users\\u\\rustdm\\rdm.exe'\nargs = [\"mcp\"]"
            ),
            "{out}"
        );
        assert!(
            out.contains("[mcp_servers.rustdm.tools.allow_download]\napproval_mode = \"prompt\""),
            "{out}"
        );
        assert_eq!(codex_command(&out).as_deref(), Some(RDM));
    }

    #[test]
    fn setting_codex_up_twice_leaves_one_table() {
        let once = codex_with("", Path::new(RDM));
        let twice = codex_with(&once, Path::new(r"D:\new\rdm.exe"));
        assert_eq!(twice.matches("[mcp_servers.rustdm]").count(), 1, "{twice}");
        assert_eq!(codex_command(&twice).as_deref(), Some(r"D:\new\rdm.exe"));
    }

    #[test]
    fn removing_from_codex_keeps_tables_after_ours() {
        let text = "a = 1\n\n[mcp_servers.rustdm]\ncommand = 'x'\n\n[mcp_servers.rustdm.tools.allow_download]\napproval_mode = \"prompt\"\n\n[desktop]\nb = 2\n";
        let out = codex_without(text);
        assert_eq!(out, "a = 1\n\n[desktop]\nb = 2\n");
        assert_eq!(codex_without("a = 1\n"), "a = 1\n", "nothing to take out");
    }

    #[test]
    fn a_path_with_a_quote_is_written_as_a_basic_string() {
        let exe = Path::new(r"C:\Users\o'neil\rdm.exe");
        let out = codex_with("", exe);
        assert!(
            out.contains(r#"command = "C:\\Users\\o'neil\\rdm.exe""#),
            "{out}"
        );
        assert_eq!(
            codex_command(&out).as_deref(),
            Some(r"C:\Users\o'neil\rdm.exe")
        );
    }

    #[test]
    fn install_status_and_uninstall_for_every_installed_app() {
        let h = home(&[".codex", ".cursor", ".gemini/antigravity", ".gemini/config"]);
        let exe = Path::new(RDM);
        let lines = install_all(&h.places, exe);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("Codex: set up"), "{lines:?}");

        let cursor = h.profile.join(".cursor").join("mcp.json");
        assert_eq!(json_command(&cursor).as_deref(), Some(RDM));
        let config = read_file_json(&cursor).unwrap().unwrap();
        assert_eq!(config["mcpServers"]["rustdm"]["args"], json!(["mcp"]));

        let states: Vec<PlaceState> = status(&h.places, exe)
            .into_iter()
            .map(|r| r.state)
            .collect();
        assert_eq!(states, vec![PlaceState::SetUp; 4]);

        let removed = uninstall_all(&h.places);
        assert_eq!(removed.len(), 4, "{removed:?}");
        let states: Vec<PlaceState> = status(&h.places, exe)
            .into_iter()
            .map(|r| r.state)
            .collect();
        assert_eq!(states, vec![PlaceState::NotSetUp; 4]);
    }

    #[test]
    fn an_app_not_installed_is_reported_and_left_alone() {
        let h = home(&[]);
        let reports = status(&h.places, Path::new(RDM));
        assert_eq!(reports.len(), 3);
        assert!(reports.iter().all(|r| r.state == PlaceState::NotInstalled));
        assert!(install_all(&h.places, Path::new(RDM)).is_empty());
        assert_eq!(
            install(&h.places, AiApp::Cursor, Path::new(RDM)),
            vec!["Cursor: not found on this computer.".to_string()]
        );
    }

    #[test]
    fn a_moved_rdm_is_out_of_date_and_other_servers_stay() {
        let h = home(&[".cursor"]);
        let file = h.profile.join(".cursor").join("mcp.json");
        std::fs::write(
            &file,
            r#"{"mcpServers":{"other":{"command":"x"},"rustdm":{"command":"D:\\old\\rdm.exe"}}}"#,
        )
        .unwrap();
        let state = &status(&h.places, Path::new(RDM))[1].state;
        assert_eq!(
            state,
            &PlaceState::Stale {
                path: r"D:\old\rdm.exe".into()
            }
        );
        install(&h.places, AiApp::Cursor, Path::new(RDM));
        let config = read_file_json(&file).unwrap().unwrap();
        assert_eq!(config["mcpServers"]["other"]["command"], "x");
        assert!(file.with_file_name("mcp.json.rdm-backup").exists());
    }

    #[test]
    fn a_broken_json_file_is_not_touched() {
        let h = home(&[".cursor"]);
        let file = h.profile.join(".cursor").join("mcp.json");
        std::fs::write(&file, "{ not json").unwrap();
        let lines = install(&h.places, AiApp::Cursor, Path::new(RDM));
        assert!(lines[0].contains("could not be read"), "{lines:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    }
}
