//! Looking a video up for the browser before the click (spec 1f): the answer
//! is kept, nothing is added, and a download can start from it.

use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::DaemonCore;
use rustdm::engine::build_client;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, DownloadSummary, LinkCheckParams, LinkKind,
    LookUpParams, SetDefaultsParams, CODE_INVALID_PARAMS, CODE_LOOKUP_FAILED,
};
use rustdm::request_context::{ContextCookie, RequestContext};
use rustdm::testing::fake_releases::{publish_ytdlp, test_sources};
use rustdm::testing::video::{
    recorded_args, test_tool_program_scripted, video_page_json, write_script, youtube_like,
    PageSpec, ToolResponse, ToolScript, VideoWorld,
};
use rustdm::testing::{pattern_bytes, Route, TestServer};
use rustdm::tools::{FetchCtx, Freshness, Tool, ToolStore};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MEDIA: [&str; 3] = ["/media/136", "/media/137", "/media/140"];
const MASTER: &str = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=8000000,CODECS=\"avc1.64002a,mp4a.40.2\",RESOLUTION=1920x1080
1080/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS=\"avc1.640020,mp4a.40.2\",RESOLUTION=1280x720
720/index.m3u8
";

struct Setup {
    world: VideoWorld,
    pages: TestServer,
    _data: tempfile::TempDir,
    folder: tempfile::TempDir,
    core: DaemonCore,
}

fn html_page() -> Route {
    Route::ok("<html><body>a page</body></html>").with_header("Content-Type", "text/html")
}

async fn setup() -> Setup {
    let world = VideoWorld::new().await;
    let mut routes: Vec<(String, Route)> = ["/watch", "/watch1", "/watch2", "/watch.html"]
        .map(|path| (path.to_string(), html_page()))
        .to_vec();
    routes.extend(MEDIA.map(|path| (path.to_string(), Route::ok(pattern_bytes(4096)))));
    routes.push((
        "/m/master.m3u8".to_string(),
        Route::ok(MASTER).with_header("Content-Type", "application/vnd.apple.mpegurl"),
    ));
    let pages = TestServer::start_routes(routes).await;
    let data = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .with_tools(Arc::clone(&world.store));
    Setup {
        world,
        pages,
        _data: data,
        folder: tempfile::tempdir().unwrap(),
        core,
    }
}

fn page_answer(spec: &PageSpec) -> ToolResponse {
    ToolResponse {
        stdout: video_page_json(spec),
        ..ToolResponse::default()
    }
}

impl Setup {
    fn answer(&self, responses: Vec<ToolResponse>) {
        write_script(&self.world.ytdlp.exe, &ToolScript { responses });
    }

    fn url(&self, path: &str) -> String {
        self.pages.url().join(path).unwrap().to_string()
    }

    fn page(&self) -> PageSpec {
        youtube_like(&self.pages.url())
    }

    fn lookups(&self) -> usize {
        recorded_args(&self.world.ytdlp.exe).len()
    }

    fn ask(&self, path: &str) -> LookUpParams {
        LookUpParams {
            url: self.url(path),
            context: None,
        }
    }
}

#[tokio::test]
async fn a_look_up_answers_with_the_choices_and_adds_nothing() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page())]);
    let found = s.core.look_up_for_hover(s.ask("/watch")).await.unwrap();
    assert!(found.choices.len() > 1, "{:?}", found.choices);
    assert_eq!(found.choices[found.default].id, "1080-mp4");
    assert!(s.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_second_look_up_of_the_same_page_runs_no_tool() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page()), page_answer(&s.page())]);
    s.core.look_up_for_hover(s.ask("/watch")).await.unwrap();
    s.core.look_up_for_hover(s.ask("/watch")).await.unwrap();
    assert_eq!(s.lookups(), 1);
}

#[tokio::test]
async fn a_new_look_up_stops_the_one_running() {
    let s = setup().await;
    let slow = ToolResponse {
        sleep_ms: 20_000,
        ..page_answer(&s.page())
    };
    s.answer(vec![slow, page_answer(&s.page())]);
    let core = s.core.clone();
    let first_ask = s.ask("/watch1");
    let first = tokio::spawn(async move { core.look_up_for_hover(first_ask).await });
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.lookups() == 0 {
        assert!(Instant::now() < deadline, "the first lookup never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let second = s.core.look_up_for_hover(s.ask("/watch2")).await;
    assert!(second.is_ok(), "{second:?}");
    let first = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .expect("the first lookup was stopped")
        .unwrap();
    let error = first.unwrap_err();
    assert_eq!(error.code, CODE_LOOKUP_FAILED);
    assert_eq!(error.message, "cancelled");
}

#[tokio::test]
async fn a_look_up_never_fetches_tools() {
    let releases = TestServer::start_routes(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let store = ToolStore::with_sources(
        dir.path().join("tools"),
        build_client(),
        test_sources(&releases),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .with_tools(Arc::new(store));
    let ask = LookUpParams {
        url: "https://video.test/watch".to_string(),
        context: None,
    };
    let error = core.look_up_for_hover(ask).await.unwrap_err();
    assert_eq!(error.code, CODE_LOOKUP_FAILED);
    assert!(releases.requests().is_empty(), "{:?}", releases.requests());
}

#[tokio::test]
async fn a_caught_playlist_is_read_without_yt_dlp() {
    let s = setup().await;
    let found = s
        .core
        .look_up_for_hover(s.ask("/m/master.m3u8"))
        .await
        .unwrap();
    assert_eq!(found.choices.len(), 2, "{:?}", found.choices);
    assert_eq!(s.lookups(), 0);
}

fn browser_add(s: &Setup, path: &str, choice_id: Option<&str>) -> AddDownloadParams {
    AddDownloadParams {
        url: s.url(path),
        destination: Some(s.folder.path().to_path_buf()),
        filename: None,
        connections: Some(2),
        max_bytes_per_sec: None,
        context: None,
        quality: None,
        added_by: Some(AddedBy::Browser),
        choice_id: choice_id.map(str::to_string),
        page: Some(true),
        ..Default::default()
    }
}

async fn wait_for_choice(core: &DaemonCore, id: &str) -> DownloadSummary {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let summary = core.get_status(id).unwrap();
        let chosen = summary.video.as_ref().and_then(|v| v.chosen.clone());
        if chosen.is_some() || summary.status == DownloadStatus::Completed {
            return summary;
        }
        assert!(
            summary.status != DownloadStatus::Choosing && summary.status != DownloadStatus::Failed,
            "{id} is {:?} ({:?})",
            summary.status,
            summary.error_message
        );
        assert!(Instant::now() < deadline, "{id} never chose a quality");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn chosen_id(summary: &DownloadSummary) -> Option<String> {
    Some(summary.video.as_ref()?.chosen.as_ref()?.choice_id.clone())
}

#[tokio::test]
async fn an_add_with_a_saved_choice_starts_at_once() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page())]);
    s.core.look_up_for_hover(s.ask("/watch")).await.unwrap();
    let added = s
        .core
        .add_download(browser_add(&s, "/watch", Some("1080-mp4")))
        .unwrap();
    let summary = wait_for_choice(&s.core, &added.id).await;
    assert_eq!(chosen_id(&summary).as_deref(), Some("1080-mp4"));
    assert_eq!(s.lookups(), 1);
}

#[tokio::test]
async fn an_add_after_the_answer_expired_looks_up_and_keeps_the_choice() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page())]);
    let added = s
        .core
        .add_download(browser_add(&s, "/watch", Some("720-mp4")))
        .unwrap();
    let summary = wait_for_choice(&s.core, &added.id).await;
    assert_eq!(chosen_id(&summary).as_deref(), Some("720-mp4"));
    assert_eq!(s.lookups(), 1);
}

#[tokio::test]
async fn a_missing_choice_falls_back_to_the_default() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page())]);
    let added = s
        .core
        .add_download(browser_add(&s, "/watch", Some("9999-mp4")))
        .unwrap();
    let summary = wait_for_choice(&s.core, &added.id).await;
    assert_eq!(chosen_id(&summary).as_deref(), Some("1080-mp4"));
}

#[tokio::test]
async fn a_page_add_skips_the_link_check() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page())]);
    let added = s
        .core
        .add_download(browser_add(&s, "/watch.html", Some("1080-mp4")))
        .unwrap();
    let summary = wait_for_choice(&s.core, &added.id).await;
    assert_eq!(chosen_id(&summary).as_deref(), Some("1080-mp4"));
    let checked = s
        .pages
        .requests()
        .iter()
        .filter(|r| r.path == "/watch.html")
        .count();
    assert_eq!(checked, 0);
}

#[tokio::test]
async fn a_saved_answer_without_cookies_is_not_used_with_cookies() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page()), page_answer(&s.page())]);
    s.core.look_up_for_hover(s.ask("/watch")).await.unwrap();
    let params = AddDownloadParams {
        context: Some(cookie_context()),
        ..browser_add(&s, "/watch", Some("1080-mp4"))
    };
    let added = s.core.add_download(params).unwrap();
    wait_for_choice(&s.core, &added.id).await;
    assert_eq!(s.lookups(), 2);
}

#[tokio::test]
async fn a_choice_and_a_quality_together_are_refused() {
    let core = DaemonCore::new();
    let params = AddDownloadParams {
        url: "https://video.test/watch".to_string(),
        destination: Some(std::env::temp_dir()),
        filename: None,
        connections: None,
        max_bytes_per_sec: None,
        context: None,
        quality: Some("720p".to_string()),
        added_by: Some(AddedBy::Browser),
        choice_id: Some("720-mp4".to_string()),
        page: Some(true),
        ..Default::default()
    };
    let error = core.add_download(params).unwrap_err();
    assert_eq!(error.code, CODE_INVALID_PARAMS);
}

fn cookie_context() -> RequestContext {
    RequestContext {
        cookies: vec![ContextCookie {
            name: "sid".to_string(),
            value: "abc".to_string(),
            domain: "127.0.0.1".to_string(),
            path: "/".to_string(),
            secure: false,
            host_only: true,
            expires: None,
        }],
        referer: None,
        user_agent: None,
        title: None,
    }
}

#[tokio::test]
async fn a_hover_leaves_the_hourly_yt_dlp_update_to_the_download() {
    let s = setup().await;
    let extractor_error = || ToolResponse {
        stderr: "ERROR: [youtube] testVideo01: Unable to extract initial player response"
            .to_string(),
        exit_code: 1,
        ..ToolResponse::default()
    };
    s.answer(vec![extractor_error(), extractor_error()]);
    let newer = ToolScript {
        responses: vec![page_answer(&s.page())],
    };
    publish_ytdlp(
        &s.world.server,
        "2026.11.14",
        &test_tool_program_scripted("2026.11.14", &newer),
    );

    assert!(s.core.look_up_for_hover(s.ask("/watch")).await.is_err());
    let added = s
        .core
        .add_download(AddDownloadParams {
            added_by: None,
            choice_id: None,
            page: None,
            ..browser_add(&s, "/watch", None)
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let row = s.core.get_status(&added.id).unwrap();
        if row.status == DownloadStatus::Choosing {
            break;
        }
        assert!(
            row.status != DownloadStatus::Failed,
            "{:?}",
            row.error_message
        );
        assert!(Instant::now() < deadline, "{:?}", row.status);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let installed = s
        .world
        .store
        .ensure(Tool::YtDlp, Freshness::AsInstalled, FetchCtx::new())
        .await
        .unwrap();
    assert_eq!(installed.version, "2026.11.14");
}

/// Wait until yt-dlp has been started `count` times.
async fn wait_for_lookups(s: &Setup, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.lookups() < count {
        assert!(Instant::now() < deadline, "yt-dlp never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_second_look_up_while_the_first_runs_joins_it() {
    let s = setup().await;
    let slow = ToolResponse {
        sleep_ms: 1_500,
        ..page_answer(&s.page())
    };
    s.answer(vec![slow, page_answer(&s.page())]);
    let core = s.core.clone();
    let first_ask = s.ask("/watch");
    let first = tokio::spawn(async move { core.look_up_for_hover(first_ask).await });
    wait_for_lookups(&s, 1).await;

    let second = s.core.look_up_for_hover(s.ask("/watch")).await;

    assert!(second.is_ok(), "{second:?}");
    assert!(first.await.unwrap().is_ok());
    assert_eq!(s.lookups(), 1);
}

#[tokio::test]
async fn a_download_added_while_its_look_up_runs_waits_for_it() {
    let s = setup().await;
    let slow = ToolResponse {
        sleep_ms: 1_500,
        ..page_answer(&s.page())
    };
    s.answer(vec![slow, page_answer(&s.page())]);
    let core = s.core.clone();
    let ask = s.ask("/watch");
    let hover = tokio::spawn(async move { core.look_up_for_hover(ask).await });
    wait_for_lookups(&s, 1).await;

    let added = s
        .core
        .add_download(browser_add(&s, "/watch", Some("720-mp4")))
        .unwrap();
    let summary = wait_for_choice(&s.core, &added.id).await;

    assert_eq!(chosen_id(&summary).as_deref(), Some("720-mp4"));
    assert!(hover.await.unwrap().is_ok());
    assert_eq!(s.lookups(), 1);
}

#[tokio::test]
async fn a_yt_dlp_answer_is_not_used_for_a_link_that_turns_out_to_be_a_playlist() {
    let world = VideoWorld::new().await;
    let stream = Route::ok(MASTER).with_header("Content-Type", "application/vnd.apple.mpegurl");
    let pages = TestServer::start_routes(vec![("/stream".to_string(), stream)]).await;
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .with_tools(Arc::clone(&world.store));
    let link = pages.url().join("/stream").unwrap().to_string();
    write_script(
        &world.ytdlp.exe,
        &ToolScript {
            responses: vec![page_answer(&youtube_like(&pages.url()))],
        },
    );
    let hover = core
        .look_up_for_hover(LookUpParams {
            url: link.clone(),
            context: None,
        })
        .await
        .unwrap();

    // The download checks the link (no `page`), finds a playlist, and reads it.
    let added = core
        .add_download(AddDownloadParams {
            url: link,
            destination: Some(folder.path().to_path_buf()),
            filename: None,
            connections: Some(2),
            max_bytes_per_sec: None,
            context: None,
            quality: None,
            added_by: Some(AddedBy::Browser),
            choice_id: None,
            page: None,
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let choices = loop {
        let summary = core.get_status(&added.id).unwrap();
        if let Some(video) = summary.video.filter(|v| !v.choices.is_empty()) {
            break video.choices;
        }
        assert!(Instant::now() < deadline, "{:?}", summary.status);
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    let from_hover: Vec<_> = hover.choices.iter().map(|c| c.id.clone()).collect();
    let from_playlist: Vec<_> = choices.iter().map(|c| c.id.clone()).collect();
    assert_eq!(from_playlist.len(), 2, "{from_playlist:?}");
    assert_ne!(from_playlist, from_hover);
}

#[tokio::test]
async fn a_link_check_finds_the_video_and_an_ai_download_reuses_its_lookup() {
    let s = setup().await;
    s.answer(vec![page_answer(&s.page()), page_answer(&s.page())]);
    let core = s.core.clone().allowing_local_network();
    core.set_defaults(SetDefaultsParams {
        folder: Some(s.folder.path().to_path_buf()),
        ..SetDefaultsParams::default()
    })
    .unwrap();

    let check = core
        .check_link(LinkCheckParams {
            url: s.url("/watch"),
            ai: false,
        })
        .await
        .unwrap();
    assert_eq!(check.kind, LinkKind::Video);
    assert!(check.video.expect("the lookup").choices.len() > 1);
    assert!(core.list_downloads().is_empty(), "a check adds nothing");

    let add = AddDownloadParams {
        destination: None,
        quality: Some("720p".to_string()),
        added_by: Some(AddedBy::Ai),
        page: None,
        ..browser_add(&s, "/watch", None)
    };
    let added = core.add_download(add).unwrap();
    let chosen = wait_for_choice(&core, &added.id).await;
    let label = chosen.video.and_then(|v| v.chosen).map(|c| c.label);
    assert_eq!(label.as_deref(), Some("720p"));
    assert_eq!(s.lookups(), 1, "yt-dlp ran once");
}

#[tokio::test]
async fn a_link_check_of_a_playlist_lists_its_qualities() {
    let s = setup().await;
    let check = s
        .core
        .check_link(LinkCheckParams {
            url: s.url("/m/master.m3u8"),
            ai: false,
        })
        .await
        .unwrap();
    assert_eq!(check.kind, LinkKind::Video);
    assert_eq!(check.video.unwrap().choices.len(), 2);
}
