//! The `download` action (spec MCP1, 5.4): many links at once, a new folder
//! for several, a video only once the user has picked its quality, and a
//! plain hint for every link rustdm will not add.

use super::answers::{
    self, check_text, scan_note, size_text, video_text, wait_text, ASK_QUALITY, NO_RESUME,
    WAITING_HINT,
};
use super::batch::{batch_folder, folder_name};
use super::link::McpFailure;
use super::tools::{answer, failed, RustdmServer};
use crate::cloud::{recognise, CloudLink};
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadDefaults, DownloadStatus, DownloadSummary, Found,
    LinkCheck, LinkKind, LookUpResult,
};
use crate::tools::checksum::normalize_hash;
use crate::video::choices::pick;
use crate::video::{parse_quality, Quality, VideoChoices};
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use url::Url;

/// The most links one `download` call takes.
pub const MAX_LINKS: usize = 100;
const FOLDER_ALONE: &str = "Give a folder link on its own.";
const SHA256_FORMAT: &str = "sha256 must be 64 hex digits.";
const SHA256_ALONE: &str =
    "not added: a checksum can only be checked for one file link; send it on its own.";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DownloadParams {
    /// The links to download, 1 to 100.
    pub links: Vec<String>,
    /// For video links: "best", "audio", or a height such as "1080p". Leave it
    /// out to get the list of qualities to ask the user from.
    #[serde(default)]
    pub quality: Option<String>,
    /// A folder other than the user's download folder. The download then waits
    /// for the user's OK.
    #[serde(default)]
    pub folder: Option<String>,
    /// A name for the new folder several files go into, such as the page or
    /// shared folder's title.
    #[serde(default)]
    pub subfolder: Option<String>,
    /// For one shared folder link with more than 20 files: download every file.
    /// Never set it unless the user said to download everything.
    #[serde(default)]
    pub all: bool,
    /// For one shared folder link: only these files, named as check_link or
    /// download listed them ("Week 1/notes.pdf").
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// The file's SHA-256 as the site publishes it (64 hex digits). Only with
    /// a single file link.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Download even if the user already has this file. Set it only when the
    /// user asks for another copy or another video quality.
    #[serde(default)]
    pub again: bool,
    /// Start later instead of now, in the user's local time: "23:30",
    /// "11 pm", "tomorrow 02:00", "in 2 hours" or "2026-12-18 02:00".
    #[serde(default)]
    pub start_at: Option<String>,
}

/// What every link of one `download` call is added with.
struct AddWith<'a> {
    quality: Option<&'a str>,
    sha256: Option<&'a str>,
    again: bool,
    folder: &'a std::path::Path,
    request: &'a str,
    /// Unix seconds.
    start_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Started,
    Queued,
    Waiting,
    NotAdded,
    Failed,
    AlreadyHave,
    AlreadyDownloading,
}

#[derive(Debug, Serialize)]
struct LinkResult {
    link: String,
    result: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_bytes: Option<u64>,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    video: Option<LookUpResult>,
    /// Where the user already has the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
}

impl LinkResult {
    fn not_added(link: &str, message: String) -> Self {
        Self {
            link: link.to_string(),
            result: Outcome::NotAdded,
            id: None,
            size_bytes: None,
            message,
            video: None,
            path: None,
        }
    }
}

/// One id for every link of one `download` call, so the user can allow them
/// together (spec MCP2b, 4.6).
pub(super) fn request_id() -> String {
    format!("{:016x}", fastrand::u64(..))
}

fn is_folder(link: &str) -> bool {
    let what = Url::parse(link).ok().and_then(|url| recognise(&url));
    matches!(what, Some(CloudLink::DriveFolder { .. }))
}

/// A Drive address or a Dropbox zip says nothing of its name until it starts.
fn cloud_name(url: &Url, check: &LinkCheck) -> Option<String> {
    recognise(url).and(check.name.clone())
}

/// What the user should know about a file: not scanned, or cannot resume.
fn file_notes(check: &LinkCheck) -> String {
    let resume = match (check.kind, check.resumable) {
        (LinkKind::File, Some(false)) => format!(" It {NO_RESUME}."),
        _ => String::new(),
    };
    format!("{resume}{}", scan_note(check.unscanned))
}

/// The video's row the quality word picks, and a note when it is not the one asked for.
fn picked(video: &LookUpResult, quality: &str) -> (Option<u64>, Option<String>) {
    let Ok(wanted) = parse_quality(quality) else {
        return (None, None);
    };
    let choices = VideoChoices {
        title: video.title.clone(),
        duration_secs: video.duration_secs,
        choices: video.choices.clone(),
        default: video.default,
    };
    let Some(row) = choices.choices.get(pick(&choices, wanted)) else {
        return (None, None);
    };
    let note = match wanted {
        Quality::Height(h) if row.height != Some(h) => Some(format!(
            "{h}p isn't offered, so {} was downloaded.",
            row.label
        )),
        _ => None,
    };
    (row.size_bytes, note)
}

/// The user has this file already: its path and size, no id (it may be theirs).
fn already_have(link: &str, found: Found) -> LinkResult {
    LinkResult {
        result: Outcome::AlreadyHave,
        size_bytes: found.size_bytes,
        message: answers::already_have_line(&found),
        path: Some(found.path),
        ..LinkResult::not_added(link, String::new())
    }
}

/// Every link `not_added`, for the same reason.
fn not_added_all(links: &[String], why: &str) -> CallToolResult {
    let results: Vec<LinkResult> = links
        .iter()
        .map(|link| LinkResult::not_added(link, why.to_string()))
        .collect();
    let text = results
        .iter()
        .map(|r| format!("{} → {}", r.link, r.message))
        .collect::<Vec<_>>()
        .join("\n");
    answer(text, json!({ "results": results }))
}

impl RustdmServer {
    /// "already downloading as dl_12 (45%)", the percent left out when rdmd can't say.
    async fn already_downloading(&self, link: &str, id: String) -> LinkResult {
        let now: Result<DownloadSummary, McpFailure> = self
            .link
            .call("download.status", Some(json!({ "id": id })))
            .await;
        let percent = now
            .ok()
            .and_then(|d| answers::view(&d).percent)
            .map(|p| format!(" ({p}%)"))
            .unwrap_or_default();
        LinkResult {
            result: Outcome::AlreadyDownloading,
            message: format!("already downloading as {id}{percent}"),
            id: Some(id),
            ..LinkResult::not_added(link, String::new())
        }
    }

    pub(super) async fn download_links(&self, p: DownloadParams) -> CallToolResult {
        if p.links.is_empty() || p.links.len() > MAX_LINKS {
            return failed(&McpFailure::Refused(format!(
                "Give 1 to {MAX_LINKS} links per call; send the rest in another call."
            )));
        }
        if let Some(Err(why)) = p.quality.as_deref().map(parse_quality) {
            return failed(&McpFailure::Refused(why));
        }
        let sha256 = match p.sha256.as_deref().map(normalize_hash) {
            None => None,
            Some(Some(hash)) => Some(hash),
            Some(None) => return failed(&McpFailure::Refused(SHA256_FORMAT.to_string())),
        };
        let start_at = match p
            .start_at
            .as_deref()
            .map(super::timing::read_time)
            .transpose()
        {
            Ok(at) => at,
            Err(why) => return failed(&McpFailure::Refused(why)),
        };
        let defaults: DownloadDefaults = match self.link.call("daemon.get_defaults", None).await {
            Ok(d) => d,
            Err(f) => return failed(&f),
        };
        let mut links: Vec<String> = Vec::new();
        for link in &p.links {
            if !links.contains(link) {
                links.push(link.clone());
            }
        }
        let folders = links.iter().filter(|link| is_folder(link)).count();
        let for_a_folder = p.all || p.files.is_some();
        if (folders > 0 && links.len() > 1) || (folders == 0 && for_a_folder) {
            return failed(&McpFailure::Refused(FOLDER_ALONE.to_string()));
        }
        if sha256.is_some() && (links.len() > 1 || folders > 0) {
            return not_added_all(&links, SHA256_ALONE);
        }
        if folders == 1 {
            return self
                .download_shared_folder(&links[0], &p, defaults.folder)
                .await;
        }
        // A folder Claude named is not looked at before the user's OK (it may be
        // a network share); only the download folder gets " (2)" for a taken name.
        let looked_at = p.folder.is_none();
        let base = p.folder.map(PathBuf::from).unwrap_or(defaults.folder);
        let folder = match (links.len(), p.subfolder.as_deref()) {
            (1, None) => base,
            (1, Some(name)) => base.join(folder_name(Some(name))),
            (_, name) if looked_at => batch_folder(&base, name, |path| path.exists()),
            (_, name) => base.join(folder_name(name)),
        };

        let request = request_id();
        let mut results = Vec::new();
        let with = AddWith {
            quality: p.quality.as_deref(),
            sha256: sha256.as_deref(),
            again: p.again,
            folder: &folder,
            request: &request,
            start_at,
        };
        for link in &links {
            let result = self.download_one(link, &with).await;
            match result {
                Err(McpFailure::Updated) => return failed(&McpFailure::Updated),
                Err(f @ McpFailure::NotStarted(_)) => return failed(&f),
                Err(f) => results.push(LinkResult {
                    result: Outcome::Failed,
                    ..LinkResult::not_added(link, answers::failure_text(&f))
                }),
                Ok(r) => results.push(r),
            }
        }
        let added = results.iter().any(|r| {
            matches!(
                r.result,
                Outcome::Started | Outcome::Queued | Outcome::Waiting
            )
        });
        let space = match added {
            true => {
                self.show_downloads().await;
                self.space_note(&folder).await
            }
            false => None,
        };
        let mut text = results
            .iter()
            .map(|r| format!("{} → {}", r.link, r.message))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(note) = &space {
            text.push_str(&format!("\n{note}"));
        }
        answer(
            text,
            json!({ "folder": folder, "results": results, "space_warning": space }),
        )
    }

    async fn download_shared_folder(
        &self,
        link: &str,
        p: &DownloadParams,
        download_folder: PathBuf,
    ) -> CallToolResult {
        let found: Result<LinkCheck, McpFailure> = self
            .link
            .call("link.check", Some(json!({ "url": link, "ai": true })))
            .await;
        let check = match found {
            Ok(check) => check,
            Err(f) => return failed(&f),
        };
        match check.folder.clone() {
            Some(listing) => {
                let base = p.folder.as_ref().map(PathBuf::from);
                let base = base.unwrap_or(download_folder);
                self.download_folder(link, listing, p, base).await
            }
            None => {
                let why = format!("not added: {}", check_text(&check));
                let result = LinkResult::not_added(link, why);
                answer(
                    format!("{link} → {}", result.message),
                    json!({ "results": [result] }),
                )
            }
        }
    }

    async fn download_one(&self, link: &str, with: &AddWith<'_>) -> Result<LinkResult, McpFailure> {
        let AddWith {
            quality,
            sha256,
            again,
            folder,
            request,
            start_at,
        } = *with;
        let url = match Url::parse(link) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => url,
            _ => {
                return Ok(LinkResult::not_added(
                    link,
                    "not added: only http and https links can be downloaded.".to_string(),
                ))
            }
        };
        let check: LinkCheck = self
            .link
            .call("link.check", Some(json!({ "url": link, "ai": true })))
            .await?;
        // Other kinds keep their own reason; a local file still waits for the OK.
        if sha256.is_some() && matches!(check.kind, LinkKind::Video | LinkKind::Folder) {
            return Ok(LinkResult::not_added(link, SHA256_ALONE.to_string()));
        }
        let (size, note) = match (check.kind, &check.video, quality) {
            (LinkKind::Video, Some(video), None) => {
                return Ok(LinkResult {
                    video: Some(video.clone()),
                    ..LinkResult::not_added(
                        link,
                        format!("not added yet: {} {ASK_QUALITY}", video_text(video)),
                    )
                });
            }
            (LinkKind::Video, Some(video), Some(q)) => picked(video, q),
            (LinkKind::File, _, _) => (check.size_bytes, None),
            // rdmd adds it waiting for the user's OK; nothing is opened before.
            (LinkKind::Local, _, _) => (None, None),
            _ => {
                return Ok(LinkResult::not_added(
                    link,
                    format!("not added: {}", check_text(&check)),
                ))
            }
        };
        let video = check.kind == LinkKind::Video;
        let added: Result<DownloadSummary, McpFailure> = self
            .link
            .call(
                "download.add",
                Some(json!(AddDownloadParams {
                    url: link.to_string(),
                    destination: Some(folder.to_path_buf()),
                    filename: cloud_name(&url, &check),
                    connections: None,
                    max_bytes_per_sec: None,
                    context: None,
                    quality: if video {
                        quality.map(str::to_string)
                    } else {
                        None
                    },
                    added_by: Some(AddedBy::Ai),
                    from_browser: None,
                    choice_id: None,
                    page: None,
                    sha256: sha256.map(str::to_string),
                    again,
                    ai_app: self.app_name(),
                    request: Some(request.to_string()),
                    size_hint: size,
                    start_at,
                    parts_page: None,
                })),
            )
            .await;
        let added = match added {
            Ok(added) => added,
            Err(McpFailure::AlreadyHave(found)) => return Ok(already_have(link, found)),
            Err(McpFailure::AlreadyDownloading { id }) => {
                return Ok(self.already_downloading(link, id).await)
            }
            Err(f) => return Err(f),
        };
        let size = added.total_bytes.or(size);
        let what = format!("{} · {} · {}", added.id, added.filename, size_text(size));
        let (result, mut message) = match added.status {
            DownloadStatus::Waiting => {
                let why = added
                    .wait_reason
                    .as_ref()
                    .map(wait_text)
                    .unwrap_or_default();
                (
                    Outcome::Waiting,
                    format!("waiting for the user's OK ({why}): {what}. {WAITING_HINT}"),
                )
            }
            DownloadStatus::Queued => match added.schedule.and_then(|s| s.start_at) {
                Some(at) => (
                    Outcome::Queued,
                    format!("starts {}: {what}", super::timing::time_words(at)),
                ),
                None => (Outcome::Queued, format!("queued: {what}")),
            },
            DownloadStatus::Failed => (
                Outcome::Failed,
                format!(
                    "failed: {what}: {}",
                    added.error_message.clone().unwrap_or_default()
                ),
            ),
            _ => (Outcome::Started, format!("started: {what}")),
        };
        if let Some(note) = note {
            message.push_str(&format!(" {note}"));
        }
        message.push_str(&file_notes(&check));
        Ok(LinkResult {
            link: link.to_string(),
            result,
            id: Some(added.id),
            size_bytes: size,
            message,
            video: None,
            path: None,
        })
    }
}

#[cfg(test)]
mod request_id_tests {
    use super::request_id;

    #[test]
    fn request_id_is_16_hex_characters() {
        let id = request_id();
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        assert_ne!(id, request_id());
    }
}
