//! `download.refresh_link`: a stopped download continues from a new link for
//! the same file (spec MCP2a, section 7).

use super::task::TaskRecord;
use super::{ai_rules, DaemonCore};
use crate::ipc::protocol::{
    DownloadStatus, RefreshAnswer, RefreshLinkParams, RpcError, WaitReason,
};
use crate::probe::{probe, Probe};
use crate::tui::format::format_bytes;
use url::Url;

const PLAIN_LINKS_ONLY: &str =
    "only http and https links without a user name or password can be used.";

/// Why this download can't take a new link (rules 2 to 4), or `None`.
pub fn refusal(task: &TaskRecord) -> Option<String> {
    let id = &task.id;
    let stopped = matches!(task.status, DownloadStatus::Paused | DownloadStatus::Failed);
    if task.running || !stopped {
        let state = serde_json::to_value(task.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        return Some(format!(
            "{id} is {state}; only a paused or failed download can take a new link."
        ));
    }
    if task.video.is_some() || task.quality_text.is_some() {
        return Some(format!(
            "{id} is a video; videos get fresh links by themselves, so resume it instead."
        ));
    }
    if task.signed_in {
        return Some(format!(
            "{id} needed a sign-in in the browser; start it again from the browser to continue it."
        ));
    }
    None
}

/// The same host, case ignored.
pub fn same_site(old: &Url, new: &Url) -> bool {
    match (old.host_str(), new.host_str()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// An http or https link with no user name or password in it (rule 5).
pub fn usable_link(link: &str) -> Result<Url, String> {
    match Url::parse(link) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none() =>
        {
            Ok(url)
        }
        _ => Err(PLAIN_LINKS_ONLY.to_string()),
    }
}

impl DaemonCore {
    /// The new link must be a file of the download's size (rule 7). Never
    /// with the download's cookies: the AI apps' client has none. It is not
    /// led home by a redirect either; only a link the user sees there asks.
    async fn look_at(&self, new: &Url, size: Option<u64>) -> Result<Probe, RpcError> {
        let found = probe(&self.ai_client, new)
            .await
            .map_err(|e| RpcError::refresh_refused(format!("that link is not a file: {e}.")))?;
        if found.is_unwanted_web_page() {
            return Err(RpcError::refresh_refused(
                "that link is not a file: it opened a web page.",
            ));
        }
        if let Some(size) = size {
            if found.total != Some(size) {
                let new_size = found
                    .total
                    .map(format_bytes)
                    .unwrap_or_else(|| "size not known".to_string());
                return Err(RpcError::refresh_refused(format!(
                    "that link is a different file ({new_size}; the download is {}).",
                    format_bytes(size)
                )));
            }
        }
        Ok(found)
    }

    /// Give a stopped download a new link for the same file and carry on
    /// from its partial file. Every refusal is one plain sentence.
    pub async fn refresh_link(&self, p: RefreshLinkParams) -> Result<RefreshAnswer, RpcError> {
        let task_lock = self
            .get_task(&p.id)
            .map_err(|_| RpcError::refresh_refused(format!("no download {}.", p.id)))?;
        let (old_url, size) = {
            let task = task_lock.lock().unwrap();
            if let Some(why) = refusal(&task) {
                return Err(RpcError::refresh_refused(why));
            }
            (task.url.clone(), task.total_bytes)
        };
        let new = usable_link(&p.new_url).map_err(RpcError::refresh_refused)?;
        let local = if self.ai_rules.local_network_ok {
            None
        } else {
            ai_rules::local_host(&new)
        };
        // A home-network link is never opened before the user's OK: the engine
        // checks its size and version tag once the user allows it.
        let found = match local {
            Some(_) => None,
            None => Some(self.look_at(&new, size).await?),
        };
        let mirror = Url::parse(&old_url).map_or(true, |old| !same_site(&old, &new));
        // The engine starts again from byte 0 on a link without ranges.
        let starts_over = found.as_ref().is_some_and(|f| !f.ranges_supported);
        let ask_me = self.get_defaults().ask_before_ai_downloads;
        let answer = {
            let mut task = task_lock.lock().unwrap();
            // It may have been resumed while the link was looked at.
            if let Some(why) = refusal(&task) {
                return Err(RpcError::refresh_refused(why));
            }
            if let Some(state_file) = task.state_file().filter(|f| f.exists()) {
                let validator = found.filter(|_| mirror).map(|f| f.validator);
                crate::state::rewrite_source(&state_file, new.as_str(), validator).map_err(
                    |e| RpcError::refresh_refused(format!("couldn't keep the new link: {e}.")),
                )?;
            }
            task.url = new.to_string();
            task.forget_mismatched_copy();
            task.requeue();
            if let Some(host) = local {
                task.status = DownloadStatus::Waiting;
                task.wait_reason = Some(WaitReason::LocalNetwork { host });
            } else if ask_me {
                task.status = DownloadStatus::Waiting;
                task.wait_reason = Some(WaitReason::NewLink {
                    host: new.host_str().unwrap_or_default().to_string(),
                });
            }
            let who = ai_rules::who(
                p.ai_app
                    .as_deref()
                    .and_then(ai_rules::clean_app_name)
                    .as_deref(),
            );
            tracing::info!(
                "{} link refreshed by {who}: {}",
                task.id,
                new.origin().ascii_serialization()
            );
            RefreshAnswer {
                download: task.to_summary(),
                mirror,
                checked: task.sha256.is_some(),
                starts_over,
            }
        };
        self.persist();
        self.schedule();
        let host = new.host_str().unwrap_or_default().to_string();
        self.note_new_link(&answer.download, host, p.ai_app.as_deref());
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::DownloadStatus;

    fn task(status: DownloadStatus) -> TaskRecord {
        let mut task = TaskRecord::new(
            "dl_40".to_string(),
            "https://a.example/big.iso".to_string(),
            std::path::PathBuf::from("/dl"),
            None,
            8,
        );
        task.status = status;
        task
    }

    #[test]
    fn a_paused_or_failed_file_can_take_a_new_link() {
        assert_eq!(refusal(&task(DownloadStatus::Paused)), None);
        assert_eq!(refusal(&task(DownloadStatus::Failed)), None);
    }

    #[test]
    fn a_running_download_is_refused() {
        let mut running = task(DownloadStatus::Paused);
        running.running = true;
        assert_eq!(
            refusal(&running).as_deref(),
            Some("dl_40 is paused; only a paused or failed download can take a new link.")
        );
    }

    #[test]
    fn other_states_are_refused_by_name() {
        for (status, word) in [
            (DownloadStatus::Completed, "completed"),
            (DownloadStatus::Waiting, "waiting"),
            (DownloadStatus::Choosing, "choosing"),
            (DownloadStatus::Active, "active"),
        ] {
            assert_eq!(
                refusal(&task(status)),
                Some(format!(
                    "dl_40 is {word}; only a paused or failed download can take a new link."
                ))
            );
        }
    }

    #[test]
    fn a_video_is_refused() {
        let mut video = task(DownloadStatus::Paused);
        video.quality_text = Some("720p".to_string());
        assert_eq!(
            refusal(&video).as_deref(),
            Some("dl_40 is a video; videos get fresh links by themselves, so resume it instead.")
        );
    }

    #[test]
    fn a_signed_in_download_is_refused() {
        let mut signed = task(DownloadStatus::Failed);
        signed.signed_in = true;
        assert_eq!(
            refusal(&signed).as_deref(),
            Some("dl_40 needed a sign-in in the browser; start it again from the browser to continue it.")
        );
    }

    #[test]
    fn the_same_host_is_the_same_site_whatever_the_case() {
        let old = url::Url::parse("https://A.example/x").unwrap();
        assert!(same_site(
            &old,
            &url::Url::parse("https://a.example/y").unwrap()
        ));
        assert!(!same_site(
            &old,
            &url::Url::parse("https://b.example/x").unwrap()
        ));
    }

    #[test]
    fn only_plain_web_links_are_taken() {
        assert!(usable_link("https://a.example/x").is_ok());
        for bad in ["ftp://a.example/x", "https://me:pw@a.example/x", "nope"] {
            assert_eq!(
                usable_link(bad).unwrap_err(),
                "only http and https links without a user name or password can be used."
            );
        }
    }
}
