//! rustdm as a Claude Desktop extension (`rustdm.mcpb`): Claude Desktop shows
//! an extension's icon, which it does not for a server in its config file.
//! The bundle holds only its manifest, the icon and a note; it runs the `rdm`
//! that made it, so updating rustdm in place needs nothing more.

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

/// The extension file, made with the others in `super::connect`.
pub const BUNDLE_FILE: &str = "rustdm.mcpb";
/// Claude Desktop names an installed extension from its author and name, so
/// this stays the same from one version to the next.
const AUTHOR: &str = "ChinthanaSathyajith";
const ICON_FILE: &str = "icon.png";
/// A bundle's `entry_point` must be a file in it; this one says what runs.
const NOTE_FILE: &str = "README.txt";
const ICON: &[u8] = include_bytes!("../../assets/icon/rustdm-256.png");
const EXTENSIONS_FOLDER: &str = "Claude Extensions";

/// The extension's `manifest.json`: it runs `exe mcp`.
pub fn manifest(exe: &Path) -> Value {
    let tools: Vec<Value> = crate::mcp::tools::RustdmServer::tool_list()
        .into_iter()
        .map(|tool| {
            let text = tool.description.as_deref().unwrap_or_default();
            json!({ "name": tool.name, "description": first_sentence(text) })
        })
        .collect();
    json!({
        "manifest_version": "0.3",
        "name": crate::mcp::install::SERVER_NAME,
        "display_name": "rustdm",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Download files with rustdm's fast engine: many connections, resume, retries.",
        "author": { "name": AUTHOR },
        "icon": ICON_FILE,
        "icons": [{ "src": ICON_FILE, "size": "256x256" }],
        "server": {
            "type": "binary",
            "entry_point": NOTE_FILE,
            "mcp_config": { "command": exe.to_string_lossy(), "args": ["mcp"], "env": {} }
        },
        "tools": tools,
        "compatibility": { "platforms": ["win32"] }
    })
}

/// "Pause your downloads." from "Pause your downloads. They keep …".
fn first_sentence(text: &str) -> String {
    match text.find(". ") {
        Some(end) => text[..=end].to_string(),
        None => text.to_string(),
    }
}

/// Write `rustdm.mcpb` at `path`: the manifest, the icon and the note.
pub fn write_bundle(path: &Path, exe: &Path) -> Result<(), String> {
    let manifest = serde_json::to_string_pretty(&manifest(exe)).map_err(|e| e.to_string())?;
    let note = format!("This extension runs rustdm at {}.\n", exe.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in [
        ("manifest.json", manifest.as_bytes()),
        (ICON_FILE, ICON),
        (NOTE_FILE, note.as_bytes()),
    ] {
        zip.start_file(name, options).map_err(|e| e.to_string())?;
        zip.write_all(bytes).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// The `rdm` the rustdm extension installed in this Claude folder runs, if
/// there is one.
pub fn installed_command(claude_folder: &Path) -> Option<String> {
    std::fs::read_dir(claude_folder.join(EXTENSIONS_FOLDER))
        .ok()?
        .flatten()
        .filter_map(|entry| std::fs::read(entry.path().join("manifest.json")).ok())
        .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .find(|m| m["name"] == crate::mcp::install::SERVER_NAME)
        .and_then(|m| {
            m["server"]["mcp_config"]["command"]
                .as_str()
                .map(str::to_string)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::path::PathBuf;

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Tools\rustdm\rdm.exe")
    }

    #[test]
    fn the_manifest_runs_this_rdm_as_rustdm() {
        let m = manifest(&exe());
        assert_eq!(m["manifest_version"], "0.3");
        assert_eq!(m["name"], "rustdm");
        assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(m["author"]["name"], AUTHOR);
        assert_eq!(m["icon"], ICON_FILE);
        assert_eq!(m["server"]["type"], "binary");
        assert_eq!(m["server"]["entry_point"], NOTE_FILE);
        assert_eq!(
            m["server"]["mcp_config"]["command"],
            r"C:\Tools\rustdm\rdm.exe"
        );
        assert_eq!(
            m["server"]["mcp_config"]["args"],
            serde_json::json!(["mcp"])
        );
    }

    #[test]
    fn the_manifest_lists_every_tool_rustdm_has_in_one_sentence() {
        let m = manifest(&exe());
        let mut listed: Vec<String> = m["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        let mut actual: Vec<String> = crate::mcp::tools::RustdmServer::tool_list()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        listed.sort();
        actual.sort();
        assert_eq!(listed, actual);
        for tool in m["tools"].as_array().unwrap() {
            let text = tool["description"].as_str().unwrap();
            assert!(
                text.ends_with('.') && !text.trim_end_matches('.').contains(". "),
                "{text}"
            );
        }
    }

    #[test]
    fn the_bundle_holds_the_manifest_the_icon_and_the_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(BUNDLE_FILE);
        write_bundle(&path, &exe()).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut read = |name: &str| {
            let mut bytes = Vec::new();
            zip.by_name(name).unwrap().read_to_end(&mut bytes).unwrap();
            bytes
        };
        let m: serde_json::Value = serde_json::from_slice(&read("manifest.json")).unwrap();
        assert_eq!(
            m["server"]["mcp_config"]["command"],
            r"C:\Tools\rustdm\rdm.exe"
        );
        assert!(read(ICON_FILE).starts_with(b"\x89PNG"));
        assert!(!read(NOTE_FILE).is_empty());
    }

    #[test]
    fn an_installed_extension_says_which_rdm_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed_command(dir.path()), None);
        let folder = dir
            .path()
            .join("Claude Extensions")
            .join("local.mcpb.someone.rustdm");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("manifest.json"),
            serde_json::to_string(&manifest(&exe())).unwrap(),
        )
        .unwrap();
        let other = dir
            .path()
            .join("Claude Extensions")
            .join("local.mcpb.x.other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("manifest.json"), r#"{"name":"other"}"#).unwrap();
        assert_eq!(
            installed_command(dir.path()).as_deref(),
            Some(r"C:\Tools\rustdm\rdm.exe")
        );
    }
}
