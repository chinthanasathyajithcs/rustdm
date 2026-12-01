//! `rdm mcp` as Claude sees it (spec MCP1, section 5): an MCP client talks to
//! the server in-process, with a real rdmd core behind a test pipe.

use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use rustdm::daemon::queue_store::QueueStore;
use rustdm::daemon::{DaemonCore, DaemonServer};
use rustdm::ipc::protocol::{AddDownloadParams, AddedBy, SetDefaultsParams};
use rustdm::ipc::transport::IpcEndpoint;
use rustdm::mcp::link::{DaemonLink, Spawn};
use rustdm::mcp::tools::RustdmServer;
use rustdm::testing::{pattern_bytes, Mode, TestServer};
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
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let core = DaemonCore::with_store(QueueStore::in_dir(data.path()))
        .unwrap()
        .allowing_local_network();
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
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let running = RustdmServer::new(link).serve(server_end).await.unwrap();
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
            .starts_with("rustdm's background service couldn't start ("),
        "{}",
        reply.text
    );
    assert!(
        reply
            .text
            .ends_with("Ask the user to run `rdm daemon start`."),
        "{}",
        reply.text
    );
}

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
