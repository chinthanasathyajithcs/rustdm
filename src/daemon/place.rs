//! Where a new download goes (phase 3): a browser download that waits for the
//! user to pick its folder, `download.place` that starts it there, and the
//! folder for each file type when "Sort by file type" is on.

use super::core::{check_download_folder, check_file_name, validate_speed, DaemonCore};
use super::defaults;
use super::task::TaskRecord;
use crate::engine::MAX_CONNECTIONS;
use crate::file_type::FileType;
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadDefaults, DownloadStatus, DownloadSummary, PlaceParams,
    RpcError, WaitReason,
};
use crate::video::{parse_quality, Quality};
use std::path::{Path, PathBuf};

/// The type of the file a client asks for, from its name or the link's last
/// part. A video page has no ending to go by, only the quality.
pub fn type_of(params: &AddDownloadParams) -> FileType {
    if is_video(params) {
        if params.quality.as_deref().map(parse_quality) == Some(Ok(Quality::Audio)) {
            return FileType::Music;
        }
        return FileType::of_choice(params.choice_id.as_deref().unwrap_or_default());
    }
    let from_link = || {
        let link = url::Url::parse(&params.url).ok()?;
        link.path_segments()?.next_back().map(str::to_string)
    };
    let name = params.filename.clone().or_else(from_link);
    FileType::of_name(&name.unwrap_or_default())
}

/// The folder a new download goes into: the one it asks for, else the one the
/// user had remembered for its type (for a browser's download only), else the
/// usual one.
pub fn folder_for(params: &AddDownloadParams, defaults: &DownloadDefaults) -> PathBuf {
    if let Some(asked) = &params.destination {
        return asked.clone();
    }
    let kind = type_of(params);
    match params.added_by {
        Some(AddedBy::Browser) => defaults.offered_folder(kind),
        _ => defaults.usual_folder(kind),
    }
}

/// The browser sends a video with a page title, a picked quality, or a stream
/// link.
fn is_video(params: &AddDownloadParams) -> bool {
    params.choice_id.is_some()
        || params.quality.is_some()
        || params.page == Some(true)
        || params.context.as_ref().is_some_and(|c| c.title.is_some())
        || is_stream_link(&params.url)
}

/// A plain file from the browser waits for the user to pick its folder when
/// "Ask where to save" is on. A video goes on to its quality list.
pub fn browser_wait(params: &AddDownloadParams, defaults: &DownloadDefaults) -> Option<WaitReason> {
    let plain_file = !is_video(params) && params.destination.is_none();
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
        let kind = {
            let mut task = task_lock.lock().unwrap();
            if !waits_for_folder(&task) {
                return Err(RpcError::invalid_params(format!(
                    "{} is not waiting for a folder",
                    p.id
                )));
            }
            task.directory = p.folder.clone();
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
            FileType::of_name(&task.filename)
        };
        if p.remember {
            self.remember_folder(kind, &p.folder);
        }
        self.persist();
        self.schedule();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }

    /// Remember `folder` for files of type `kind`, and offer it for those that
    /// already wait for their folder. The caller saves the state.
    pub(super) fn remember_folder(&self, kind: FileType, folder: &Path) {
        let mut state = self.state.lock().unwrap();
        state.defaults = defaults::remembering(&state.defaults, kind, folder);
        for task in state.in_order() {
            let mut task = task.lock().unwrap();
            if waits_for_folder(&task) && FileType::of_name(&task.filename) == kind {
                task.directory = folder.to_path_buf();
            }
        }
    }
}

fn waits_for_folder(task: &TaskRecord) -> bool {
    task.status == DownloadStatus::Waiting && task.wait_reason == Some(WaitReason::ChooseFolder)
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
            remembered: Default::default(),
        }
    }

    fn add(url: &str) -> AddDownloadParams {
        AddDownloadParams {
            url: url.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn the_type_comes_from_the_name_or_the_link() {
        let named = |name: &str, url: &str| {
            type_of(&AddDownloadParams {
                filename: Some(name.into()),
                ..add(url)
            })
        };
        assert_eq!(type_of(&add("https://x.org/a/movie.MKV")), FileType::Video);
        assert_eq!(
            type_of(&add("https://x.org/setup.exe?v=2")),
            FileType::Program
        );
        assert_eq!(type_of(&add("https://x.org/page")), FileType::Other);
        assert_eq!(named("song.mp3", "https://x.org/get?id=1"), FileType::Music);
        assert_eq!(named("notes.xyz", "https://x.org/a.zip"), FileType::Other);
    }

    #[test]
    fn a_video_page_is_a_video_and_its_sound_alone_is_music() {
        let page = add("https://video.example/watch?v=1");
        let choice = |id: &str| AddDownloadParams {
            choice_id: Some(id.into()),
            ..page.clone()
        };
        assert_eq!(type_of(&choice("1080p-mp4")), FileType::Video);
        assert_eq!(type_of(&choice("audio-webm")), FileType::Music);
        let quality = |text: &str| AddDownloadParams {
            quality: Some(text.into()),
            ..page.clone()
        };
        assert_eq!(type_of(&quality("best")), FileType::Video);
        assert_eq!(type_of(&quality("audio")), FileType::Music);
    }

    #[test]
    fn a_remembered_folder_is_for_the_browsers_downloads_of_that_type() {
        let pics = tempfile::tempdir().unwrap();
        let gone = pics.path().join("unplugged");
        let remembering = DownloadDefaults {
            remembered: [
                (FileType::Image, pics.path().to_path_buf()),
                (FileType::Program, gone),
            ]
            .into(),
            ..defaults(false, true)
        };
        let from = |by: Option<AddedBy>, url: &str| AddDownloadParams {
            added_by: by,
            ..add(url)
        };
        let browser = |url: &str| folder_for(&from(Some(AddedBy::Browser), url), &remembering);
        assert_eq!(browser("https://x.org/a.jpg"), pics.path());
        assert_eq!(browser("https://x.org/a.png"), pics.path());
        assert_eq!(browser("https://x.org/a.zip"), PathBuf::from("/dl"));
        assert_eq!(
            browser("https://x.org/setup.exe"),
            PathBuf::from("/dl"),
            "a folder that is gone is not offered"
        );
        let ai = from(Some(AddedBy::Ai), "https://x.org/a.jpg");
        assert_eq!(folder_for(&ai, &remembering), PathBuf::from("/dl"));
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
