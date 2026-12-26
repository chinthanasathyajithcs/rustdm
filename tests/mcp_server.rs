//! `rdm mcp` as Claude sees it (spec MCP1, section 5): an MCP client talks to
//! the server in-process, with a real rdmd core behind a test pipe.

use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use rustdm::cloud::CloudHosts;
use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::{DaemonCore, DaemonServer};
use rustdm::ipc::protocol::{
    AddDownloadParams, AddedBy, SetDefaultsParams, SetDownloadSpeedParams, SetLimitsParams,
};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::mcp::link::{DaemonLink, Spawn};
use rustdm::mcp::tools::RustdmServer;
use rustdm::testing::{pattern_bytes, Mode, Route, TestServer};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static NEXT: AtomicUsize = AtomicUsize::new(1);

fn endpoint() -> IpcEndpoint {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    IpcEndpoint::test_endpoint(&format!("mcp_{}_{n}", std::process::id()))
}

fn no_spawn() -> Spawn {
    Arc::new(|| Err(std::io::Error::other("no rdmd here")))
}

struct World {
    _data: tempfile::TempDir,
    folder: tempfile::TempDir,
    core: DaemonCore,
    endpoint: IpcEndpoint,
    claude: RunningService<RoleClient, ()>,
}

/// An rdmd core on a test pipe (download folder = a temp dir, home-network
/// rule off since the test servers run on 127.0.0.1) and Claude connected to
/// `rdm mcp` in front of it.
async fn world() -> World {
    world_with(false).await
}

/// `world()`, with the home-network rule on when `local_rule` is set.
async fn world_with(local_rule: bool) -> World {
    world_of(local_rule, None).await
}

/// `world()`, with Google Drive and Dropbox at `sites`.
async fn cloud_world(sites: &TestServer) -> World {
    let hosts = CloudHosts {
        drive_files: sites.url(),
        drive_folders: sites.url(),
        dropbox: sites.url(),
        sign_in: "localhost".to_string(),
        ..CloudHosts::default()
    };
    world_of(false, Some(hosts)).await
}

async fn world_of(local_rule: bool, hosts: Option<CloudHosts>) -> World {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let core = if local_rule {
        core
    } else {
        core.allowing_local_network()
    };
    let core = match hosts {
        Some(hosts) => core.with_cloud_hosts(hosts),
        None => core,
    };
    core.set_defaults(SetDefaultsParams {
        folder: Some(folder.path().to_path_buf()),
        ..SetDefaultsParams::default()
    })
    .unwrap();
    let endpoint = endpoint();
    serve(&endpoint, core.clone()).await;
    let claude = connect(DaemonLink::new(endpoint.clone(), no_spawn())).await;
    World {
        _data: data,
        folder,
        core,
        endpoint,
        claude,
    }
}

async fn serve(endpoint: &IpcEndpoint, core: DaemonCore) -> tokio::task::JoinHandle<()> {
    let server = DaemonServer::bind_with_core(endpoint, core).await.unwrap();
    tokio::spawn(async move {
        let _ = server.run().await;
    })
}

async fn connect(link: DaemonLink) -> RunningService<RoleClient, ()> {
    connect_with(link, None).await
}

/// `connect`, with `opener` in place of opening no dashboard at all.
async fn connect_with(
    link: DaemonLink,
    opener: Option<rustdm::mcp::tools::Opener>,
) -> RunningService<RoleClient, ()> {
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    let opener = opener.unwrap_or_else(|| Arc::new(|| Ok(())));
    tokio::spawn(async move {
        let running = RustdmServer::new(link)
            .with_opener(opener)
            .serve(server_end)
            .await
            .unwrap();
        let _ = running.waiting().await;
    });
    ().serve(client_end).await.unwrap()
}

struct Reply {
    text: String,
    data: Value,
    is_error: bool,
}

async fn call(claude: &RunningService<RoleClient, ()>, tool: &str, args: Value) -> Reply {
    let params = CallToolRequestParams::new(tool.to_string())
        .with_arguments(args.as_object().cloned().unwrap_or_default());
    let result = claude.peer().call_tool(params).await.unwrap();
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    Reply {
        text,
        data: result.structured_content.unwrap_or(Value::Null),
        is_error: result.is_error == Some(true),
    }
}

fn add(core: &DaemonCore, url: &str, by: Option<AddedBy>, folder: PathBuf) -> String {
    core.add_download(AddDownloadParams {
        url: url.to_string(),
        destination: Some(folder),
        filename: None,
        connections: None,
        max_bytes_per_sec: None,
        context: None,
        quality: None,
        added_by: by,
        choice_id: None,
        page: None,
        ..Default::default()
    })
    .unwrap()
    .id
}

#[tokio::test]
async fn check_link_describes_a_file_with_its_size() {
    let w = world().await;
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let link = server.url().join("/report.pdf").unwrap().to_string();
    let reply = call(&w.claude, "check_link", json!({ "link": link })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert_eq!(reply.text, "A file: report.pdf, 4.0 KiB, can resume.");
    assert_eq!(reply.data["kind"], "file");
    assert_eq!(reply.data["size_bytes"], 4096);
}

#[tokio::test]
async fn what_an_answer_says_is_in_its_fields_too() {
    let w = world().await;
    let s = TestServer::start_routes(vec![("/post".to_string(), page_route("<p>Hello</p>"))]).await;
    let page = call(&w.claude, "check_link", json!({ "link": at(&s, "/post") })).await;
    assert!(page.text.contains("Call find_files"), "{}", page.text);
    assert_eq!(page.data["message"], page.text);
    let none = call(&w.claude, "list", json!({})).await;
    assert_eq!(none.data["message"], none.text);
}

#[tokio::test]
async fn a_dead_link_is_not_added_and_the_ai_hears_where_to_look() {
    let w = world().await;
    let s = TestServer::start_routes(Vec::new()).await;
    let link = at(&s, "/old/song.mp3");
    let reply = call(&w.claude, "download", json!({ "links": [link] })).await;
    let said = reply.data["results"][0]["message"].as_str().unwrap();
    assert!(said.starts_with("not added: "), "{said}");
    assert!(said.contains("404"), "{said}");
    assert!(said.contains("may be old"), "{said}");
    assert!(said.contains("find_files"), "{said}");
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn status_of_a_download_the_user_added_says_not_found() {
    let w = world().await;
    let id = add(
        &w.core,
        "http://127.0.0.1:9/a",
        None,
        w.folder.path().to_path_buf(),
    );
    let reply = call(&w.claude, "status", json!({ "ids": [id] })).await;
    assert_eq!(reply.text, format!("{id}: not found"));
}

#[tokio::test]
async fn list_shows_only_ai_downloads_newest_first() {
    let w = world().await;
    let folder = w.folder.path().to_path_buf();
    let elsewhere = tempfile::tempdir().unwrap();
    let first = add(
        &w.core,
        "http://127.0.0.1:9/one",
        Some(AddedBy::Ai),
        elsewhere.path().into(),
    );
    let _mine = add(&w.core, "http://127.0.0.1:9/mine", None, folder);
    let second = add(
        &w.core,
        "http://127.0.0.1:9/two",
        Some(AddedBy::Ai),
        elsewhere.path().into(),
    );
    let reply = call(&w.claude, "list", json!({})).await;
    let ids: Vec<&str> = reply.data["downloads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![second.as_str(), first.as_str()]);
    assert!(
        reply.text.contains("waiting for the user's OK"),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn a_size_the_server_does_not_give_is_said_plainly() {
    let w = world().await;
    let server = TestServer::start(pattern_bytes(64 * 1024), Mode::Chunked).await;
    let id = add(
        &w.core,
        server.url().as_str(),
        Some(AddedBy::Ai),
        w.folder.path().into(),
    );
    let reply = call(&w.claude, "status", json!({ "ids": [id] })).await;
    assert!(
        reply.text.contains("size not known yet") || reply.text.contains("completed"),
        "{}",
        reply.text
    );
    assert!(!reply.text.contains(" 0 B"), "{}", reply.text);
}

#[tokio::test]
async fn a_different_rdmd_version_answers_with_the_update_message() {
    let w = world().await;
    let claude =
        connect(DaemonLink::new(w.endpoint.clone(), no_spawn()).expecting_version("0.0.0-other"))
            .await;
    let reply = call(&claude, "list", json!({})).await;
    assert!(reply.is_error);
    assert!(
        reply.text.starts_with("rustdm was updated."),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn a_daemon_that_cannot_start_gives_the_start_hint() {
    let claude = connect(DaemonLink::new(endpoint(), no_spawn())).await;
    let reply = call(&claude, "list", json!({})).await;
    assert!(reply.is_error);
    assert!(
        reply
            .text
            .starts_with("rustdm's background service doesn't answer ("),
        "{}",
        reply.text
    );
    assert!(
        reply
            .text
            .ends_with("ask the user to run `rdm daemon start`."),
        "{}",
        reply.text
    );
}

// Unix only: on Windows rdmd claims its pipe name for itself, and the old
// in-process server's open connection keeps it claimed, so a second server in
// the same test cannot take it. A real restart frees it when the old process
// exits; the reconnect code is the same everywhere (hand-tested on Windows).
#[cfg(unix)]
#[tokio::test]
async fn the_link_reconnects_once_after_rdmd_restarts() {
    let data = tempfile::tempdir().unwrap();
    let endpoint = endpoint();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let first = serve(&endpoint, core.clone()).await;
    let claude = connect(DaemonLink::new(endpoint.clone(), no_spawn())).await;
    assert!(!call(&claude, "list", json!({})).await.is_error);

    core.shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(5), first).await;
    let again = DaemonCore::with_store(QueueStore::in_dir(data.path())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let server = loop {
        match DaemonServer::bind_with_core(&endpoint, again.clone()).await {
            Ok(server) => break server,
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            Err(e) => panic!("could not serve again: {e}"),
        }
    };
    tokio::spawn(async move {
        let _ = server.run().await;
    });
    let reply = call(&claude, "list", json!({})).await;
    assert!(!reply.is_error, "{}", reply.text);
}

#[test]
fn rdm_mcp_writes_only_json_rpc_to_stdout() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdm"))
        .args(["--endpoint", &endpoint().to_string(), "mcp"])
        .env("RUST_LOG", "debug")
        .env("HOME", home.path())
        .env("LOCALAPPDATA", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"test","version":"1"}}});
    writeln!(stdin, "{init}").unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
    )
    .unwrap();
    stdin.flush().unwrap();

    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let line = lines.next().expect("an answer").unwrap();
        let message: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("not JSON on stdout: {line:?} ({e})"));
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        seen.push(message);
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen[1]["id"], 2);
    assert!(seen[1]["result"]["tools"].as_array().unwrap().len() >= 3);
}

const MASTER: &str = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=8000000,CODECS=\"avc1.64002a,mp4a.40.2\",RESOLUTION=1920x1080
1080/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS=\"avc1.640020,mp4a.40.2\",RESOLUTION=1280x720
720/index.m3u8
";

/// A server with a file, a web page, a sign-in link and a video playlist.
async fn sites() -> TestServer {
    TestServer::start_routes(vec![
        ("/a.bin".to_string(), Route::ok(pattern_bytes(4096))),
        ("/b.bin".to_string(), Route::ok(pattern_bytes(2048))),
        (
            "/page".to_string(),
            Route::ok("<html><body>hi</body></html>").with_header("Content-Type", "text/html"),
        ),
        ("/private.zip".to_string(), Route::status(403)),
        (
            "/m/master.m3u8".to_string(),
            Route::ok(MASTER).with_header("Content-Type", "application/vnd.apple.mpegurl"),
        ),
    ])
    .await
}

fn at(server: &TestServer, path: &str) -> String {
    server.url().join(path).unwrap().to_string()
}

async fn download(w: &World, args: Value) -> Reply {
    call(&w.claude, "download", args).await
}

#[tokio::test]
async fn more_than_100_links_or_none_are_refused_whole() {
    let w = world().await;
    let many: Vec<String> = (0..101)
        .map(|i| format!("https://example.com/{i}"))
        .collect();
    let reply = download(&w, json!({ "links": many })).await;
    assert!(reply.is_error);
    assert!(reply.text.contains("1 to 100 links"), "{}", reply.text);
    assert!(download(&w, json!({ "links": [] })).await.is_error);
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn an_unknown_quality_word_is_refused_whole() {
    let w = world().await;
    let reply = download(
        &w,
        json!({ "links": ["https://example.com/a"], "quality": "fast" }),
    )
    .await;
    assert!(reply.is_error, "{}", reply.text);
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn one_file_goes_to_the_download_folder_with_its_size() {
    let w = world().await;
    let s = sites().await;
    let reply = download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply.text.contains("dl_1 · a.bin · 4.0 KiB"),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["results"][0]["size_bytes"], 4096);
    wait_done(&w.core, "dl_1").await;
    assert!(w.folder.path().join("a.bin").exists());
}

#[tokio::test]
async fn several_links_share_one_new_folder_and_a_repeat_is_downloaded_once() {
    let w = world().await;
    let s = sites().await;
    let (a, b) = (at(&s, "/a.bin"), at(&s, "/b.bin"));
    let reply = download(
        &w,
        json!({ "links": [a, b, a], "subfolder": "Course files" }),
    )
    .await;
    assert!(!reply.is_error, "{}", reply.text);
    assert_eq!(w.core.list_downloads().len(), 2);
    wait_done(&w.core, "dl_1").await;
    wait_done(&w.core, "dl_2").await;
    let folder = w.folder.path().join("Course files");
    assert!(folder.join("a.bin").exists() && folder.join("b.bin").exists());
}

#[tokio::test]
async fn a_video_without_a_quality_lists_the_qualities_and_adds_nothing() {
    let w = world().await;
    let s = sites().await;
    let reply = download(&w, json!({ "links": [at(&s, "/m/master.m3u8")] })).await;
    assert!(reply.text.contains("1080p"), "{}", reply.text);
    assert!(reply.text.contains("720p"), "{}", reply.text);
    assert!(
        reply.text.ends_with("Ask the user which quality."),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["results"][0]["result"], "not_added");
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_quality_that_is_not_offered_takes_the_nearest_below_and_says_so() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/m/master.m3u8")], "quality": "900p" }),
    )
    .await;
    assert!(
        reply
            .text
            .contains("900p isn't offered, so 720p was downloaded."),
        "{}",
        reply.text
    );
    assert_eq!(w.core.list_downloads().len(), 1);
}

#[tokio::test]
async fn links_rustdm_will_not_add_get_a_hint_and_the_others_go_on() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [
            at(&s, "/page"),
            at(&s, "/private.zip"),
            "https://1drv.ms/f/s!Abc",
            "ftp://example.com/x.zip",
            at(&s, "/a.bin"),
        ] }),
    )
    .await;
    let lines: Vec<&str> = reply.text.lines().collect();
    assert_eq!(lines.len(), 5, "{}", reply.text);
    assert!(
        lines[0].contains("This is a web page, not a file."),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("This link needs a sign-in"),
        "{}",
        lines[1]
    );
    assert!(lines[1].contains("Ask the user"), "{}", lines[1]);
    assert!(!lines[1].contains("AI side"), "{}", lines[1]);
    assert!(
        lines[2].contains("OneDrive links aren't supported yet."),
        "{}",
        lines[2]
    );
    assert!(lines[3].contains("only http and https"), "{}", lines[3]);
    assert!(
        lines[4].contains("started") || lines[4].contains("queued"),
        "{}",
        lines[4]
    );
    assert_eq!(w.core.list_downloads().len(), 1);
}

#[tokio::test]
async fn a_folder_outside_the_download_folder_waits_and_says_what_to_do() {
    let w = world().await;
    let s = sites().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/a.bin")], "folder": elsewhere.path() }),
    )
    .await;
    assert_eq!(reply.data["results"][0]["result"], "waiting");
    assert!(
        reply
            .text
            .contains("waiting for the user's OK (outside the download folder"),
        "{}",
        reply.text
    );
    assert!(
        reply.text.ends_with(
            "Tell the user and ask whether to start it; if they agree, call allow_download."
        ),
        "{}",
        reply.text
    );
}

async fn wait_done(core: &DaemonCore, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = core.get_status(id).unwrap();
        if s.status == rustdm::ipc::protocol::DownloadStatus::Completed {
            return;
        }
        assert!(Instant::now() < deadline, "{id} never completed: {s:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn there_are_exactly_seventeen_actions_and_none_opens_files() {
    let w = world().await;
    let mut names: Vec<String> = w
        .claude
        .peer()
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "allow_download",
            "cancel",
            "check_link",
            "download",
            "find_files",
            "list",
            "move_first",
            "open_in_browser",
            "pause",
            "refresh_link",
            "resume",
            "scan",
            "schedule",
            "speed",
            "status",
            "unpack",
            "wait"
        ]
    );
}

#[tokio::test]
async fn wait_returns_when_the_download_completes() {
    let w = world().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 20 }),
    )
    .await;
    assert!(reply.text.contains("completed"), "{}", reply.text);
    assert_eq!(reply.data["still_running"], false);
}

async fn slow_file() -> TestServer {
    TestServer::start_routes(vec![(
        "/slow.bin".to_string(),
        Route::ok(pattern_bytes(4 * 1024 * 1024)).throttled(64 * 1024),
    )])
    .await
}

#[tokio::test]
async fn wait_stops_at_its_time_limit_and_says_what_still_runs() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 1 }),
    )
    .await;
    assert_eq!(reply.data["still_running"], true);
    assert!(reply.text.contains("call wait again"), "{}", reply.text);
}

#[tokio::test]
async fn wait_caps_max_seconds_at_600() {
    let w = world().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 100000 }),
    )
    .await;
    assert_eq!(reply.data["waited_up_to_secs"], 600);
}

#[derive(Clone, Default)]
struct Counting(Arc<AtomicUsize>);

impl rmcp::ClientHandler for Counting {
    async fn on_progress(
        &self,
        _params: rmcp::model::ProgressNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn wait_sends_progress_when_asked() {
    use rmcp::model::{NumberOrString, ProgressToken, RequestParamsMeta};
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;

    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    let link = DaemonLink::new(w.endpoint.clone(), no_spawn());
    tokio::spawn(async move {
        let running = RustdmServer::new(link).serve(server_end).await.unwrap();
        let _ = running.waiting().await;
    });
    let counter = Counting::default();
    let claude = counter.clone().serve(client_end).await.unwrap();
    let mut params = CallToolRequestParams::new("wait").with_arguments(
        json!({ "ids": ["dl_1"], "max_seconds": 1 })
            .as_object()
            .cloned()
            .unwrap(),
    );
    params.set_progress_token(ProgressToken(NumberOrString::Number(7)));
    claude.peer().call_tool(params).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(counter.0.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn pause_acts_on_its_own_downloads_and_says_not_found_for_the_others() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    let mine_link = format!("{}?mine", at(&s, "/slow.bin"));
    let mine = add(
        &w.core,
        &mine_link,
        None,
        tempfile::tempdir().unwrap().keep(),
    );
    let reply = call(&w.claude, "pause", json!({ "ids": ["dl_1", mine] })).await;
    let lines: Vec<&str> = reply.text.lines().collect();
    assert!(lines[0].starts_with("dl_1"), "{}", reply.text);
    assert_eq!(lines[1], format!("{mine}: not found"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while w.core.get_status("dl_1").unwrap().status != rustdm::ipc::protocol::DownloadStatus::Paused
    {
        assert!(Instant::now() < deadline, "dl_1 never paused");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_ne!(
        w.core.get_status(&mine).unwrap().status,
        rustdm::ipc::protocol::DownloadStatus::Paused
    );
}

#[tokio::test]
async fn cancel_deletes_the_unfinished_part() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    while w.core.get_status("dl_1").unwrap().downloaded_bytes == 0 {
        assert!(Instant::now() < deadline, "nothing arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    call(&w.claude, "cancel", json!({ "ids": ["dl_1"] })).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left: Vec<_> = std::fs::read_dir(w.folder.path()).unwrap().collect();
        if left.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "parts left: {left:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn allow_download_starts_a_waiting_download_and_not_the_users() {
    let w = world().await;
    let s = sites().await;
    let elsewhere = tempfile::tempdir().unwrap();
    download(
        &w,
        json!({ "links": [at(&s, "/a.bin")], "folder": elsewhere.path() }),
    )
    .await;
    let reply = call(&w.claude, "allow_download", json!({ "id": "dl_1" })).await;
    assert!(reply.text.starts_with("Allowed."), "{}", reply.text);
    wait_done(&w.core, "dl_1").await;

    let mine = add(&w.core, &at(&s, "/b.bin"), None, w.folder.path().into());
    let reply = call(&w.claude, "allow_download", json!({ "id": mine })).await;
    assert_eq!(reply.text, format!("{mine}: not found"));
}

#[tokio::test]
async fn asking_for_a_running_link_says_already_downloading() {
    let w = world().await;
    let s = slow_file().await;
    let link = at(&s, "/slow.bin");
    add(&w.core, &link, None, w.folder.path().into());
    // Once the size is known there is a percent to give.
    let deadline = Instant::now() + Duration::from_secs(10);
    while w.core.get_status("dl_1").unwrap().total_bytes.is_none() {
        assert!(Instant::now() < deadline, "the size never came");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let reply = download(&w, json!({ "links": [link] })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply.text.contains("→ already downloading as dl_1 ("),
        "{}",
        reply.text
    );
    assert!(reply.text.ends_with("%)"), "{}", reply.text);
    assert_eq!(reply.data["results"][0]["result"], "already_downloading");
    assert_eq!(reply.data["results"][0]["id"], "dl_1");
    assert_eq!(w.core.list_downloads().len(), 1);
}

#[tokio::test]
async fn a_home_network_link_is_never_opened_before_the_users_ok() {
    let w = world_with(true).await;
    let s = sites().await;
    let reply = call(&w.claude, "check_link", json!({ "link": at(&s, "/a.bin") })).await;
    assert!(
        reply.text.contains("on the user's own network"),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["kind"], "local");
    let reply = download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    assert_eq!(
        reply.data["results"][0]["result"], "waiting",
        "{}",
        reply.text
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(s.requests().is_empty(), "{:?}", s.requests());
}

#[tokio::test]
async fn rdmd_counts_the_dashboards_that_are_open() {
    use rustdm::ipc::client::DaemonClient;
    let w = world().await;
    let mut probe = DaemonClient::connect(&w.endpoint).await.unwrap();
    assert_eq!(probe.ping().await.unwrap().dashboards, 0);
    let mut dashboard = DaemonClient::connect(&w.endpoint).await.unwrap();
    dashboard.subscribe_telemetry().await.unwrap();
    assert_eq!(probe.ping().await.unwrap().dashboards, 1);
    drop(dashboard);
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.ping().await.unwrap().dashboards != 0 {
        assert!(
            Instant::now() < deadline,
            "a closed dashboard is still counted"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn showing_claudes_downloads_is_on_by_default_and_can_be_turned_off() {
    let w = world().await;
    assert!(w.core.get_defaults().show_claude_downloads);
    let saved = w
        .core
        .set_defaults(SetDefaultsParams {
            show_claude_downloads: Some(false),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    assert!(!saved.show_claude_downloads);
}

/// A world whose `rdm mcp` counts the dashboards it would open.
async fn world_counting_opens() -> (World, Arc<AtomicUsize>) {
    let w = world().await;
    let opened = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&opened);
    let opener: rustdm::mcp::tools::Opener = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let claude = connect_with(
        DaemonLink::new(w.endpoint.clone(), no_spawn()),
        Some(opener),
    )
    .await;
    (World { claude, ..w }, opened)
}

#[tokio::test]
async fn a_download_opens_the_dashboard_once_when_none_is_open() {
    let (w, opened) = world_counting_opens().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    download(&w, json!({ "links": [at(&s, "/b.bin")] })).await;
    assert_eq!(
        opened.load(Ordering::SeqCst),
        1,
        "not again while it starts"
    );
}

#[tokio::test]
async fn no_dashboard_opens_when_one_is_open_nothing_was_added_or_it_is_turned_off() {
    use rustdm::ipc::client::DaemonClient;
    let (w, opened) = world_counting_opens().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/page")] })).await;
    assert_eq!(opened.load(Ordering::SeqCst), 0, "nothing was added");

    let mut dashboard = DaemonClient::connect(&w.endpoint).await.unwrap();
    dashboard.subscribe_telemetry().await.unwrap();
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    assert_eq!(opened.load(Ordering::SeqCst), 0, "one is open");
    drop(dashboard);

    w.core
        .set_defaults(SetDefaultsParams {
            show_claude_downloads: Some(false),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    download(&w, json!({ "links": [at(&s, "/b.bin")] })).await;
    assert_eq!(opened.load(Ordering::SeqCst), 0, "turned off");
}

#[tokio::test]
async fn claude_gets_rustdms_name_and_crab_icon() {
    let w = world().await;
    let info = w.claude.peer_info().expect("the server introduced itself");
    let me = info.server_info.clone().expect("its name");
    assert_eq!(me.name, "rustdm");
    let icons = me.icons.unwrap_or_default();
    assert_eq!(icons.len(), 2);
    assert!(icons[0].src.starts_with("data:image/png;base64,"));
}

// ---- Google Drive and Dropbox (spec MCP1b) ----

fn drive_id(n: usize) -> String {
    format!("1folderOrFile_{n:05}")
}

fn drive_file(n: usize) -> String {
    format!("https://drive.google.com/file/d/{}/view", drive_id(n))
}

fn drive_folder(n: usize) -> String {
    format!("https://drive.google.com/drive/folders/{}", drive_id(n))
}

fn html(title: &str) -> Route {
    Route::ok(format!("<title>{title}</title>")).with_header("Content-Type", "text/html")
}

fn named(len: u64, name: &str) -> Route {
    Route::ok(pattern_bytes(len)).with_header(
        "Content-Disposition",
        &format!("attachment; filename=\"{name}\""),
    )
}

/// Serve Drive file `n` as `route`, however it is asked for.
fn serve_file(s: &TestServer, n: usize, route: Route) {
    let asked = format!("/download?id={}&export=download", drive_id(n));
    s.set_route(&asked, route.clone());
    s.set_route(&format!("{asked}&confirm=t"), route);
}

/// Serve Drive file `n` behind Google's virus-scan warning.
fn serve_unscanned(s: &TestServer, n: usize, route: Route) {
    serve_file(s, n, route);
    let asked = format!("/download?id={}&export=download", drive_id(n));
    s.set_route(&asked, html("Google Drive - Virus scan warning"));
}

/// Serve Drive folder `n` with these (link, name) entries.
fn serve_folder(s: &TestServer, n: usize, name: &str, entries: &[(String, String)]) {
    let rows: String = entries
        .iter()
        .map(|(href, name)| {
            format!("<div class=\"flip-entry\"><a href=\"{href}\"><div class=\"flip-entry-title\">{name}</div></a></div>")
        })
        .collect();
    s.set_route(
        &format!("/embeddedfolderview?id={}", drive_id(n)),
        Route::ok(format!(
            "<title>{name}</title><div class=\"flip-entries\">{rows}</div>"
        ))
        .with_header("Content-Type", "text/html"),
    );
}

/// Drive files 100, 101, … named f0.bin, f1.bin, … of 1 KiB each, in folder 0.
fn serve_flat_folder(s: &TestServer, name: &str, files: usize) {
    let entries: Vec<(String, String)> = (0..files)
        .map(|n| (drive_file(100 + n), format!("f{n}.bin")))
        .collect();
    for n in 0..files {
        serve_file(s, 100 + n, named(1024, &format!("f{n}.bin")));
    }
    serve_folder(s, 0, name, &entries);
}

#[tokio::test]
async fn a_drive_file_downloads_and_says_it_was_not_scanned() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_unscanned(&s, 1, named(4096, "big.iso"));
    let reply = download(&w, json!({ "links": [drive_file(1)] })).await;
    assert!(reply.text.contains("big.iso · 4.0 KiB"), "{}", reply.text);
    assert!(
        reply.text.contains("Google hasn't scanned it for viruses."),
        "{}",
        reply.text
    );
    wait_done(&w.core, "dl_1").await;
    assert!(w.folder.path().join("big.iso").exists());

    serve_file(&s, 2, named(512, "small.txt"));
    let reply = download(&w, json!({ "links": [drive_file(2)] })).await;
    assert!(!reply.text.contains("viruses"), "{}", reply.text);
}

#[tokio::test]
async fn a_dropbox_folder_is_one_zip_that_cannot_resume() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    s.set_route("/scl/fo/k1/h1", named(4096, "Photos.zip").ignoring_range());
    let reply = download(
        &w,
        json!({ "links": ["https://www.dropbox.com/scl/fo/k1/h1?rlkey=r&dl=0"] }),
    )
    .await;
    assert!(reply.text.contains("can't resume"), "{}", reply.text);
    wait_done(&w.core, "dl_1").await;
    assert!(w.folder.path().join("Photos.zip").exists());
}

#[tokio::test]
async fn cloud_links_that_cannot_be_downloaded_say_what_to_do() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    let port = s.url().port().unwrap();
    s.set_route("/signin", html("Sign in"));
    let private =
        Route::status(302).with_header("Location", &format!("http://localhost:{port}/signin"));
    serve_file(&s, 1, private);
    serve_file(&s, 2, html("Google Drive - Quota exceeded"));
    let doc = "https://docs.google.com/document/d/1googleDocument/edit";
    for (link, wanted) in [
        (drive_file(1), "This link needs a sign-in, and"),
        (drive_file(2), "Google is limiting downloads of this file."),
        (drive_file(3), "This link doesn't open any more."),
        (doc.to_string(), "This is a Google Doc, not a file."),
        (
            "https://1drv.ms/f/s!Abc".to_string(),
            "OneDrive links aren't supported yet.",
        ),
    ] {
        let reply = download(&w, json!({ "links": [link] })).await;
        let expected = format!("{link} → not added: {wanted}");
        assert!(reply.text.starts_with(&expected), "{}", reply.text);
        let reply = call(&w.claude, "check_link", json!({ "link": link })).await;
        assert!(reply.text.starts_with(wanted), "{}", reply.text);
    }
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn check_link_lists_a_folder_and_adds_nothing() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 120);
    let reply = call(&w.claude, "check_link", json!({ "link": drive_folder(0) })).await;
    assert!(
        reply.text.starts_with("A folder: Lectures, 120 files."),
        "{}",
        reply.text
    );
    let files = reply.text.lines().filter(|l| l.ends_with(".bin")).count();
    assert_eq!(files, 100);
    assert!(reply.text.contains("… and 20 more"), "{}", reply.text);
    assert_eq!(reply.data["folder"]["files"].as_array().unwrap().len(), 120);
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_folders_subfolders_and_skipped_files_are_named() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    let doc = "https://docs.google.com/document/d/1googleDocument/edit".to_string();
    serve_folder(
        &s,
        0,
        "Lec\ntures",
        &[
            (drive_folder(1), "Week 1".to_string()),
            (doc, "Syllabus".to_string()),
        ],
    );
    serve_folder(&s, 1, "Week 1", &[(drive_file(5), "notes.pdf".to_string())]);
    let reply = call(&w.claude, "check_link", json!({ "link": drive_folder(0) })).await;
    assert_eq!(
        reply.text,
        "A folder: Lectures, 1 file in 1 subfolder.\nWeek 1/notes.pdf\nSkipped (not files rustdm can download): Syllabus"
    );
}

#[tokio::test]
async fn a_small_folder_downloads_with_its_subfolders() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_folder(
        &s,
        0,
        "Lectures",
        &[
            (drive_folder(1), "Week 1".to_string()),
            (drive_file(10), "intro.pdf".to_string()),
        ],
    );
    serve_folder(
        &s,
        1,
        "Week 1",
        &[(drive_file(11), "notes.pdf".to_string())],
    );
    serve_file(&s, 10, named(1024, "intro.pdf"));
    serve_unscanned(&s, 11, named(2048, "notes.pdf"));
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(!reply.is_error, "{}", reply.text);
    let first = reply.text.lines().next().unwrap();
    assert!(
        first.starts_with("Lectures: 2 files added") && first.contains("3.0 KiB in all"),
        "{first}"
    );
    assert!(
        reply
            .text
            .contains("Google hasn't scanned these for viruses: Week 1/notes.pdf"),
        "{}",
        reply.text
    );
    for id in ["dl_1", "dl_2"] {
        wait_done(&w.core, id).await;
        let added = w.core.get_status(id).unwrap();
        assert_eq!(added.added_by, Some(rustdm::ipc::protocol::AddedBy::Ai));
    }
    let folder = w.folder.path().join("Lectures");
    assert!(folder.join("intro.pdf").exists());
    assert!(folder.join("Week 1").join("notes.pdf").exists());
}

#[tokio::test]
async fn a_taken_folder_name_gets_a_number_and_subfolder_renames_it() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 1);
    std::fs::create_dir(w.folder.path().join("Lectures")).unwrap();
    download(&w, json!({ "links": [drive_folder(0)] })).await;
    wait_done(&w.core, "dl_1").await;
    let first = w.folder.path().join("Lectures (2)").join("f0.bin");
    assert!(first.exists());
    // Gone, so asking again is not a duplicate.
    std::fs::remove_file(first).unwrap();

    download(
        &w,
        json!({ "links": [drive_folder(0)], "subfolder": "Mine" }),
    )
    .await;
    wait_done(&w.core, "dl_2").await;
    assert!(w.folder.path().join("Mine").join("f0.bin").exists());
}

#[tokio::test]
async fn a_big_folder_adds_nothing_and_asks_then_all_or_some() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 21);
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(
        reply
            .text
            .starts_with("Lectures has 21 files, so nothing was added yet."),
        "{}",
        reply.text
    );
    assert!(
        reply
            .text
            .contains("Ask the user: all of them, or only some?"),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("f20.bin"), "{}", reply.text);
    assert!(w.core.list_downloads().is_empty());

    let some = json!({ "links": [drive_folder(0)], "files": ["f3.bin", "f4.bin"] });
    download(&w, some).await;
    assert_eq!(w.core.list_downloads().len(), 2);

    let reply = download(
        &w,
        json!({ "links": [drive_folder(0)], "files": ["f3.bin", "nope.bin"] }),
    )
    .await;
    assert!(
        reply.text.contains("Not in this folder: nope.bin."),
        "{}",
        reply.text
    );
    assert_eq!(w.core.list_downloads().len(), 2);

    for id in ["dl_1", "dl_2"] {
        wait_done(&w.core, id).await;
    }
    let reply = download(&w, json!({ "links": [drive_folder(0)], "all": true })).await;
    // f3 and f4 are already there (spec MCP2a, 6.2).
    assert!(
        reply.text.starts_with("Lectures: 19 files added"),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn a_folder_goes_alone_and_all_and_files_need_one() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 1);
    for args in [
        json!({ "links": [drive_folder(0), at(&s, "/a.bin")] }),
        json!({ "links": [drive_folder(0), drive_folder(1)] }),
        json!({ "links": [at(&s, "/a.bin")], "all": true }),
        json!({ "links": [at(&s, "/a.bin")], "files": ["a.bin"] }),
    ] {
        let reply = download(&w, args.clone()).await;
        assert!(reply.is_error, "{args}: {}", reply.text);
        assert!(
            reply.text.contains("Give a folder link on its own."),
            "{}",
            reply.text
        );
    }
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn one_file_that_fails_does_not_stop_the_rest() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 3);
    serve_file(&s, 101, html("Google Drive - Quota exceeded"));
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(
        reply.text.starts_with("Lectures: 2 files added"),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("1 not added"), "{}", reply.text);
    assert!(
        reply
            .text
            .contains("f1.bin → not added: Google is limiting downloads"),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn checks_that_turn_to_429_are_named_and_the_call_ends() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 3);
    serve_file(&s, 102, Route::status(429));
    let reply = tokio::time::timeout(
        Duration::from_secs(60),
        download(&w, json!({ "links": [drive_folder(0)] })),
    )
    .await
    .expect("the call ends");
    assert!(
        reply.text.starts_with("Lectures: 2 files added"),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("f2.bin → not added:"), "{}", reply.text);
}

#[tokio::test]
async fn the_same_folder_again_while_running_adds_nothing() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_folder(&s, 0, "Lectures", &[(drive_file(10), "a.bin".to_string())]);
    serve_file(&s, 10, named(1 << 20, "a.bin").throttled(2000));
    download(&w, json!({ "links": [drive_folder(0)] })).await;
    let start = std::time::Instant::now();
    while !w.folder.path().join("Lectures").exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(
        reply
            .text
            .contains("a.bin → not added: already downloading as dl_1"),
        "{}",
        reply.text
    );
    assert_eq!(w.core.list_downloads().len(), 1);
    assert!(!w.folder.path().join("Lectures (2)").exists());
}

#[tokio::test]
async fn a_shared_folder_outside_the_download_folder_waits_for_each_file() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 2);
    let outside = tempfile::tempdir().unwrap();
    let reply = download(
        &w,
        json!({ "links": [drive_folder(0)], "folder": outside.path() }),
    )
    .await;
    let waits: Vec<&str> = reply
        .text
        .lines()
        .filter(|l| l.contains("the user's OK"))
        .collect();
    assert_eq!(waits.len(), 1, "{}", reply.text);
    assert!(
        waits[0].contains("dl_1, dl_2") && waits[0].contains("call allow_download"),
        "{}",
        waits[0]
    );
    for d in w.core.list_downloads() {
        assert_eq!(d.status, rustdm::ipc::protocol::DownloadStatus::Waiting);
    }
    assert!(!outside.path().join("Lectures").exists());
}

#[tokio::test]
async fn a_folder_that_cannot_be_listed_adds_nothing_and_says_why() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(
        reply
            .text
            .contains("not added: This link doesn't open any more."),
        "{}",
        reply.text
    );
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn the_app_name_reaches_rdmd() {
    let w = world().await;
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    let link = DaemonLink::new(w.endpoint.clone(), no_spawn());
    tokio::spawn(async move {
        let running = RustdmServer::new(link).serve(server_end).await.unwrap();
        let _ = running.waiting().await;
    });
    let mut info = rmcp::model::ClientConfig::default();
    info.client_info = rmcp::model::Implementation::new("test-app", "1.0");
    let app = info.serve(client_end).await.unwrap();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let params = CallToolRequestParams::new("download".to_string()).with_arguments(
        json!({ "links": [server.url().to_string()] })
            .as_object()
            .cloned()
            .unwrap(),
    );
    let result = app.peer().call_tool(params).await.unwrap();
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let added = w.core.list_downloads();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].ai_app.as_deref(), Some("test-app"));
}

fn sha_of_a_bin() -> String {
    rustdm::tools::checksum::sha256_hex(&pattern_bytes(4096))
}

#[tokio::test]
async fn a_bad_sha256_fails_the_call() {
    let w = world().await;
    let s = sites().await;
    let reply = download(&w, json!({ "links": [at(&s, "/a.bin")], "sha256": "xyz" })).await;
    assert!(reply.is_error, "{}", reply.text);
    assert_eq!(reply.text, "sha256 must be 64 hex digits.");
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_sha256_needs_one_file_link() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/a.bin"), at(&s, "/b.bin")], "sha256": sha_of_a_bin() }),
    )
    .await;
    assert!(!reply.is_error, "{}", reply.text);
    for i in 0..2 {
        assert_eq!(reply.data["results"][i]["result"], "not_added");
    }
    assert!(
        reply
            .text
            .contains("a checksum can only be checked for one file link; send it on its own."),
        "{}",
        reply.text
    );
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_sha256_is_not_taken_for_a_video() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/m/master.m3u8")], "quality": "720p", "sha256": sha_of_a_bin() }),
    )
    .await;
    assert_eq!(reply.data["results"][0]["result"], "not_added");
    assert!(reply.text.contains("one file link"), "{}", reply.text);
    assert!(w.core.list_downloads().is_empty());
}

#[tokio::test]
async fn a_verified_download_says_so() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/a.bin")], "sha256": sha_of_a_bin().to_uppercase() }),
    )
    .await;
    assert!(!reply.is_error, "{}", reply.text);
    wait_done(&w.core, "dl_1").await;
    let status = call(&w.claude, "status", json!({ "ids": ["dl_1"] })).await;
    assert!(
        status.text.contains("verified (SHA-256 matches)"),
        "{}",
        status.text
    );
    assert_eq!(status.data["downloads"][0]["checksum"], "verified");
}

#[tokio::test]
async fn asking_twice_answers_already_have() {
    let w = world().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    wait_done(&w.core, "dl_1").await;
    let reply = download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    assert!(!reply.is_error, "{}", reply.text);
    let file = w.folder.path().join("a.bin");
    assert!(
        reply.text.ends_with(&format!(
            "→ already downloaded: {} · 4.0 KiB",
            file.display()
        )),
        "{}",
        reply.text
    );
    let result = &reply.data["results"][0];
    assert_eq!(result["result"], "already_have");
    assert_eq!(result["path"], json!(file));
    assert!(result.get("id").is_none(), "{result}");
    assert_eq!(w.core.list_downloads().len(), 1);
}

#[tokio::test]
async fn again_true_downloads_another_copy() {
    let w = world().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    wait_done(&w.core, "dl_1").await;
    let reply = download(&w, json!({ "links": [at(&s, "/a.bin")], "again": true })).await;
    assert!(reply.text.contains("dl_2"), "{}", reply.text);
    wait_done(&w.core, "dl_2").await;
}

#[tokio::test]
async fn a_shared_folder_skips_files_already_there() {
    let s = sites().await;
    let w = cloud_world(&s).await;
    serve_flat_folder(&s, "Lectures", 2);
    let one = json!({ "links": [drive_folder(0)], "files": ["f0.bin"] });
    download(&w, one).await;
    wait_done(&w.core, "dl_1").await;
    let reply = download(&w, json!({ "links": [drive_folder(0)] })).await;
    assert!(
        reply.text.contains("f0.bin → already downloaded: "),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("f1.bin → started"), "{}", reply.text);
    assert_eq!(w.core.list_downloads().len(), 2);
}

const SLOW_LEN: u64 = 4 * 1024 * 1024;

/// Pause `id` once part of it is saved and its size is known (progress
/// moves only when telemetry ticks).
async fn pause_part_way(core: &DaemonCore, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        core.tick_telemetry();
        let d = core.get_status(id).unwrap();
        if d.downloaded_bytes > 0 && d.total_bytes.is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "{id} never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.pause_download(id).unwrap();
    while core.get_status(id).unwrap().status != rustdm::ipc::protocol::DownloadStatus::Paused {
        assert!(Instant::now() < deadline, "{id} never paused");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The same 4 MiB as `slow_file`, served fast.
async fn same_file() -> TestServer {
    TestServer::start(pattern_bytes(SLOW_LEN), Mode::Normal).await
}

fn on_localhost(link: &str) -> String {
    let mut url = url::Url::parse(link).unwrap();
    url.set_host(Some("localhost")).unwrap();
    url.to_string()
}

async fn refresh_link(w: &World, id: &str, link: &str) -> Reply {
    call(&w.claude, "refresh_link", json!({ "id": id, "link": link })).await
}

#[tokio::test]
async fn refreshing_an_ai_download_says_where_it_continues_from() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    pause_part_way(&w.core, "dl_1").await;
    let new = same_file().await;
    let reply = refresh_link(&w, "dl_1", &at(&new, "/slow.bin")).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply
            .text
            .starts_with("dl_1 · slow.bin · 4.0 MiB · continuing from "),
        "{}",
        reply.text
    );
    assert!(reply.text.ends_with('%'), "{}", reply.text);
    assert_eq!(reply.data["mirror"], false);
    assert_eq!(reply.data["id"], "dl_1");
}

#[tokio::test]
async fn refreshing_the_users_download_says_whose_it_is() {
    let w = world().await;
    let s = slow_file().await;
    let mine = add(&w.core, &at(&s, "/slow.bin"), None, w.folder.path().into());
    pause_part_way(&w.core, &mine).await;
    let new = same_file().await;
    let reply = refresh_link(&w, &mine, &at(&new, "/slow.bin")).await;
    assert!(
        reply
            .text
            .ends_with("It is the user's download: they can watch it in rustdm."),
        "{}",
        reply.text
    );
    let status = call(&w.claude, "status", json!({ "ids": [mine] })).await;
    assert!(status.text.contains("not found"), "{}", status.text);
}

#[tokio::test]
async fn a_mirror_refresh_carries_the_warning() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    pause_part_way(&w.core, "dl_1").await;
    let mirror = same_file().await;
    let reply = refresh_link(&w, "dl_1", &on_localhost(&at(&mirror, "/slow.bin"))).await;
    assert!(
        reply.text.ends_with(
            "The new link is on another site: if it isn't exactly the same file, the result will be broken."
        ),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["mirror"], true);
}

#[tokio::test]
async fn a_mirror_refresh_of_a_checked_download_says_the_checksum_is_checked() {
    let w = world().await;
    let s = slow_file().await;
    let sha = rustdm::tools::checksum::sha256_hex(&pattern_bytes(SLOW_LEN));
    download(&w, json!({ "links": [at(&s, "/slow.bin")], "sha256": sha })).await;
    pause_part_way(&w.core, "dl_1").await;
    let mirror = same_file().await;
    let reply = refresh_link(&w, "dl_1", &on_localhost(&at(&mirror, "/slow.bin"))).await;
    assert!(
        reply.text.ends_with("The checksum is checked at the end."),
        "{}",
        reply.text
    );
    assert!(!reply.text.contains("broken"), "{}", reply.text);
}

#[tokio::test]
async fn a_refused_refresh_is_one_plain_line() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    pause_part_way(&w.core, "dl_1").await;
    let other = TestServer::start(pattern_bytes(1024 * 1024), Mode::Normal).await;
    let reply = refresh_link(&w, "dl_1", &at(&other, "/x.bin")).await;
    assert!(reply.is_error);
    assert_eq!(
        reply.text,
        "that link is a different file (1.0 MiB; the download is 4.0 MiB)."
    );
}

#[tokio::test]
async fn a_refresh_of_the_users_download_to_the_home_network_waits_for_them() {
    let w = world_with(true).await;
    let s = slow_file().await;
    let mine = add(&w.core, &at(&s, "/slow.bin"), None, w.folder.path().into());
    pause_part_way(&w.core, &mine).await;
    let new = same_file().await;
    let reply = refresh_link(&w, &mine, &at(&new, "/slow.bin")).await;
    assert!(
        reply
            .text
            .contains("· waiting for the user's OK (on the local network: 127.0.0.1)"),
        "{}",
        reply.text
    );
    // allow_download can't see the user's downloads: the user allows it in rustdm.
    assert!(
        reply
            .text
            .contains("Tell the user: they can allow it in rustdm."),
        "{}",
        reply.text
    );
    assert!(!reply.text.contains("allow_download"), "{}", reply.text);
}

#[tokio::test]
async fn a_sha256_with_one_page_link_gets_the_pages_own_reason() {
    let w = world().await;
    let s = sites().await;
    let page = download(&w, json!({ "links": [at(&s, "/page")] })).await;
    let checked = download(
        &w,
        json!({ "links": [at(&s, "/page")], "sha256": sha_of_a_bin() }),
    )
    .await;
    assert_eq!(checked.text, page.text);
    assert!(!checked.text.contains("on its own"), "{}", checked.text);
}

// MCP2b: the request id and who acted (spec MCP2b, sections 4.6 and 5).

/// `rdm mcp` in front of `w`'s rdmd, used by an app that calls itself "test-app".
async fn named_app(w: &World) -> RunningService<RoleClient, rmcp::model::ClientConfig> {
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    let link = DaemonLink::new(w.endpoint.clone(), no_spawn());
    tokio::spawn(async move {
        let running = RustdmServer::new(link)
            .with_opener(Arc::new(|| Ok(())))
            .serve(server_end)
            .await
            .unwrap();
        let _ = running.waiting().await;
    });
    let mut info = rmcp::model::ClientConfig::default();
    info.client_info = rmcp::model::Implementation::new("test-app", "1.0");
    info.serve(client_end).await.unwrap()
}

async fn call_as(
    app: &RunningService<RoleClient, rmcp::model::ClientConfig>,
    tool: &str,
    args: Value,
) {
    let params = CallToolRequestParams::new(tool.to_string())
        .with_arguments(args.as_object().cloned().unwrap_or_default());
    let result = app.peer().call_tool(params).await.unwrap();
    assert_ne!(result.is_error, Some(true), "{result:?}");
}

#[tokio::test]
async fn links_in_one_call_share_one_request_id() {
    let w = world().await;
    let s = sites().await;
    download(&w, json!({ "links": [at(&s, "/a.bin"), at(&s, "/b.bin")] })).await;
    let other = TestServer::start(pattern_bytes(1024), Mode::Normal).await;
    download(&w, json!({ "links": [other.url().to_string()] })).await;
    let requests: Vec<_> = w
        .core
        .list_downloads()
        .into_iter()
        .map(|d| d.request.expect("an AI download has a request id"))
        .collect();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0], requests[1]);
    assert_ne!(requests[1], requests[2]);
}

#[tokio::test]
async fn pause_from_the_ai_is_logged_with_its_name() {
    let w = world().await;
    let app = named_app(&w).await;
    let slow = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await;
    call_as(
        &app,
        "download",
        json!({ "links": [slow.url().to_string()] }),
    )
    .await;
    let id = w.core.list_downloads()[0].id.clone();
    call_as(&app, "pause", json!({ "ids": [id] })).await;
    let newest = &w.core.activity_list().entries[0];
    assert_eq!(newest.action, rustdm::ipc::protocol::ActivityAction::Paused);
    assert_eq!(newest.app.as_deref(), Some("test-app"));
}

#[tokio::test]
async fn allow_download_from_the_ai_is_logged_with_its_name() {
    let w = world().await;
    w.core
        .set_defaults(SetDefaultsParams {
            ask_before_ai_downloads: Some(true),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    let app = named_app(&w).await;
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    call_as(
        &app,
        "download",
        json!({ "links": [server.url().to_string()] }),
    )
    .await;
    let id = w.core.list_downloads()[0].id.clone();
    call_as(&app, "allow_download", json!({ "id": id })).await;
    let newest = &w.core.activity_list().entries[0];
    assert_eq!(
        newest.action,
        rustdm::ipc::protocol::ActivityAction::Allowed
    );
    assert_eq!(newest.app.as_deref(), Some("test-app"));
}

#[tokio::test]
async fn a_new_connection_that_only_allows_is_logged_with_its_name() {
    let w = world().await;
    w.core
        .set_defaults(SetDefaultsParams {
            ask_before_ai_downloads: Some(true),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    let first = named_app(&w).await;
    call_as(
        &first,
        "download",
        json!({ "links": [server.url().to_string()] }),
    )
    .await;
    // The app restarts: its next connection only allows.
    let id = w.core.list_downloads()[0].id.clone();
    let again = named_app(&w).await;
    call_as(&again, "allow_download", json!({ "id": id })).await;
    let newest = &w.core.activity_list().entries[0];
    assert_eq!(newest.app.as_deref(), Some("test-app"));
}

#[tokio::test]
async fn a_new_connection_that_only_pauses_is_logged_with_its_name() {
    let w = world().await;
    let slow = TestServer::start(
        pattern_bytes(1024 * 1024),
        Mode::Throttle {
            bytes_per_sec: 64 * 1024,
        },
    )
    .await;
    let first = named_app(&w).await;
    call_as(
        &first,
        "download",
        json!({ "links": [slow.url().to_string()] }),
    )
    .await;
    let id = w.core.list_downloads()[0].id.clone();
    let again = named_app(&w).await;
    call_as(&again, "pause", json!({ "ids": [id] })).await;
    let newest = &w.core.activity_list().entries[0];
    assert_eq!(newest.action, rustdm::ipc::protocol::ActivityAction::Paused);
    assert_eq!(newest.app.as_deref(), Some("test-app"));
}

#[tokio::test]
async fn a_waiting_ai_download_carries_the_size_rdm_mcp_checked() {
    let w = world().await;
    w.core
        .set_defaults(SetDefaultsParams {
            ask_before_ai_downloads: Some(true),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    let app = named_app(&w).await;
    let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
    call_as(
        &app,
        "download",
        json!({ "links": [server.url().to_string()] }),
    )
    .await;
    let waiting = &w.core.list_downloads()[0];
    assert_eq!(
        waiting.status,
        rustdm::ipc::protocol::DownloadStatus::Waiting
    );
    assert_eq!(waiting.total_bytes, Some(4096));
}

fn page_route(body: &str) -> Route {
    Route::ok(body.as_bytes().to_vec()).with_header("Content-Type", "text/html")
}

/// A download page with two parts, a gap, an ad and a menu link.
async fn download_page() -> TestServer {
    let page = r#"<html><head><title>Tool 2.0</title></head><body>
        <a href="/">Home</a>
        <a href="https://ad.doubleclick.net/x">Fast download</a>
        <a href="/f/tool.7z.001">Part 1</a>
        <a href="/f/tool.7z.002">Part 2</a>
        <a href="/f/tool.7z.004">Part 4</a>
        </body></html>"#;
    TestServer::start_routes(vec![
        ("/post".to_string(), page_route(page)),
        ("/f/tool.7z.001".to_string(), Route::ok(pattern_bytes(2048))),
        ("/f/tool.7z.002".to_string(), Route::ok(pattern_bytes(2048))),
        ("/f/tool.7z.004".to_string(), Route::ok(pattern_bytes(100))),
    ])
    .await
}

#[tokio::test]
async fn find_files_lists_a_pages_parts_and_adds_nothing() {
    let w = world().await;
    let s = download_page().await;
    let reply = call(&w.claude, "find_files", json!({ "page": at(&s, "/post") })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply.text.starts_with("\"Tool 2.0\": 3 files."),
        "{}",
        reply.text
    );
    assert!(
        reply
            .text
            .contains("Set tool.7z.*: 3 parts, 4.1 KiB in all; part 3 is not on the page (suggested: the whole set)."),
        "{}",
        reply.text
    );
    assert!(
        reply.text.contains("Left out: 1 ad, 1 other page."),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["sets"][0]["missing"], json!([3]));
    // Claude Code gives the AI only the fields: what to do next is there too,
    // without the list again.
    let next = reply.data["message"].as_str().unwrap();
    assert!(next.contains("call download with"), "{next}");
    assert!(!next.contains("tool.7z.001"), "{next}");
    assert!(w.core.list_downloads().is_empty(), "nothing is added");
}

#[tokio::test]
async fn find_files_never_reads_a_home_network_page() {
    let w = world_with(true).await;
    let s = download_page().await;
    let reply = call(&w.claude, "find_files", json!({ "page": at(&s, "/post") })).await;
    assert!(reply.is_error, "{}", reply.text);
    assert!(reply.text.contains("home network"), "{}", reply.text);
    assert!(s.requests().is_empty(), "{:?}", s.requests());
}

#[tokio::test]
async fn find_files_on_a_file_says_to_download_it_as_it_is() {
    let w = world().await;
    let s = download_page().await;
    let reply = call(
        &w.claude,
        "find_files",
        json!({ "page": at(&s, "/f/tool.7z.001") }),
    )
    .await;
    assert!(reply.is_error, "{}", reply.text);
    assert!(reply.text.contains("not a page"), "{}", reply.text);
}

// What the AI is told for each kind of download page (N1f checks). The
// finding itself is tested in tests/find_*.rs; these check the words.

/// A page whose file sits behind a "Download" button page.
async fn button_page_site() -> TestServer {
    TestServer::start_routes(vec![
        (
            "/post".to_string(),
            page_route(r#"<title>Tool 3</title><a href="/download/7">Download</a>"#),
        ),
        (
            "/download/7".to_string(),
            page_route(r#"<a href="/cdn/tool-3.zip">Click here if it doesn't start</a>"#),
        ),
        ("/cdn/tool-3.zip".to_string(), Route::ok(pattern_bytes(512))),
    ])
    .await
}

/// A paste of two parts, each on a page behind a browser check.
async fn browser_parts_site() -> TestServer {
    let check = || {
        Route::status(403)
            .with_header("cf-mitigated", "challenge")
            .with_header("Content-Type", "text/html")
    };
    TestServer::start_routes(vec![
        (
            "/paste".to_string(),
            page_route(
                r#"<title>Game links</title>
                <a href="/f/aa#Game.part01.rar">part 1</a>
                <a href="/f/bb#Game.part02.rar">part 2</a>"#,
            ),
        ),
        ("/f/aa".to_string(), check()),
        ("/f/bb".to_string(), check()),
    ])
    .await
}

#[tokio::test]
async fn the_ai_is_told_which_page_a_file_behind_a_button_was_on() {
    let w = world().await;
    let s = button_page_site().await;
    let reply = call(&w.claude, "find_files", json!({ "page": at(&s, "/post") })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(reply.text.contains("tool-3.zip, 512 B"), "{}", reply.text);
    assert!(
        reply
            .text
            .contains(&format!(" · found on {}", at(&s, "/download/7"))),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn the_ai_is_told_to_open_parts_behind_a_browser_check_in_the_browser() {
    let w = world().await;
    let s = browser_parts_site().await;
    let reply = call(&w.claude, "find_files", json!({ "page": at(&s, "/paste") })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply
            .text
            .contains("Set Game.part*.rar: 2 parts, each on a page for the browser."),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("open_in_browser"), "{}", reply.text);
}

#[tokio::test]
async fn a_page_with_nothing_tells_the_ai_about_find_files_in_the_browser() {
    let w = world().await;
    let s = TestServer::start_routes(vec![(
        "/empty".to_string(),
        page_route("<title>Loading</title><p>Loading…</p>"),
    )])
    .await;
    let reply = call(&w.claude, "find_files", json!({ "page": at(&s, "/empty") })).await;
    assert!(
        reply.text.contains("Find files on this page"),
        "{}",
        reply.text
    );
}

#[tokio::test]
async fn parts_opened_in_the_browser_are_caught_for_the_ai_that_asked() {
    let w = world().await;
    let s = browser_parts_site().await;
    let paste = at(&s, "/paste");
    call(&w.claude, "find_files", json!({ "page": paste })).await;
    let reply = call(
        &w.claude,
        "open_in_browser",
        json!({ "page": paste, "set": "Game.part*.rar" }),
    )
    .await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(
        reply.text.contains("2 pages of Game.part*.rar"),
        "{}",
        reply.text
    );
    assert!(reply.text.contains("Open the parts"), "{}", reply.text);
    let list = reply.data["id"].as_str().unwrap().to_string();
    let folder = PathBuf::from(reply.data["folder"].as_str().unwrap());
    assert!(folder.starts_with(w.folder.path()), "{folder:?}");

    // The extension opens the pages, and the user presses part 1's button.
    let pages = w
        .core
        .next_parts(rustdm::ipc::protocol::NextPartsParams { id: list, want: 3 })
        .unwrap();
    assert_eq!(pages, [at(&s, "/f/aa"), at(&s, "/f/bb")]);
    let caught = w
        .core
        .add_download(AddDownloadParams {
            url: at(&s, "/cdn/Game.part01.rar"),
            added_by: Some(AddedBy::Browser),
            parts_page: Some(at(&s, "/f/aa")),
            ..AddDownloadParams::default()
        })
        .unwrap();
    assert_eq!(caught.destination, folder, "straight to the set's folder");
    assert!(
        caught.wait_reason.is_none(),
        "no save box: {:?}",
        caught.wait_reason
    );

    let listed = call(&w.claude, "list", json!({})).await;
    assert!(
        listed
            .text
            .contains("Parts in the browser: Game.part*.rar, 1 of 2 caught"),
        "{}",
        listed.text
    );
    assert!(
        listed.text.contains(&caught.id),
        "the part is the AI's: {}",
        listed.text
    );
}

/// A zip with two files, one in a folder.
fn zip_bytes() -> Vec<u8> {
    use std::io::Write;
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("readme.txt", opts).unwrap();
        zip.write_all(b"hello").unwrap();
        zip.start_file("docs/manual.txt", opts).unwrap();
        zip.write_all(b"read me").unwrap();
        zip.finish().unwrap();
    }
    out.into_inner()
}

async fn archives() -> TestServer {
    TestServer::start_routes(vec![
        ("/tool.zip".to_string(), Route::ok(zip_bytes())),
        ("/a.bin".to_string(), Route::ok(pattern_bytes(1024))),
    ])
    .await
}

#[tokio::test]
async fn unpack_puts_a_finished_zip_in_a_new_folder_and_wait_follows_it() {
    let w = world().await;
    let s = archives().await;
    download(&w, json!({ "links": [at(&s, "/tool.zip")] })).await;
    wait_done(&w.core, "dl_1").await;

    let reply = call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    assert!(!reply.is_error, "{}", reply.text);
    assert!(reply.text.contains("Call wait"), "{}", reply.text);
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 10 }),
    )
    .await;
    let folder = w.folder.path().join("tool");
    assert!(
        reply
            .text
            .contains(&format!("unpacked: 2 files in {}", folder.display())),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["downloads"][0]["unpack"]["state"], "done");
    assert_eq!(
        std::fs::read(folder.join("docs").join("manual.txt")).unwrap(),
        b"read me"
    );
    assert!(
        w.folder.path().join("tool.zip").exists(),
        "the archive is kept"
    );

    // Again: a new folder, nothing overwritten.
    call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 10 }),
    )
    .await;
    assert!(reply.text.contains("tool (2)"), "{}", reply.text);
}

#[tokio::test]
async fn unpack_is_remembered_for_a_download_that_is_still_running() {
    let w = world().await;
    let s = TestServer::start(
        zip_bytes(),
        rustdm::testing::Mode::Throttle { bytes_per_sec: 200 },
    )
    .await;
    download(&w, json!({ "links": [at(&s, "/tool.zip")] })).await;
    let reply = call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    assert!(
        reply
            .text
            .contains("unpacks it by itself once it is finished"),
        "{}",
        reply.text
    );
    assert_eq!(reply.data["unpack_when_done"], true);
    // Asked twice, it still does.
    let reply = call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    assert_eq!(reply.data["unpack_when_done"], true);
    wait_done(&w.core, "dl_1").await;
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 10 }),
    )
    .await;
    assert!(reply.text.contains("unpacked: 2 files"), "{}", reply.text);
}

#[tokio::test]
async fn unpack_says_what_is_not_an_archive_or_not_yours() {
    let w = world().await;
    let s = archives().await;
    download(&w, json!({ "links": [at(&s, "/a.bin")] })).await;
    wait_done(&w.core, "dl_1").await;
    let reply = call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    assert!(
        reply.text.contains("a.bin isn't an archive"),
        "{}",
        reply.text
    );

    let users = add(
        &w.core,
        &at(&s, "/tool.zip"),
        None,
        w.folder.path().to_path_buf(),
    );
    let reply = call(&w.claude, "unpack", json!({ "id": users })).await;
    assert!(reply.text.contains("not found"), "{}", reply.text);
}

#[tokio::test]
async fn scan_reports_back_and_the_log_names_both_actions() {
    let w = world().await;
    let s = archives().await;
    download(&w, json!({ "links": [at(&s, "/tool.zip")] })).await;
    wait_done(&w.core, "dl_1").await;
    call(&w.claude, "unpack", json!({ "id": "dl_1" })).await;
    call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 10 }),
    )
    .await;

    let reply = call(&w.claude, "scan", json!({ "id": "dl_1" })).await;
    assert!(!reply.is_error, "{}", reply.text);
    let reply = call(
        &w.claude,
        "wait",
        json!({ "ids": ["dl_1"], "max_seconds": 60 }),
    )
    .await;
    // Whatever this machine has: ClamAV, Defender, or no scanner at all.
    assert!(
        reply.text.contains("virus scan: nothing found") || reply.text.contains("no virus scan:"),
        "{}",
        reply.text
    );
    let actions: Vec<String> = w
        .core
        .activity_list()
        .entries
        .iter()
        .map(|e| {
            serde_json::to_value(&e.action).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(actions.contains(&"unpacked".to_string()), "{actions:?}");
    assert!(actions.contains(&"scanned".to_string()), "{actions:?}");
}

// N1d: later, slower, first, room on the drive, and menu commands.

#[tokio::test]
async fn download_with_a_start_time_waits_and_says_when() {
    let w = world().await;
    let s = sites().await;
    let reply = download(
        &w,
        json!({ "links": [at(&s, "/a.bin")], "start_at": "in 2 hours" }),
    )
    .await;
    assert!(reply.text.contains("starts "), "{}", reply.text);
    let d = w.core.get_status("dl_1").unwrap();
    assert_eq!(d.status, rustdm::ipc::protocol::DownloadStatus::Queued);
    let start = d.schedule.unwrap().start_at.unwrap();
    let ahead = start - rustdm::when::now_unix();
    assert!((7190..=7200).contains(&ahead), "{ahead}");

    let bad = download(
        &w,
        json!({ "links": [at(&s, "/b.bin")], "start_at": "soon" }),
    )
    .await;
    assert!(bad.is_error && bad.text.contains("23:30"), "{}", bad.text);
}

#[tokio::test]
async fn schedule_sets_times_on_its_own_downloads_only() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    let mine = add(
        &w.core,
        &format!("{}?mine", at(&s, "/slow.bin")),
        None,
        tempfile::tempdir().unwrap().keep(),
    );
    let reply = call(
        &w.claude,
        "schedule",
        json!({ "ids": ["dl_1", mine], "start_at": "in 3 hours", "pause_at": "in 5 hours" }),
    )
    .await;
    let lines: Vec<&str> = reply.text.lines().collect();
    assert!(
        lines[0].contains("starts ") && lines[0].contains("pauses "),
        "{}",
        reply.text
    );
    assert_eq!(lines[1], format!("{mine}: not found"));
    assert!(w.core.get_status(&mine).unwrap().schedule.is_none());

    // Leaving both out clears them.
    call(&w.claude, "schedule", json!({ "ids": ["dl_1"] })).await;
    assert!(w.core.get_status("dl_1").unwrap().schedule.is_none());
}

#[tokio::test]
async fn speed_caps_one_download_or_all_for_a_while() {
    let w = world().await;
    let s = slow_file().await;
    download(&w, json!({ "links": [at(&s, "/slow.bin")] })).await;
    let one = call(
        &w.claude,
        "speed",
        json!({ "ids": ["dl_1"], "limit": "500 KB/s", "for_minutes": 30 }),
    )
    .await;
    assert!(
        one.text.contains("capped at 500.0 KiB/s until"),
        "{}",
        one.text
    );
    assert_eq!(
        w.core.get_status("dl_1").unwrap().max_bytes_per_sec,
        500 * 1024
    );

    let all = call(
        &w.claude,
        "speed",
        json!({ "all": true, "limit": "1 MB/s", "for_minutes": 60 }),
    )
    .await;
    assert!(
        all.text
            .contains("All downloads together at 1.0 MiB/s for 1 hour")
            && all.text.contains("goes back to no cap"),
        "{}",
        all.text
    );
    assert_eq!(w.core.limits().max_bytes_per_sec, 1 << 20);

    let neither = call(&w.claude, "speed", json!({ "limit": "1 MB/s" })).await;
    assert!(neither.is_error, "{}", neither.text);
    let slow = call(&w.claude, "speed", json!({ "all": true, "limit": "warp" })).await;
    assert!(slow.is_error, "{}", slow.text);
}

/// The user's own download of the slow file, running or queued.
async fn users_slow_download(w: &World, s: &TestServer) -> String {
    add(
        &w.core,
        &format!("{}?secret=users", at(s, "/slow.bin")),
        None,
        tempfile::tempdir().unwrap().keep(),
    )
}

#[tokio::test]
async fn speed_caps_the_users_download_and_nothing_else_acts_on_it() {
    let w = world().await;
    let s = slow_file().await;
    let mine = users_slow_download(&w, &s).await;
    let folder = w.core.get_status(&mine).unwrap().destination;
    let slowed = call(
        &w.claude,
        "speed",
        json!({ "ids": [mine], "limit": "500 KB/s" }),
    )
    .await;
    assert!(slowed.text.starts_with(&mine), "{}", slowed.text);
    assert!(!slowed.text.contains("not found"), "{}", slowed.text);
    assert_eq!(
        w.core.get_status(&mine).unwrap().max_bytes_per_sec,
        500 * 1024
    );
    let all = format!("{}{}", slowed.text, slowed.data);
    assert!(!all.contains("secret"), "the link is not shown: {all}");
    let folder = folder.parent().unwrap().file_name().unwrap();
    assert!(
        !all.contains(folder.to_str().unwrap()),
        "the folder is not shown: {all}"
    );

    for tool in ["pause", "resume", "cancel", "schedule", "status"] {
        let reply = call(&w.claude, tool, json!({ "ids": [mine] })).await;
        assert_eq!(reply.text, format!("{mine}: not found"), "{tool}");
    }
}

#[tokio::test]
async fn an_ai_that_takes_its_cap_off_gives_back_the_users_own() {
    let w = world().await;
    let s = slow_file().await;
    let mine = users_slow_download(&w, &s).await;
    let set_by_user = |bps| {
        w.core
            .set_download_speed(SetDownloadSpeedParams {
                id: mine.clone(),
                max_bytes_per_sec: bps,
                for_secs: None,
                by: None,
                ai_app: None,
            })
            .unwrap()
    };
    let cap = || w.core.get_status(&mine).unwrap().max_bytes_per_sec;
    let ask = |limit: &'static str| {
        let args = json!({ "ids": [mine], "limit": limit });
        call(&w.claude, "speed", args)
    };

    set_by_user(800 * 1024);
    ask("500 KB/s").await;
    ask("200 KB/s").await;
    assert_eq!(cap(), 200 * 1024);
    ask("off").await;
    assert_eq!(cap(), 800 * 1024);
    // With no cap of its own in place, it takes off the user's, as asked.
    ask("off").await;
    assert_eq!(cap(), 0);

    // What the user sets in between is the user's own from then on.
    ask("200 KB/s").await;
    set_by_user(900 * 1024);
    ask("off").await;
    assert_eq!(cap(), 0);
}

#[tokio::test]
async fn the_users_cap_for_all_downloads_comes_back_too() {
    let w = world().await;
    let limits = SetLimitsParams {
        max_bytes_per_sec: Some(2 * 1024 * 1024),
        ..Default::default()
    };
    w.core.set_limits(limits).unwrap();
    call(&w.claude, "speed", json!({ "all": true, "limit": "500K" })).await;
    assert_eq!(w.core.limits().max_bytes_per_sec, 500 * 1024);
    let off = call(&w.claude, "speed", json!({ "all": true, "limit": "off" })).await;
    assert_eq!(w.core.limits().max_bytes_per_sec, 2 * 1024 * 1024);
    assert!(off.text.contains("2.0 MiB/s"), "{}", off.text);
}

#[tokio::test]
async fn list_names_the_users_unfinished_downloads_apart_from_its_own() {
    let w = world().await;
    let s = slow_file().await;
    let mine = users_slow_download(&w, &s).await;
    let reply = call(&w.claude, "list", json!({})).await;
    assert_eq!(reply.data["downloads"], json!([]));
    assert_eq!(reply.data["users_downloads"][0]["id"], json!(mine));
    assert!(reply.data["users_downloads"][0].get("path").is_none());
    assert!(
        reply.text.contains("only change their speed"),
        "{}",
        reply.text
    );

    w.core.pause_download(&mine).unwrap();
    let paused = call(&w.claude, "list", json!({})).await;
    assert_eq!(paused.data["users_downloads"], json!([]));
}

#[tokio::test]
async fn with_the_switch_off_the_users_downloads_are_out_of_reach() {
    let w = world().await;
    assert!(w.core.get_defaults().ai_slows_any_download, "on at first");
    w.core
        .set_defaults(SetDefaultsParams {
            ai_slows_any_download: Some(false),
            ..SetDefaultsParams::default()
        })
        .unwrap();
    let s = slow_file().await;
    let mine = users_slow_download(&w, &s).await;
    let reply = call(
        &w.claude,
        "speed",
        json!({ "ids": [mine], "limit": "500 KB/s" }),
    )
    .await;
    assert_eq!(reply.text, format!("{mine}: not found"));
    assert_eq!(w.core.get_status(&mine).unwrap().max_bytes_per_sec, 0);
    let list = call(&w.claude, "list", json!({})).await;
    assert_eq!(list.text, "You have not added any downloads yet.");
}

#[tokio::test]
async fn move_first_puts_its_downloads_at_the_front_in_order() {
    let w = world().await;
    let s = slow_file().await;
    let links: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|n| format!("{}?{n}", at(&s, "/slow.bin")))
        .collect();
    download(&w, json!({ "links": links })).await;
    let reply = call(&w.claude, "move_first", json!({ "ids": ["dl_3", "dl_2"] })).await;
    assert!(
        reply.text.starts_with("Moved to the front"),
        "{}",
        reply.text
    );
    let order: Vec<String> = w.core.list_downloads().into_iter().map(|d| d.id).collect();
    assert_eq!(order, ["dl_3", "dl_2", "dl_1"]);
}

#[tokio::test]
async fn the_menu_offers_five_ready_requests() {
    let w = world().await;
    let prompts = w.claude.peer().list_all_prompts().await.unwrap();
    let mut names: Vec<String> = prompts.iter().map(|p| p.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "download_from_page",
            "download_later",
            "my_downloads",
            "slow_down",
            "unpack_and_scan"
        ]
    );
    let mut args = serde_json::Map::new();
    args.insert("links".into(), json!("https://example.com/a.iso"));
    let got = w
        .claude
        .peer()
        .get_prompt(rmcp::model::GetPromptRequestParams::new("download_later").with_arguments(args))
        .await
        .unwrap();
    let text = serde_json::to_string(&got.messages).unwrap();
    assert!(
        text.contains("starting at 02:00") && text.contains("https://example.com/a.iso"),
        "{text}"
    );
}
