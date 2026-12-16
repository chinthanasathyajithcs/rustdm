//! Watching and steering Claude's downloads: `wait`, `pause`, `resume`,
//! `cancel` and `allow_download` (spec MCP1, 5.3). Every id goes through the
//! fence first, so another download is "not found".

use super::answers::{failure_text, status_line, view};
use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::ipc::protocol::{DownloadStatus, DownloadSummary, ScanState, UnpackState};
use rmcp::model::{CallToolResult, ProgressNotificationParam, ProgressToken};
use rmcp::schemars::{self, JsonSchema};
use rmcp::{Peer, RoleServer};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};

pub const WAIT_DEFAULT_SECS: u64 = 300;
pub const WAIT_MAX_SECS: u64 = 600;
const POLL: Duration = Duration::from_millis(500);
const PROGRESS_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitParams {
    /// The downloads to wait for, such as ["dl_3"].
    pub ids: Vec<String>,
    /// How long to wait at most, in seconds: 300 if left out, 600 at most.
    #[serde(default)]
    pub max_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdParam {
    /// The download's id, such as "dl_3".
    pub id: String,
}

/// Nothing more will happen to it without someone acting: an unpack or
/// virus scan still running counts as happening.
fn settled(d: &DownloadSummary) -> bool {
    let after_running =
        matches!(d.unpack, Some(UnpackState::Running { .. })) || d.scan == Some(ScanState::Running);
    !after_running
        && matches!(
            d.status,
            DownloadStatus::Completed
                | DownloadStatus::Failed
                | DownloadStatus::Cancelled
                | DownloadStatus::Waiting
                | DownloadStatus::Choosing
                | DownloadStatus::Paused
        )
}

impl RustdmServer {
    pub(super) async fn wait_for(
        &self,
        p: WaitParams,
        token: Option<ProgressToken>,
        peer: Peer<RoleServer>,
    ) -> CallToolResult {
        let limit = Duration::from_secs(
            p.max_seconds
                .unwrap_or(WAIT_DEFAULT_SECS)
                .min(WAIT_MAX_SECS),
        );
        let started = Instant::now();
        let mut last_progress: Option<Instant> = None;
        loop {
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for id in &p.ids {
                match self.ai_download(id).await {
                    Ok(d) => found.push(d),
                    Err(McpFailure::NotFound) => missing.push(id.clone()),
                    Err(f) => return failed(&f),
                }
            }
            let all_settled = found.iter().all(settled);
            let out_of_time = started.elapsed() >= limit;
            if all_settled || out_of_time {
                let mut lines: Vec<String> = found.iter().map(status_line).collect();
                lines.extend(missing.iter().map(|id| format!("{id}: not found")));
                if !all_settled {
                    lines.push(format!(
                        "Still running after {} s; call wait again to keep watching.",
                        limit.as_secs()
                    ));
                }
                return answer(
                    lines.join("\n"),
                    json!({
                        "downloads": found.iter().map(view).collect::<Vec<_>>(),
                        "not_found": missing,
                        "still_running": !all_settled,
                        "waited_up_to_secs": limit.as_secs(),
                    }),
                );
            }
            if let Some(token) = &token {
                if last_progress.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) {
                    last_progress = Some(Instant::now());
                    let done: u64 = found.iter().map(|d| d.downloaded_bytes).sum();
                    let totals: Option<u64> = found.iter().map(|d| d.total_bytes).sum();
                    let mut note = ProgressNotificationParam::new(token.clone(), done as f64);
                    if let Some(total) = totals {
                        note = note.with_total(total as f64);
                    }
                    let _ = peer.notify_progress(note).await;
                }
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// `download.<method>` for each id that is Claude's.
    pub(super) async fn act_on(&self, ids: &[String], method: &'static str) -> CallToolResult {
        self.each_id(ids, |id| async move {
            self.ai_download(&id).await?;
            let params = match method {
                "download.cancel" => {
                    json!({ "id": id, "delete_partial": true, "by": "ai", "ai_app": self.app_name() })
                }
                _ => json!({ "id": id, "by": "ai", "ai_app": self.app_name() }),
            };
            self.link.call(method, Some(params)).await
        })
        .await
    }

    pub(super) async fn allow(&self, id: &str) -> CallToolResult {
        let result: Result<DownloadSummary, McpFailure> = async {
            self.ai_download(id).await?;
            self.link
                .call(
                    "download.allow",
                    Some(json!({ "id": id, "by": "ai", "ai_app": self.app_name() })),
                )
                .await
        }
        .await;
        match result {
            Ok(d) => answer(format!("Allowed. {}", status_line(&d)), json!(view(&d))),
            Err(McpFailure::NotFound) => answer(
                format!("{id}: not found"),
                json!({ "id": id, "error": "not found" }),
            ),
            Err(f) => answer(
                failure_text(&f),
                json!({ "id": id, "error": failure_text(&f) }),
            ),
        }
    }
}
