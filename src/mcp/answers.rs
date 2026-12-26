//! What `rdm mcp` says back to Claude: short plain lines, every download with
//! its size, and hints that tell Claude what to do next (spec MCP1, 5.3-5.4).

use super::link::McpFailure;
use crate::ipc::protocol::{
    ChecksumState, DownloadStatus, DownloadSummary, FolderListing, Found, LinkCheck, LinkKind,
    LookUpResult, ScanState, UnpackState, WaitReason,
};
use crate::tui::format::{format_bytes, format_eta, format_speed, format_speed_cap};
use serde::Serialize;
use std::path::PathBuf;

pub const UPDATED: &str =
    "rustdm was updated. Ask the user to restart it: `rdm daemon stop`, and it starts again by itself.";
pub const SIGN_IN_HINT: &str = "This link needs a sign-in, and downloads you add never use the user's browser sign-in. Ask the user to paste a direct download link, or to start the download from the browser, where the rustdm extension catches it.";
pub const PAGE_HINT: &str = "This is a web page, not a file. Call find_files to list the files it links to, or ask the user for the direct link.";
pub const UNSCANNED: &str = "Google hasn't scanned it for viruses.";
pub const NO_RESUME: &str = "can't resume if it stops";
/// The most files of a folder an answer names.
pub const MAX_LINES: usize = 100;
pub const ASK_QUALITY: &str = "Ask the user which quality.";
pub const WAITING_HINT: &str =
    "Tell the user and ask whether to start it; if they agree, call allow_download.";
pub const SIZE_UNKNOWN: &str = "size not known yet";

/// "5.8 GiB", or "size not known yet".
pub fn size_text(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| SIZE_UNKNOWN.to_string(), format_bytes)
}

pub fn failure_text(failure: &McpFailure) -> String {
    match failure {
        McpFailure::Updated => UPDATED.to_string(),
        McpFailure::NotStarted(why) => format!(
            "rustdm's background service doesn't answer ({why}). If it stays like this, ask the user to run `rdm daemon start`."
        ),
        McpFailure::NotFound => "not found".to_string(),
        McpFailure::Refused(why) => why.clone(),
        McpFailure::AlreadyHave(found) => already_have_line(found),
        McpFailure::AlreadyDownloading { id } => format!("already downloading as {id}"),
    }
}

/// "already downloaded: C:\\Users\\me\\Downloads\\x.zip · 54.0 MiB (720p)".
pub fn already_have_line(found: &Found) -> String {
    let quality = found
        .quality
        .as_deref()
        .map(|q| format!(" ({q})"))
        .unwrap_or_default();
    format!(
        "already downloaded: {} · {}{quality}",
        found.path.display(),
        size_text(found.size_bytes)
    )
}

pub fn wait_text(reason: &WaitReason) -> String {
    match reason {
        WaitReason::OutsideFolder { folder } => {
            format!("outside the download folder: {}", folder.display())
        }
        WaitReason::LocalNetwork { host } => format!("on the local network: {host}"),
        WaitReason::AskMe => "the user asked to approve every AI download".to_string(),
        WaitReason::NewLink { host } => {
            format!("the user asked to approve every new link: {host}")
        }
        WaitReason::ChooseFolder => "the user is picking where to save it".to_string(),
    }
}

/// One download as Claude sees it.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadView {
    pub id: String,
    pub name: String,
    pub state: DownloadStatus,
    /// Missing while the server has not said.
    pub size_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub percent: Option<u8>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    /// The folder, or the file once it is known.
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// The check against the SHA-256 the download came with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<ChecksumState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpack: Option<UnpackState>,
    /// rustdm unpacks it by itself once it (and the rest of its set) is finished.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unpack_when_done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virus_scan: Option<ScanState>,
    /// Set start and pause times and a speed cap that ends, in unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<crate::ipc::protocol::Schedule>,
}

pub fn view(d: &DownloadSummary) -> DownloadView {
    DownloadView {
        id: d.id.clone(),
        name: d.filename.clone(),
        state: d.status,
        size_bytes: d.total_bytes,
        downloaded_bytes: d.downloaded_bytes,
        percent: percent(d),
        speed_bps: d.speed_bps,
        eta_secs: d.eta_secs,
        path: d.destination.clone(),
        error: d.error_message.clone(),
        waiting_for: d.wait_reason.as_ref().map(wait_text),
        checksum: d.checksum,
        unpack: d.unpack.clone(),
        unpack_when_done: d.unpack_when_done,
        virus_scan: d.scan.clone(),
        schedule: d.schedule,
    }
}

/// One of the user's own downloads: never its link, folder or error.
#[derive(Debug, Clone, Serialize)]
pub struct UsersView {
    pub id: String,
    pub name: String,
    pub state: DownloadStatus,
    pub size_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub speed_bps: u64,
    /// The speed cap it has; 0 means none.
    pub max_bytes_per_sec: u64,
}

pub fn users_view(d: &DownloadSummary) -> UsersView {
    UsersView {
        id: d.id.clone(),
        name: d.filename.clone(),
        state: d.status,
        size_bytes: d.total_bytes,
        percent: percent(d),
        speed_bps: d.speed_bps,
        max_bytes_per_sec: d.max_bytes_per_sec,
    }
}

/// "dl_4 · game.iso · 42% of 5.8 GiB · 12.0 MiB/s · capped at 500.0 KiB/s".
pub fn users_line(d: &DownloadSummary) -> String {
    let size = size_text(d.total_bytes);
    let mut parts = vec![d.id.clone(), d.filename.clone()];
    parts.push(match percent(d) {
        Some(p) => format!("{p}% of {size}"),
        None => size,
    });
    if d.speed_bps > 0 {
        parts.push(format_speed(d.speed_bps));
    }
    parts.push(match d.max_bytes_per_sec {
        0 => "no speed cap".to_string(),
        bps => format!("capped at {}", format_speed_cap(bps)),
    });
    parts.join(" · ")
}

fn percent(d: &DownloadSummary) -> Option<u8> {
    let total = d.total_bytes.filter(|t| *t > 0)?;
    Some((d.downloaded_bytes.min(total) * 100 / total) as u8)
}

/// "dl_3 · ubuntu.iso · active · 42% of 5.8 GiB · 12.0 MiB/s · 3m left".
pub fn status_line(d: &DownloadSummary) -> String {
    let mut parts = vec![d.id.clone(), d.filename.clone()];
    match d.status {
        DownloadStatus::Active if d.checksum == Some(ChecksumState::Checking) => {
            parts.push("checking the file…".to_string());
            parts.push(size_text(d.total_bytes));
        }
        DownloadStatus::Active => {
            parts.push("active".to_string());
            parts.push(match (percent(d), d.downloaded_bytes) {
                (Some(p), _) => format!("{p}% of {}", size_text(d.total_bytes)),
                (None, 0) => format!("starting, {SIZE_UNKNOWN}"),
                (None, done) => format!("{} so far, {SIZE_UNKNOWN}", format_bytes(done)),
            });
            if d.speed_bps > 0 {
                parts.push(format_speed(d.speed_bps));
            }
            if d.eta_secs.is_some() {
                parts.push(format!("{} left", format_eta(d.eta_secs)));
            }
        }
        DownloadStatus::Waiting => {
            let why = d.wait_reason.as_ref().map(wait_text).unwrap_or_default();
            parts.push(format!("waiting for the user's OK ({why})"));
            parts.push(size_text(d.total_bytes));
        }
        DownloadStatus::Completed => {
            parts.push("completed".to_string());
            parts.push(size_text(d.total_bytes));
            parts.push(format!("saved as {}", d.destination.display()));
            if d.checksum == Some(ChecksumState::Verified) {
                parts.push("verified (SHA-256 matches)".to_string());
            }
            parts.extend(d.unpack.as_ref().map(unpack_text));
            parts.extend(d.scan.as_ref().map(scan_text));
        }
        DownloadStatus::Failed => {
            let why = d.error_message.clone().unwrap_or_default();
            parts.push(format!("failed: {why}"));
        }
        other => {
            parts.push(
                serde_json::to_value(other)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default(),
            );
            parts.push(size_text(d.total_bytes));
            if let Some(why) = &d.error_message {
                parts.push(why.clone());
            }
        }
    }
    if d.unpack_when_done {
        let when = match d.status {
            DownloadStatus::Completed => "every part is here",
            _ => "it is finished",
        };
        parts.push(format!("rustdm unpacks it by itself once {when}"));
    }
    if d.status != DownloadStatus::Completed {
        parts.extend(super::timing::schedule_words(d));
    }
    parts.join(" · ")
}

/// How unpacking went, and what to do next when it needs something.
pub fn unpack_text(state: &UnpackState) -> String {
    match state {
        UnpackState::Running { percent: Some(p) } => format!("unpacking ({p}%)"),
        UnpackState::Running { percent: None } => "unpacking…".to_string(),
        UnpackState::Done { folder, files } => format!(
            "unpacked: {} in {}",
            count_text(*files as usize, "file"),
            folder.display()
        ),
        UnpackState::NeedsPassword => {
            "unpacking needs a password: ask the user for it, then call unpack with it".to_string()
        }
        UnpackState::Needs7Zip => format!(
            "unpacking .7z, .rar and parts needs 7-Zip: ask the user to install it from {}, then call unpack again",
            crate::unpack::seven::SEVEN_ZIP_FROM
        ),
        UnpackState::Failed { error } => format!("unpack failed: {error}"),
    }
}

/// How the virus scan went; a threat is said so it can't be missed.
pub fn scan_text(state: &ScanState) -> String {
    match state {
        ScanState::Running => "scanning for viruses…".to_string(),
        ScanState::Clean { scanner } => format!("virus scan: nothing found ({scanner})"),
        ScanState::Threats { scanner, names } => format!(
            "VIRUS SCAN FOUND {} ({scanner}): tell the user, and don't suggest opening it",
            names.join(", ")
        ),
        ScanState::NoScanner { hint } => format!("no virus scan: {hint}"),
        ScanState::Failed { error } => format!("virus scan failed: {error}"),
    }
}

/// "42 min", "1 h 5 min", "45 s".
fn duration_text(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// "A video: "Talk" (42 min). Qualities: 1080p MP4 (850.0 MiB) · Audio only M4A (40.0 MiB)."
pub fn video_text(video: &LookUpResult) -> String {
    let length = video
        .duration_secs
        .map(|s| format!(" ({})", duration_text(s)))
        .unwrap_or_default();
    let qualities: Vec<String> = video
        .choices
        .iter()
        .map(|c| {
            format!(
                "{} {} ({})",
                c.label,
                c.container.ext().to_uppercase(),
                size_text(c.size_bytes)
            )
        })
        .collect();
    format!(
        "A video: \"{}\"{length}. Qualities: {}.",
        video.title,
        qualities.join(" · ")
    )
}

pub fn check_text(check: &LinkCheck) -> String {
    if let Some(hint) = &check.hint {
        return hint.clone();
    }
    match check.kind {
        LinkKind::File => {
            let name = check.name.clone().unwrap_or_default();
            let resume = match check.resumable {
                Some(true) => ", can resume".to_string(),
                Some(false) => format!(", {NO_RESUME}"),
                None => String::new(),
            };
            let size = size_text(check.size_bytes);
            format!("A file: {name}, {size}{resume}.{}", scan_note(check.unscanned))
        }
        LinkKind::Folder => check.folder.as_ref().map(folder_text).unwrap_or_default(),
        LinkKind::Video => match &check.video {
            Some(video) => format!("{} {ASK_QUALITY}", video_text(video)),
            None => ASK_QUALITY.to_string(),
        },
        LinkKind::Page => PAGE_HINT.to_string(),
        LinkKind::Local => format!(
            "This link is on the user's own network ({}). rustdm doesn't open it until the user says OK: download it and it will wait for their OK.",
            check.name.clone().unwrap_or_default()
        ),
        LinkKind::Unreachable => match check.http_status {
            Some(401 | 403) => SIGN_IN_HINT.to_string(),
            _ => format!(
                "rustdm can't reach this link ({}). A link from a search result may be old: call find_files on the site's own page for the current one, or ask the user for a direct download link.",
                check.error.clone().unwrap_or_default()
            ),
        },
    }
}

/// " Google hasn't scanned it for viruses.", or nothing.
pub fn scan_note(unscanned: bool) -> String {
    if unscanned {
        format!(" {UNSCANNED}")
    } else {
        String::new()
    }
}

/// "1 file", "3 files".
pub fn count_text(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// "120 files in 3 subfolders".
pub fn folder_size_text(listing: &FolderListing) -> String {
    let files = count_text(listing.files.len(), "file");
    match listing.folders {
        0 => files,
        n => format!("{files} in {}", count_text(n, "subfolder")),
    }
}

/// The folder's name and size, its files, and what is left out.
pub fn folder_text(listing: &FolderListing) -> String {
    let mut lines = vec![format!(
        "A folder: {}, {}.",
        listing.name,
        folder_size_text(listing)
    )];
    lines.extend(at_most(
        listing.files.iter().map(|f| f.path.clone()).collect(),
    ));
    lines.extend(skipped_line(listing));
    lines.join("\n")
}

/// The first `MAX_LINES` of `lines`, then "… and N more".
pub fn at_most(lines: Vec<String>) -> Vec<String> {
    let more = lines.len().saturating_sub(MAX_LINES);
    let mut shown: Vec<String> = lines.into_iter().take(MAX_LINES).collect();
    if more > 0 {
        shown.push(format!("… and {more} more"));
    }
    shown
}

pub fn skipped_line(listing: &FolderListing) -> Option<String> {
    if listing.skipped.is_empty() {
        return None;
    }
    Some(format!(
        "Skipped (not files rustdm can download): {}",
        at_most(listing.skipped.clone()).join(", ")
    ))
}

#[cfg(test)]
mod duplicate_tests {
    use super::*;

    fn found(quality: Option<&str>) -> Found {
        Found {
            id: "dl_4".to_string(),
            path: PathBuf::from("/dl/talk.mp4"),
            size_bytes: Some(2048),
            quality: quality.map(str::to_string),
        }
    }

    #[test]
    fn a_video_already_there_names_its_quality() {
        assert_eq!(
            already_have_line(&found(Some("720p"))),
            "already downloaded: /dl/talk.mp4 · 2.0 KiB (720p)"
        );
    }

    #[test]
    fn a_file_already_there_has_no_quality() {
        assert_eq!(
            already_have_line(&found(None)),
            "already downloaded: /dl/talk.mp4 · 2.0 KiB"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_me_and_a_new_link_tell_the_ai_why_they_wait() {
        assert_eq!(
            wait_text(&WaitReason::AskMe),
            "the user asked to approve every AI download"
        );
        assert_eq!(
            wait_text(&WaitReason::NewLink {
                host: "m.example".to_string()
            }),
            "the user asked to approve every new link: m.example"
        );
    }
}

#[cfg(test)]
mod after_tests {
    use super::*;

    #[test]
    fn what_to_do_next_is_said_for_each_unpack_and_scan_result() {
        assert!(unpack_text(&UnpackState::NeedsPassword).contains("ask the user"));
        assert!(unpack_text(&UnpackState::Needs7Zip).contains(crate::unpack::seven::SEVEN_ZIP_FROM));
        assert_eq!(
            unpack_text(&UnpackState::Running { percent: Some(42) }),
            "unpacking (42%)"
        );
        let found = scan_text(&ScanState::Threats {
            scanner: "Microsoft Defender".into(),
            names: vec!["Virus:DOS/EICAR_Test_File".into()],
        });
        assert!(
            found.starts_with("VIRUS SCAN FOUND Virus:DOS/EICAR_Test_File"),
            "{found}"
        );
        assert!(found.contains("tell the user"), "{found}");
    }
}
