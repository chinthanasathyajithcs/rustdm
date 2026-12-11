//! `refresh_link`: hand a stopped download a fresh link for the same file
//! (spec MCP2a, section 7). rdmd checks every rule; this only words the answer.

use super::answers::{self, size_text};
use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::ipc::protocol::{AddedBy, DownloadStatus, RefreshAnswer, RefreshLinkParams};
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::json;

const MIRROR_WARNING: &str =
    "The new link is on another site: if it isn't exactly the same file, the result will be broken.";
const CHECKED_AT_THE_END: &str = "The checksum is checked at the end.";
const ALLOW_IN_RUSTDM: &str = "Tell the user: they can allow it in rustdm.";
const USERS_DOWNLOAD: &str = "It is the user's download: they can watch it in rustdm.";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RefreshParams {
    /// The download's id, such as "dl_40".
    pub id: String,
    /// The new link to the same file.
    pub link: String,
}

impl RustdmServer {
    pub(super) async fn refresh(&self, p: RefreshParams) -> CallToolResult {
        let params = RefreshLinkParams {
            id: p.id,
            new_url: p.link,
            ai_app: self.app_name(),
        };
        let done: Result<RefreshAnswer, McpFailure> = self
            .link
            .call("download.refresh_link", Some(json!(params)))
            .await;
        match done {
            Ok(done) => {
                let mut fields = json!(answers::view(&done.download));
                fields["mirror"] = json!(done.mirror);
                answer(refresh_text(&done), fields)
            }
            Err(f) => failed(&f),
        }
    }
}

/// "dl_40 · big.iso · 3.4 GiB · continuing from 61%", then any warning.
fn refresh_text(done: &RefreshAnswer) -> String {
    let d = &done.download;
    let next = match (d.status, &d.wait_reason) {
        (DownloadStatus::Waiting, Some(reason)) => {
            format!("waiting for the user's OK ({})", answers::wait_text(reason))
        }
        _ if done.starts_over => "starting over: the new link can't continue part-way".to_string(),
        _ => format!("continuing from {}%", answers::view(d).percent.unwrap_or(0)),
    };
    let mut lines = vec![format!(
        "{} · {} · {} · {next}",
        d.id,
        d.filename,
        size_text(d.total_bytes)
    )];
    match (done.mirror, done.checked) {
        (true, true) => lines.push(CHECKED_AT_THE_END.to_string()),
        (true, false) => lines.push(MIRROR_WARNING.to_string()),
        _ => {}
    }
    let users = d.added_by != Some(AddedBy::Ai);
    if d.status == DownloadStatus::Waiting {
        // allow_download only sees the AI's downloads: the user allows their own in rustdm.
        lines.push(
            if users {
                ALLOW_IN_RUSTDM
            } else {
                answers::WAITING_HINT
            }
            .to_string(),
        );
    }
    if users {
        lines.push(USERS_DOWNLOAD.to_string());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{DownloadSummary, WaitReason};

    fn waiting(by: Option<AddedBy>) -> RefreshAnswer {
        RefreshAnswer {
            download: DownloadSummary {
                id: "dl_40".to_string(),
                filename: "big.iso".to_string(),
                status: DownloadStatus::Waiting,
                wait_reason: Some(WaitReason::LocalNetwork {
                    host: "192.168.1.5".to_string(),
                }),
                total_bytes: Some(2048),
                added_by: by,
                ..DownloadSummary::default()
            },
            mirror: false,
            checked: false,
            starts_over: false,
        }
    }

    #[test]
    fn a_link_that_cannot_continue_part_way_says_it_starts_over() {
        let mut done = waiting(Some(AddedBy::Ai));
        done.download.status = DownloadStatus::Queued;
        done.download.wait_reason = None;
        done.download.downloaded_bytes = 1024;
        done.starts_over = true;
        assert_eq!(
            refresh_text(&done),
            "dl_40 · big.iso · 2.0 KiB · starting over: the new link can't continue part-way"
        );
        done.starts_over = false;
        assert_eq!(
            refresh_text(&done),
            "dl_40 · big.iso · 2.0 KiB · continuing from 50%"
        );
    }

    #[test]
    fn an_ai_download_waiting_after_a_refresh_says_to_ask_and_allow() {
        assert_eq!(
            refresh_text(&waiting(Some(AddedBy::Ai))),
            format!(
                "dl_40 · big.iso · 2.0 KiB · waiting for the user's OK (on the local network: 192.168.1.5)\n{}",
                answers::WAITING_HINT
            )
        );
    }
}
