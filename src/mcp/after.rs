//! `unpack` and `scan` (N1c): what Claude can do with its finished
//! downloads. Both start a job and answer at once; `wait` follows them.

use super::answers::{failure_text, status_line, view};
use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::ipc::protocol::DownloadSummary;
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::json;

const FOLLOW: &str = "Call wait with this id to know when it is done.";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UnpackParam {
    /// The finished download, such as "dl_3". For a set of parts, any part.
    pub id: String,
    /// The archive's password, only when the user gave you one.
    #[serde(default)]
    pub password: Option<String>,
}

impl RustdmServer {
    pub(super) async fn start_after(
        &self,
        id: &str,
        method: &'static str,
        password: Option<String>,
    ) -> CallToolResult {
        let result: Result<DownloadSummary, McpFailure> = async {
            self.ai_download(id).await?;
            let mut params = json!({ "id": id, "by": "ai", "ai_app": self.app_name() });
            if let Some(password) = password {
                params["password"] = json!(password);
            }
            self.link.call(method, Some(params)).await
        }
        .await;
        match result {
            Ok(d) => answer(format!("{}\n{FOLLOW}", status_line(&d)), json!(view(&d))),
            Err(McpFailure::Updated) => failed(&McpFailure::Updated),
            Err(f) => answer(
                format!("{id}: {}", failure_text(&f)),
                json!({ "id": id, "error": failure_text(&f) }),
            ),
        }
    }
}
