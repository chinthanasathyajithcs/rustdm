//! `open_in_browser`: numbered parts on pages only the user's browser can
//! open (a file host's button, a browser check), opened there as tabs a few
//! at a time (N1f B). The user presses each site's download button; rustdm
//! catches each part into one folder.

use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::ipc::protocol::{PartsSummary, StartPartsParams};
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OpenPartsParam {
    /// The same link you gave find_files.
    pub page: String,
    /// One set's name as find_files gave it, such as `Game.part*.rar`. Left
    /// out, every page for the browser.
    #[serde(default)]
    pub set: Option<String>,
    /// The folder inside the download folder; left out, the set's name.
    #[serde(default)]
    pub subfolder: Option<String>,
}

impl RustdmServer {
    pub(super) async fn open_parts(&self, p: OpenPartsParam) -> CallToolResult {
        let params = StartPartsParams {
            page: p.page,
            set: p.set,
            subfolder: p.subfolder,
            ai: true,
            ai_app: self.app_name(),
        };
        let started: Result<PartsSummary, McpFailure> = self
            .link
            .another()
            .call("parts.start", Some(json!(params)))
            .await;
        match started {
            Ok(list) => answer(started_text(&list), json!(list)),
            Err(f) => failed(&f),
        }
    }

    /// "Parts in the browser: …" lines for `list`: the lists this AI app
    /// started. None when rdmd has none (or is older).
    pub(super) async fn parts_lines(&self) -> Vec<String> {
        let lists: Result<serde_json::Value, McpFailure> = self.link.call("parts.list", None).await;
        let lists: Vec<PartsSummary> = lists
            .ok()
            .and_then(|v| serde_json::from_value(v["lists"].clone()).ok())
            .unwrap_or_default();
        lists
            .iter()
            .filter(|l| l.for_ai)
            .map(progress_line)
            .collect()
    }
}

/// What the AI tells the user after starting a list.
pub fn started_text(list: &PartsSummary) -> String {
    format!(
        "Ready: {} pages of {} to open in the user's browser; the parts are saved in {}. \
         Tell the user to press the rustdm button in Chrome or Edge and choose Open the parts: \
         rustdm opens {} pages at a time as tabs, they press each site's download button, and \
         each part is caught and saved there, its tab closes and the next page opens. \
         The caught parts show in list and status; follow them with wait.",
        list.total,
        list.name,
        list.folder.display(),
        PARTS_AT_ONCE,
    )
}

/// "Parts in the browser: Game.part*.rar, 23 of 76 caught (3 open as tabs)."
pub fn progress_line(list: &PartsSummary) -> String {
    let open = match list.open {
        0 => String::new(),
        n => format!(" ({n} open as tabs)"),
    };
    format!(
        "Parts in the browser: {}, {} of {} caught{open}.",
        list.name, list.caught, list.total
    )
}

/// Part tabs the extension keeps open at once (its PARTS_AT_ONCE).
const PARTS_AT_ONCE: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn list(caught: usize, open: usize) -> PartsSummary {
        PartsSummary {
            id: "parts_1".into(),
            name: "Game.part*.rar".into(),
            folder: PathBuf::from("/d/Game"),
            total: 76,
            caught,
            open,
            downloads: Vec::new(),
            for_ai: true,
        }
    }

    #[test]
    fn the_ai_is_told_what_the_user_does() {
        let text = started_text(&list(0, 0));
        assert!(text.contains("76 pages of Game.part*.rar"), "{text}");
        assert!(text.contains("Open the parts"), "{text}");
        assert!(
            text.contains("/d/Game") || text.contains("\\d\\Game"),
            "{text}"
        );
    }

    #[test]
    fn progress_in_one_line() {
        assert_eq!(
            progress_line(&list(23, 3)),
            "Parts in the browser: Game.part*.rar, 23 of 76 caught (3 open as tabs)."
        );
        assert_eq!(
            progress_line(&list(76, 0)),
            "Parts in the browser: Game.part*.rar, 76 of 76 caught."
        );
    }
}
