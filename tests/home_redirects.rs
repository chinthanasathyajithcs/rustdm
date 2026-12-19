//! A public link must not lead an AI app to this computer or the home
//! network through a redirect. `files.example` is made to resolve to the
//! local test server, so it plays a public site.

use rustdm::daemon::DaemonCore;
use rustdm::engine::{client_builder, Timeouts};
use rustdm::error::Error;
use rustdm::find::find_files;
use rustdm::home_network::stay_public;
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, DownloadStatus, LinkCheckParams, LinkKind, SetDefaultsParams,
};
use rustdm::probe::probe;
use rustdm::testing::{pattern_bytes, Route, TestServer};
use std::time::Duration;
use url::Url;

const PAGE: &str = r#"<a href="/out.zip">out.zip</a> <a href="/in.zip">in.zip</a>"#;

struct Site {
    server: TestServer,
    /// The same server under its public name.
    public: Url,
}

impl Site {
    async fn start() -> Self {
        let html = |body: &str| {
            Route::ok(body.as_bytes().to_vec()).with_header("Content-Type", "text/html")
        };
        let server = TestServer::start_routes(vec![
            ("/secret.zip".to_string(), Route::ok(pattern_bytes(50))),
            ("/real.zip".to_string(), Route::ok(pattern_bytes(60))),
            ("/page".to_string(), html(PAGE)),
        ])
        .await;
        let mut public = server.url();
        public.set_host(Some("files.example")).unwrap();
        let to = |target: Url| Route::status(302).with_header("Location", target.as_str());
        server.set_route("/in.zip", to(server.url().join("/secret.zip").unwrap()));
        server.set_route("/home-page", to(server.url().join("/page").unwrap()));
        server.set_route("/out.zip", to(public.join("/real.zip").unwrap()));
        Self { server, public }
    }

    fn link(&self, path: &str) -> Url {
        self.public.join(path).unwrap()
    }

    fn builder(&self) -> reqwest::ClientBuilder {
        let address = ([127, 0, 0, 1], self.public.port().unwrap()).into();
        client_builder(Timeouts::default()).resolve("files.example", address)
    }

    fn guarded(&self) -> reqwest::Client {
        stay_public(self.builder()).build().unwrap()
    }

    fn secret_was_asked_for(&self) -> bool {
        self.server
            .requests()
            .iter()
            .any(|r| r.path == "/secret.zip")
    }
}

#[tokio::test]
async fn a_redirect_home_is_refused_at_once_and_never_followed() {
    let site = Site::start().await;
    let started = std::time::Instant::now();
    let refused = probe(&site.guarded(), &site.link("/in.zip")).await;
    assert!(
        matches!(&refused, Err(Error::HomeRedirect { host }) if host == "127.0.0.1"),
        "{refused:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(1), "no retries");
    assert!(!site.secret_was_asked_for());
}

#[tokio::test]
async fn other_redirects_are_followed() {
    let site = Site::start().await;
    let found = probe(&site.guarded(), &site.link("/out.zip"))
        .await
        .unwrap();
    assert_eq!(found.total, Some(60));
    // The user allowed a link at home: where it leads there is fine.
    let home = site.server.url().join("/in.zip").unwrap();
    let found = probe(&site.guarded(), &home).await.unwrap();
    assert_eq!(found.total, Some(50));
}

#[tokio::test]
async fn links_on_a_page_that_lead_home_are_counted_not_listed() {
    let site = Site::start().await;
    let found = find_files(&site.guarded(), &site.link("/page"))
        .await
        .unwrap();
    let names: Vec<&str> = found.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["real.zip"]);
    assert_eq!((found.skipped.local, found.skipped.unreachable), (1, 0));

    let error = find_files(&site.guarded(), &site.link("/home-page"))
        .await
        .unwrap_err();
    assert!(error.contains("home network"), "{error}");
}

/// An AI app's requests use the guarded client; the user's own follow.
#[tokio::test]
async fn only_ai_apps_are_kept_from_home() {
    let site = Site::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut core = DaemonCore::new();
    core.client = site.builder().build().unwrap();
    core.ai_client = site.guarded();
    let core = core;

    let check = |ai| LinkCheckParams {
        url: site.link("/in.zip").to_string(),
        ai,
    };
    let refused = core.check_link(check(true)).await.unwrap();
    assert_eq!(refused.kind, LinkKind::Local);
    assert!(!site.secret_was_asked_for());
    assert_eq!(
        core.check_link(check(false)).await.unwrap().kind,
        LinkKind::File
    );

    core.set_defaults(SetDefaultsParams {
        folder: Some(dir.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    for (added_by, name, expected) in [
        (Some(AddedBy::Ai), "ai.zip", DownloadStatus::Failed),
        (None, "mine.zip", DownloadStatus::Completed),
    ] {
        let id = core
            .add_download(AddDownloadParams {
                url: site.link("/in.zip").to_string(),
                filename: Some(name.to_string()),
                added_by,
                ..Default::default()
            })
            .unwrap()
            .id;
        let mut last = None;
        for _ in 0..200 {
            let now = core
                .list_downloads()
                .into_iter()
                .find(|d| d.id == id)
                .unwrap();
            if matches!(
                now.status,
                DownloadStatus::Failed | DownloadStatus::Completed
            ) {
                last = Some(now);
                break;
            }
            last = Some(now);
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let last = last.unwrap();
        assert_eq!(last.status, expected, "{name}: {:?}", last.error_message);
        if added_by.is_some() {
            let why = last.error_message.unwrap();
            assert!(why.contains("home network"), "{why}");
        }
    }
}
