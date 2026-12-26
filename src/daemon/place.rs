//! Where a new download goes (phase 3): a browser download that waits for the
//! user to pick its folder, `download.place` that starts it there, and the
//! folder for each file type when "Sort by file type" is on.

use super::core::{check_download_folder, check_file_name, validate_speed, DaemonCore};
use crate::engine::MAX_CONNECTIONS;
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadDefaults, DownloadStatus, DownloadSummary, PlaceParams,
    RpcError, WaitReason,
};
use std::path::{Path, PathBuf};

/// The type folders, each with the endings of the files that go in it.
const TYPE_FOLDERS: [(&str, &[&str]); 5] = [
    (
        "Video",
        &[
            "mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv", "flv", "ts",
        ],
    ),
    (
        "Music",
        &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma"],
    ),
    (
        "Documents",
        &[
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "epub", "odt", "ods", "csv",
            "rtf",
        ],
    ),
    (
        "Compressed",
        &["zip", "rar", "7z", "tar", "gz", "xz", "bz2", "zst", "tgz"],
    ),
    (
        "Programs",
        &[
            "exe", "msi", "msix", "appx", "apk", "dmg", "deb", "rpm", "iso", "img",
        ],
    ),
];

/// The type folder for a file name or a link's last part, if its ending is
/// one rustdm sorts.
pub fn type_folder(filename: Option<&str>, url: &str) -> Option<&'static str> {
    let from_link = url::Url::parse(url)
        .ok()
        .and_then(|u| u.path_segments()?.next_back().map(str::to_string));
    let name = filename.map(str::to_string).or(from_link)?;
    let ending = Path::new(&name).extension()?.to_str()?.to_ascii_lowercase();
    TYPE_FOLDERS
        .iter()
        .find(|(_, endings)| endings.contains(&ending.as_str()))
        .map(|(folder, _)| *folder)
}

/// The folder a new download goes into: the one it asks for, else the
/// download folder, inside its type folder when sorting is on.
pub fn folder_for(params: &AddDownloadParams, defaults: &DownloadDefaults) -> PathBuf {
    if let Some(asked) = &params.destination {
        return asked.clone();
    }
    match type_folder(params.filename.as_deref(), &params.url) {
        Some(kind) if defaults.sort_by_type => defaults.folder.join(kind),
        _ => defaults.folder.clone(),
    }
}

/// A plain file from the browser waits for the user to pick its folder when
/// "Ask where to save" is on. A video goes on to its quality list: the
/// browser sends one with a page title, a picked quality, or a stream link.
pub fn browser_wait(params: &AddDownloadParams, defaults: &DownloadDefaults) -> Option<WaitReason> {
    let video = params.choice_id.is_some()
        || params.quality.is_some()
        || params.page == Some(true)
        || params.context.as_ref().is_some_and(|c| c.title.is_some())
        || is_stream_link(&params.url);
    let plain_file = !video && params.destination.is_none();
    (params.added_by == Some(AddedBy::Browser) && defaults.ask_where_to_save && plain_file)
        .then_some(WaitReason::ChooseFolder)
}

/// An HLS or DASH playlist, which turns into a video with qualities to pick.
fn is_stream_link(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd")
}

impl DaemonCore {
    /// `download.place`: start a download that waits for its folder, in the
    /// folder and with the name, connections and speed cap the user picked.
    pub fn place_download(&self, p: PlaceParams) -> Result<DownloadSummary, RpcError> {
        if let Some(name) = &p.filename {
            check_file_name(name)?;
        }
        if let Some(bps) = p.max_bytes_per_sec {
            validate_speed(bps)?;
        }
        // It touches the disk, so before any lock.
        check_download_folder(&p.folder)?;
        let task_lock = self.get_task(&p.id)?;
        {
            let mut task = task_lock.lock().unwrap();
            let waits_for_folder = task.status == DownloadStatus::Waiting
                && task.wait_reason == Some(WaitReason::ChooseFolder);
            if !waits_for_folder {
                return Err(RpcError::invalid_params(format!(
                    "{} is not waiting for a folder",
                    p.id
                )));
            }
            task.directory = p.folder;
            if let Some(name) = p.filename {
                task.requested_name = Some(name.clone());
                task.filename = name;
            }
            if let Some(n) = p.connections {
                task.connections = (n as u32).clamp(1, MAX_CONNECTIONS);
            }
            if let Some(bps) = p.max_bytes_per_sec {
                task.speed_limiter.set_bytes_per_sec(bps);
            }
            task.wait_reason = None;
            task.requeue();
        }
        self.persist();
        self.schedule();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults(sort: bool, ask: bool) -> DownloadDefaults {
        DownloadDefaults {
            folder: PathBuf::from("/dl"),
            connections: 8,
            max_bytes_per_sec: 0,
            show_claude_downloads: true,
            ask_before_ai_downloads: false,
            ai_slows_any_download: true,
            keep_awake: true,
            unpack_finished: false,
            ask_where_to_save: ask,
            sort_by_type: sort,
        }
    }

    fn add(url: &str) -> AddDownloadParams {
        AddDownloadParams {
            url: url.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn files_sort_by_their_ending_from_the_name_or_the_link() {
        assert_eq!(
            type_folder(None, "https://x.org/a/movie.MKV"),
            Some("Video")
        );
        assert_eq!(
            type_folder(Some("song.mp3"), "https://x.org/get?id=1"),
            Some("Music")
        );
        assert_eq!(
            type_folder(None, "https://x.org/setup.exe?v=2"),
            Some("Programs")
        );
        assert_eq!(type_folder(None, "https://x.org/page"), None);
        assert_eq!(type_folder(Some("notes.xyz"), "https://x.org/a.zip"), None);
    }

    #[test]
    fn sorting_puts_a_file_in_its_type_folder_unless_a_folder_was_asked() {
        let on = defaults(true, true);
        assert_eq!(
            folder_for(&add("https://x.org/a.zip"), &on),
            PathBuf::from("/dl/Compressed")
        );
        assert_eq!(
            folder_for(&add("https://x.org/a"), &on),
            PathBuf::from("/dl")
        );
        let asked = AddDownloadParams {
            destination: Some(PathBuf::from("/mine")),
            ..add("https://x.org/a.zip")
        };
        assert_eq!(folder_for(&asked, &on), PathBuf::from("/mine"));
        let off = defaults(false, true);
        assert_eq!(
            folder_for(&add("https://x.org/a.zip"), &off),
            PathBuf::from("/dl")
        );
    }

    #[test]
    fn only_a_plain_browser_file_waits_for_its_folder() {
        let ask = defaults(false, true);
        let browser = AddDownloadParams {
            added_by: Some(AddedBy::Browser),
            ..add("https://x.org/a.zip")
        };
        assert_eq!(browser_wait(&browser, &ask), Some(WaitReason::ChooseFolder));
        assert_eq!(
            browser_wait(&browser, &defaults(false, false)),
            None,
            "setting off"
        );
        assert_eq!(
            browser_wait(&add("https://x.org/a.zip"), &ask),
            None,
            "not the browser"
        );
        let video = AddDownloadParams {
            choice_id: Some("c1".into()),
            ..browser.clone()
        };
        assert_eq!(browser_wait(&video, &ask), None, "a picked video");
        let page = AddDownloadParams {
            page: Some(true),
            ..browser
        };
        assert_eq!(browser_wait(&page, &ask), None, "a video page");
        let stream = AddDownloadParams {
            added_by: Some(AddedBy::Browser),
            ..add("https://x.org/v/master.M3U8?t=1")
        };
        assert_eq!(browser_wait(&stream, &ask), None, "a stream playlist");
        let titled = AddDownloadParams {
            added_by: Some(AddedBy::Browser),
            context: Some(crate::request_context::RequestContext {
                title: Some("A film".into()),
                ..Default::default()
            }),
            ..add("https://x.org/v.mp4")
        };
        assert_eq!(browser_wait(&titled, &ask), None, "a video the card sent");
    }
}
