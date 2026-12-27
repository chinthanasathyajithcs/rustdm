//! The host's main loop: read a request frame, ask `rdmd`, write a reply frame.
//! Only the requests in `HostRequest` reach the daemon; only `add` may start it.

use crate::browsers::files::fingerprint;
use crate::browsers::Browser;
use crate::daemon::launch::{daemon_exe_path, spawn_detached};
use crate::ipc::client::{connect_or_spawn, ClientError, DaemonClient};
use crate::ipc::protocol::{
    AddDownloadParams, AddedBy, ChooseQualityParams, DownloadStatus, DownloadSummary, LookUpParams,
    LookUpResult, PlaceParams, WaitReason, CODE_DOWNLOAD_NOT_FOUND, CODE_DUPLICATE_DOWNLOAD,
    CODE_INVALID_PARAMS, CODE_LOOKUP_FAILED,
};
use crate::ipc::transport::IpcEndpoint;
use crate::nmhost::frame::{read_frame, write_frame, FrameError};
use crate::nmhost::message::{
    add_params, check_download_id, HostErrorKind, HostReply, HostRequest, PROTOCOL_VERSION,
};
use crate::request_context::RequestContext;
use crate::video::VideoChoice;
use serde_json::{json, Map, Value};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

/// How long one request may take, including starting the daemon.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `add` waits for a daemon it started to begin listening: less than
/// `REQUEST_TIMEOUT`, which leaves time for the request itself.
pub(super) const SPAWN_TIMEOUT: Duration = Duration::from_secs(8);

/// Where this machine's named pipes live.
const LOCAL_PIPE_PREFIX: &str = r"\\.\pipe\";

/// A daemon endpoint given by the environment (tests only). A Windows pipe
/// name must be on this machine: `\\server\pipe\x` would open a pipe on
/// another computer.
pub fn endpoint_from_override(raw: &str) -> Result<IpcEndpoint, String> {
    require_local(IpcEndpoint::from_arg(raw))
}

fn require_local(endpoint: IpcEndpoint) -> Result<IpcEndpoint, String> {
    match &endpoint {
        IpcEndpoint::NamedPipe(name) if !name.starts_with(LOCAL_PIPE_PREFIX) => {
            Err("endpoint must be a local pipe".to_string())
        }
        _ => Ok(endpoint),
    }
}

/// Who started this host.
#[derive(Debug, Default)]
pub struct Caller {
    /// The browser, when rustdm knows it.
    pub browser: Option<Browser>,
    /// The extension's folder, when it is the one that comes with rustdm.
    pub bundled: Option<PathBuf>,
}

/// Serve requests until the browser closes the input. Starts `rdmd` from the
/// folder this program is in when an `add` finds none running.
pub async fn run_host<R, W>(
    reader: &mut R,
    writer: &mut W,
    endpoint: &IpcEndpoint,
    caller: &Caller,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let spawn = || spawn_detached(&daemon_exe_path()?, endpoint);
    serve(reader, writer, endpoint, spawn, REQUEST_TIMEOUT, caller).await
}

/// `run_host` with the way to start the daemon supplied by the caller.
pub async fn run_host_with<R, W, S>(
    reader: &mut R,
    writer: &mut W,
    endpoint: &IpcEndpoint,
    spawn: S,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    S: Fn() -> io::Result<Option<Child>>,
{
    run_host_timed(reader, writer, endpoint, spawn, REQUEST_TIMEOUT).await
}

/// `run_host_with` with the per-request time limit supplied too (tests use a short one).
pub async fn run_host_timed<R, W, S>(
    reader: &mut R,
    writer: &mut W,
    endpoint: &IpcEndpoint,
    spawn: S,
    request_timeout: Duration,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    S: Fn() -> io::Result<Option<Child>>,
{
    let caller = Caller::default();
    serve(reader, writer, endpoint, spawn, request_timeout, &caller).await
}

async fn serve<R, W, S>(
    reader: &mut R,
    writer: &mut W,
    endpoint: &IpcEndpoint,
    spawn: S,
    request_timeout: Duration,
    caller: &Caller,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    S: Fn() -> io::Result<Option<Child>>,
{
    loop {
        let reply = match read_frame(reader).await {
            Ok(None) => return Ok(()),
            Ok(Some(bytes)) => answer(&bytes, endpoint, &spawn, request_timeout, caller).await,
            Err(FrameError::TooLarge(len)) => {
                // The oversized body is still unread, so the stream cannot be
                // trusted past this point: say so and stop.
                let reply = HostReply::failure(
                    None,
                    HostErrorKind::TooLarge,
                    None,
                    format!("message of {len} bytes is too large"),
                );
                send(writer, &reply).await?;
                return Ok(());
            }
            Err(FrameError::Truncated) => {
                tracing::warn!("the browser closed the input in the middle of a message");
                return Ok(());
            }
            Err(FrameError::Io(e)) => return Err(e),
        };
        send(writer, &reply).await?;
    }
}

async fn send<W: AsyncWrite + Unpin>(writer: &mut W, reply: &HostReply) -> io::Result<()> {
    match write_frame(writer, &reply.to_bytes()).await {
        Ok(()) => Ok(()),
        Err(FrameError::Io(e)) => Err(e),
        Err(other) => Err(io::Error::other(other)),
    }
}

async fn answer<S: Fn() -> io::Result<Option<Child>>>(
    bytes: &[u8],
    endpoint: &IpcEndpoint,
    spawn: &S,
    request_timeout: Duration,
    caller: &Caller,
) -> HostReply {
    let request = match HostRequest::parse(bytes) {
        Ok(request) => request,
        Err((id, message)) => {
            return HostReply::failure(id, HostErrorKind::Invalid, None, message);
        }
    };
    let id = request.id();
    let limit = time_limit(&request, request_timeout);
    match tokio::time::timeout(limit, handle(request, endpoint, spawn, caller)).await {
        Ok(reply) => reply,
        // Giving up does not undo an `add` the daemon is already acting on: it
        // may still finish after this reply, and the browser then fetches the
        // file too. The daemon's duplicate check is what limits the damage.
        Err(_) => HostReply::failure(
            Some(id),
            HostErrorKind::Timeout,
            None,
            "rustdm did not answer in time",
        ),
    }
}

/// A lookup waits on yt-dlp, which can take far longer than other requests:
/// it gets this many times the usual limit (60 s instead of 10 s).
const LOOK_UP_TIMES: u32 = 6;

/// How long `request` may take before the browser is told rdmd did not answer.
fn time_limit(request: &HostRequest, usual: Duration) -> Duration {
    match request {
        HostRequest::LookUp { .. } => usual * LOOK_UP_TIMES,
        _ => usual,
    }
}

async fn handle<S: Fn() -> io::Result<Option<Child>>>(
    request: HostRequest,
    endpoint: &IpcEndpoint,
    spawn: &S,
    caller: &Caller,
) -> HostReply {
    let from = caller.browser;
    match request {
        HostRequest::Ping { id } => ping(id, endpoint, caller.bundled.as_deref()).await,
        HostRequest::Add {
            id,
            url,
            filename,
            context,
            choice_id,
            page,
            size,
            parts_page,
        } => {
            let params = AddDownloadParams {
                size_hint: size,
                parts_page,
                from_browser: from,
                ..add_params(
                    &url,
                    filename.as_deref(),
                    context.as_ref(),
                    choice_id.as_deref(),
                    page,
                )
            };
            add(id, params, endpoint, spawn).await
        }
        HostRequest::LookUp { id, url, context } => look_up(id, url, context, endpoint).await,
        HostRequest::Status { id, download_id } => status(id, &download_id, endpoint).await,
        HostRequest::ChooseQuality {
            id,
            download_id,
            choice_id,
        } => choose_quality(id, &download_id, &choice_id, endpoint).await,
        HostRequest::List { id } => super::panel::list(id, from, endpoint).await,
        HostRequest::PauseAll { id } => super::panel::pause_all(id, from, endpoint, true).await,
        HostRequest::ResumeAll { id } => super::panel::pause_all(id, from, endpoint, false).await,
        HostRequest::Open { id } => super::panel::open(id, endpoint).await,
        HostRequest::PartsNext { id, list, want } => {
            super::panel::parts_next(id, &list, want, endpoint).await
        }
        HostRequest::FindFiles { id, url, seen } => {
            super::panel::find_files(id, &url, seen, endpoint, spawn).await
        }
    }
}

/// Report the host and daemon versions, and to the extension that comes with
/// rustdm which files it has on disk. Never starts the daemon.
async fn ping(id: u64, endpoint: &IpcEndpoint, bundled: Option<&Path>) -> HostReply {
    let version = match DaemonClient::connect(endpoint).await {
        Ok(mut client) => client.ping().await.ok().map(|ping| ping.version),
        Err(_) => None,
    };
    let mut result = json!({
        "host_version": crate::VERSION,
        "protocol": PROTOCOL_VERSION,
        "daemon": { "running": version.is_some(), "version": version },
    });
    match bundled.map(fingerprint) {
        Some(Ok(files)) => result["extension_files"] = json!(files),
        Some(Err(e)) => tracing::warn!("couldn't read the extension's files: {e}"),
        None => {}
    }
    HostReply::success(id, result)
}

async fn add<S: Fn() -> io::Result<Option<Child>>>(
    id: u64,
    params: AddDownloadParams,
    endpoint: &IpcEndpoint,
    spawn: &S,
) -> HostReply {
    let url = params.url.clone();
    let outcome = async {
        let mut client = connect_or_spawn(endpoint, spawn, SPAWN_TIMEOUT).await?;
        client.add(params).await
    }
    .await;
    match outcome {
        Ok(summary) => {
            let mut result = json!({ "download_id": summary.id, "filename": summary.filename });
            if summary.wait_reason == Some(WaitReason::ChooseFolder) {
                match show_dashboard(endpoint).await {
                    Ok(()) => result["choose_folder"] = json!(true),
                    Err(e) => {
                        tracing::warn!("could not open the dashboard: {e}");
                        save_without_asking(&summary, endpoint).await;
                    }
                }
            }
            HostReply::success(id, result)
        }
        Err(e) => {
            let reply = failure_for(id, e);
            log_failure(&url, &reply);
            reply
        }
    }
}

/// A download waits for the user to pick its folder: open the dashboard,
/// which asks, unless one is open already (it asks there and comes forward).
async fn show_dashboard(endpoint: &IpcEndpoint) -> io::Result<()> {
    let Ok(mut client) = DaemonClient::connect(endpoint).await else {
        return Ok(());
    };
    if client.ping().await.is_ok_and(|p| p.dashboards > 0) {
        crate::tui::window::let_others_forward();
        return Ok(());
    }
    let rdm = std::env::current_exe()?.with_file_name(RDM_EXE);
    crate::mcp::open_dashboard(&rdm, endpoint)
}

/// No window can ask where to save it (there is no terminal program), so it
/// goes where it would have been offered to go instead of waiting unseen.
async fn save_without_asking(summary: &DownloadSummary, endpoint: &IpcEndpoint) {
    let place = PlaceParams {
        id: summary.id.clone(),
        folder: summary.destination.clone(),
        filename: None,
        connections: None,
        max_bytes_per_sec: None,
        remember: false,
    };
    let placed = async {
        let mut client = DaemonClient::connect(endpoint).await?;
        client.place(place).await
    };
    if let Err(e) = placed.await {
        tracing::warn!("{} still waits for its folder: {e}", summary.id);
    }
}

/// `rdm`, beside the browser host in rustdm's folder.
pub(super) const RDM_EXE: &str = if cfg!(windows) { "rdm.exe" } else { "rdm" };

/// Look a video up before the click (spec 1f). Never starts the daemon: a
/// pointer resting on a video is not a request to run rustdm.
async fn look_up(
    id: u64,
    url: String,
    context: Option<RequestContext>,
    endpoint: &IpcEndpoint,
) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    match client.look_up(LookUpParams { url, context }).await {
        Ok(found) => look_up_reply(id, &found),
        Err(e) => look_up_failure(id, e),
    }
}

fn look_up_reply(id: u64, found: &LookUpResult) -> HostReply {
    let mut out = Map::new();
    out.insert("title".into(), json!(found.title));
    if let Some(secs) = found.duration_secs {
        out.insert("duration_secs".into(), json!(secs));
    }
    let choices = found.choices.iter().map(trimmed_choice).collect();
    out.insert("choices".into(), Value::Array(choices));
    out.insert("default".into(), json!(found.default));
    HostReply::success(id, Value::Object(out))
}

/// A lookup that found nothing says why in plain words, unless the words
/// name a link or a path.
fn look_up_failure(id: u64, error: ClientError) -> HostReply {
    match error {
        ClientError::Rpc(rpc) if rpc.code == CODE_LOOKUP_FAILED => HostReply::failure(
            Some(id),
            HostErrorKind::LookupFailed,
            Some(rpc.code),
            safe_error(&rpc.message),
        ),
        other => failure_for(id, other),
    }
}

/// The one answer for a download that is missing or was not added by the
/// browser, so the browser cannot tell other downloads exist.
const NOT_FOUND: &str = "rustdm has no such download from this browser";

/// Shown instead of a failure message that names a link or a path on this
/// computer: the browser must not learn either (spec 1d, 4.3).
const HIDDEN_ERROR: &str = "The download failed. rustdm shows the details.";

/// How a download the browser added is doing. Never starts the daemon.
async fn status(id: u64, download_id: &str, endpoint: &IpcEndpoint) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    match browser_download(&mut client, download_id).await {
        Ok(summary) => HostReply::success(id, trimmed_status(&summary)),
        Err(reply) => reply.with_id(id),
    }
}

/// Pick the quality of a download the browser added. Never starts the daemon.
async fn choose_quality(
    id: u64,
    download_id: &str,
    choice_id: &str,
    endpoint: &IpcEndpoint,
) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    if let Err(reply) = browser_download(&mut client, download_id).await {
        return reply.with_id(id);
    }
    let params = ChooseQualityParams {
        id: download_id.to_string(),
        choice_id: choice_id.to_string(),
        destination: None,
        filename: None,
        remember: false,
    };
    match client.choose_quality(params).await {
        Ok(summary) => HostReply::success(id, trimmed_status(&summary)),
        // Not waiting for a quality any more, or no such choice: the daemon's
        // words say which (spec 1d, 4.2).
        Err(ClientError::Rpc(rpc)) => HostReply::failure(
            Some(id),
            HostErrorKind::Rejected,
            Some(rpc.code),
            rpc.message,
        ),
        Err(e) => failure_for(id, e),
    }
}

/// The download, when it is there and the browser added it; else the reply
/// to send (with no id yet).
async fn browser_download(
    client: &mut DaemonClient,
    download_id: &str,
) -> Result<DownloadSummary, HostReply> {
    let not_found = || HostReply::failure(None, HostErrorKind::NotFound, None, NOT_FOUND);
    match client.status(download_id).await {
        Ok(summary) if summary.added_by == Some(AddedBy::Browser) => Ok(summary),
        Ok(_) => Err(not_found()),
        Err(ClientError::Rpc(rpc)) if rpc.code == CODE_DOWNLOAD_NOT_FOUND => Err(not_found()),
        Err(e) => Err(failure_for(0, e)),
    }
}

/// What the browser may know of a download: no folder, path, link, cookie or
/// stream, and nothing about any other download.
pub(super) fn trimmed_status(summary: &DownloadSummary) -> Value {
    let mut out = Map::new();
    out.insert("download_id".into(), json!(summary.id));
    out.insert("status".into(), json!(summary.status));
    out.insert("filename".into(), json!(summary.filename));
    if let Some(total) = summary.total_bytes.filter(|&t| t > 0) {
        out.insert(
            "progress".into(),
            json!((summary.downloaded_bytes as f64 / total as f64).min(1.0)),
        );
    }
    if let Some(video) = &summary.video {
        let choices: Vec<Value> = video.choices.iter().map(trimmed_choice).collect();
        let mut v = Map::new();
        v.insert("title".into(), json!(video.title));
        if let Some(secs) = video.duration_secs {
            v.insert("duration_secs".into(), json!(secs));
        }
        v.insert("choices".into(), Value::Array(choices));
        if let Some(default) = video.default {
            v.insert("default".into(), json!(default));
        }
        if let Some(chosen) = &video.chosen {
            v.insert(
                "chosen".into(),
                json!({"label": chosen.label, "container": chosen.container.label()}),
            );
        }
        out.insert("video".into(), Value::Object(v));
    }
    if summary.status == DownloadStatus::Failed {
        if let Some(error) = &summary.error_message {
            out.insert("error".into(), json!(safe_error(error)));
        }
    }
    Value::Object(out)
}

/// A quality as the browser may see it: no stream, format or link.
/// A field that is not known is left out rather than sent as null.
fn trimmed_choice(c: &VideoChoice) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(c.id));
    out.insert("label".into(), json!(c.label));
    out.insert("container".into(), json!(c.container.label()));
    if let Some(height) = c.height {
        out.insert("height".into(), json!(height));
    }
    if let Some(size) = c.size_bytes {
        out.insert("size_bytes".into(), json!(size));
    }
    out.insert("size_is_estimate".into(), json!(c.size_is_estimate));
    Value::Object(out)
}

/// `message`, unless it names a link or a path on this computer.
fn safe_error(message: &str) -> &str {
    let names_a_place = message.contains("://")
        || message.split_whitespace().any(|word| {
            let word = word.trim_start_matches(['(', '"', '\'']);
            word.starts_with('/')
                || word.starts_with("~/")
                || word.starts_with("\\\\")
                || word.as_bytes().get(1..3) == Some(b":\\")
        });
    if names_a_place {
        HIDDEN_ERROR
    } else {
        message
    }
}

/// Log a refused hand-off: the host name, the error kind and the daemon's code
/// only. Messages can carry the whole URL (which can hold tokens), and cookies
/// are never logged. A duplicate is routine, so it is not a warning.
fn log_failure(url: &str, reply: &HostReply) {
    let Some(error) = &reply.error else { return };
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "?".to_string());
    if error.kind == HostErrorKind::Duplicate {
        tracing::debug!(%host, "download already known to rdmd");
    } else {
        tracing::warn!(%host, kind = ?error.kind, code = ?error.code, "could not hand the download to rdmd");
    }
}

pub(super) fn failure_for(id: u64, error: ClientError) -> HostReply {
    let id = Some(id);
    match error {
        ClientError::NotRunning => {
            HostReply::failure(id, HostErrorKind::NotRunning, None, error.to_string())
        }
        ClientError::Spawn(_) | ClientError::SpawnTimeout(_) => {
            HostReply::failure(id, HostErrorKind::SpawnFailed, None, error.to_string())
        }
        ClientError::Rpc(rpc) => {
            let kind = match rpc.code {
                CODE_DUPLICATE_DOWNLOAD => HostErrorKind::Duplicate,
                CODE_INVALID_PARAMS => HostErrorKind::Invalid,
                _ => HostErrorKind::Rejected,
            };
            let existing_id = (kind == HostErrorKind::Duplicate)
                .then(|| rpc.data.as_ref()?.get("existing_id")?.as_str())
                .flatten()
                .filter(|existing| check_download_id(existing).is_ok())
                .map(str::to_string);
            let mut reply = HostReply::failure(id, kind, Some(rpc.code), rpc.message);
            if let Some(error) = reply.error.as_mut() {
                error.existing_id = existing_id;
            }
            reply
        }
        other => HostReply::failure(id, HostErrorKind::Rejected, None, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{AddedBy, RpcError, VideoSummary};
    use crate::video::{ChosenQuality, Container, StreamKind, StreamPick, VideoChoice};
    use serde_json::Value;

    /// The extension lets the browser download when no answer comes in time.
    /// An answer after that would bring the file twice.
    #[test]
    fn the_browser_hears_back_before_it_stops_waiting() {
        let js = include_str!("../../extension/lib/native.js");
        let limit = js
            .lines()
            .find_map(|l| l.strip_prefix("export const DEFAULT_TIMEOUT_MS = "))
            .map(|ms| ms.trim_end_matches(';').replace('_', ""))
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
            .expect("the extension's limit");
        assert!(SPAWN_TIMEOUT < REQUEST_TIMEOUT);
        assert!(REQUEST_TIMEOUT < limit);
    }

    async fn replies_to(frames: &[&[u8]]) -> Vec<Value> {
        let mut input = Vec::new();
        for frame in frames {
            write_frame(&mut input, frame).await.unwrap();
        }
        let mut output = Vec::new();
        let endpoint = IpcEndpoint::test_endpoint("relay_unit");
        run_host_with(&mut &input[..], &mut output, &endpoint, || {
            Err(io::Error::other("no daemon in unit tests"))
        })
        .await
        .unwrap();
        let mut replies = Vec::new();
        let mut rest = &output[..];
        while let Some(body) = read_frame(&mut rest).await.unwrap() {
            replies.push(serde_json::from_slice(&body).unwrap());
        }
        replies
    }

    #[tokio::test]
    async fn ping_works_without_a_daemon_and_does_not_start_one() {
        let replies = replies_to(&[br#"{"type":"ping","id":1}"#]).await;
        assert_eq!(replies.len(), 1);
        let reply = &replies[0];
        assert_eq!(reply["id"], 1);
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["result"]["protocol"], PROTOCOL_VERSION);
        assert_eq!(reply["result"]["daemon"]["running"], false);
        assert!(reply["result"].get("extension_files").is_none());
    }

    #[tokio::test]
    async fn the_bundled_extension_hears_which_files_are_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manifest.json"), "{}").unwrap();
        let endpoint = IpcEndpoint::test_endpoint("relay_files");
        let reply = ping(1, &endpoint, Some(dir.path())).await;
        let result = reply.result.unwrap();
        assert_eq!(
            result["extension_files"],
            json!(fingerprint(dir.path()).unwrap())
        );
        // Files that can't be read are no reason to refuse.
        let gone = ping(2, &endpoint, Some(&dir.path().join("gone"))).await;
        assert!(gone.result.unwrap().get("extension_files").is_none());
    }

    #[tokio::test]
    async fn bad_requests_get_an_invalid_reply_and_the_loop_continues() {
        let replies = replies_to(&[
            br#"{"type":"shutdown","id":4}"#,
            b"not json",
            br#"{"type":"add","id":5,"url":"file:///etc/passwd"}"#,
            br#"{"type":"ping","id":6}"#,
        ])
        .await;
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["id"], 4);
        assert_eq!(replies[0]["error"]["kind"], "invalid");
        assert_eq!(replies[1]["id"], Value::Null);
        assert_eq!(replies[2]["id"], 5);
        assert_eq!(replies[2]["error"]["kind"], "invalid");
        assert_eq!(replies[3]["ok"], true);
    }

    #[tokio::test]
    async fn an_add_with_no_daemon_and_no_way_to_start_one_reports_spawn_failed() {
        let replies =
            replies_to(&[br#"{"type":"add","id":8,"url":"https://example.com/x"}"#]).await;
        assert_eq!(replies[0]["id"], 8);
        assert_eq!(replies[0]["error"]["kind"], "spawn_failed");
    }

    #[tokio::test]
    async fn a_daemon_that_never_starts_listening_ends_in_a_timeout_reply() {
        let mut input = Vec::new();
        write_frame(
            &mut input,
            br#"{"type":"add","id":4,"url":"https://example.com/x"}"#,
        )
        .await
        .unwrap();
        let mut output = Vec::new();
        let endpoint = IpcEndpoint::test_endpoint("relay_slow");
        let started = std::time::Instant::now();
        // The "daemon" starts fine but never listens, so the add keeps waiting.
        run_host_timed(
            &mut &input[..],
            &mut output,
            &endpoint,
            || Ok(None),
            Duration::from_millis(100),
        )
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        let body = read_frame(&mut &output[..]).await.unwrap().unwrap();
        let reply: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["id"], 4);
        assert_eq!(reply["error"]["kind"], "timeout");
    }

    #[test]
    fn only_local_endpoints_are_accepted_from_the_environment() {
        let pipe = |name: &str| IpcEndpoint::NamedPipe(name.to_string());
        assert!(require_local(pipe(r"\\.\pipe\rustdm_test")).is_ok());
        assert!(require_local(pipe(r"\\server\pipe\rustdm")).is_err());
        assert!(require_local(pipe(r"\\?\UNC\server\pipe\x")).is_err());
        assert!(require_local(pipe("rustdm")).is_err());
        assert!(require_local(IpcEndpoint::UnixSocket("/tmp/a.sock".into())).is_ok());
        #[cfg(windows)]
        {
            assert!(endpoint_from_override("rustdm_test").is_ok());
            assert!(endpoint_from_override(r"\\server\pipe\rustdm").is_err());
        }
    }

    #[tokio::test]
    async fn an_oversized_frame_gets_one_reply_and_ends_the_loop() {
        let mut input = ((crate::nmhost::frame::MAX_FRAME_BYTES + 1) as u32)
            .to_ne_bytes()
            .to_vec();
        write_frame(&mut input, br#"{"type":"ping","id":1}"#)
            .await
            .unwrap();
        let mut output = Vec::new();
        let endpoint = IpcEndpoint::test_endpoint("relay_unit");
        run_host_with(&mut &input[..], &mut output, &endpoint, || Ok(None))
            .await
            .unwrap();
        let mut rest = &output[..];
        let body = read_frame(&mut rest).await.unwrap().unwrap();
        let reply: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["error"]["kind"], "too_large");
        assert!(read_frame(&mut rest).await.unwrap().is_none());
    }

    #[test]
    fn daemon_refusals_map_to_their_kinds() {
        let duplicate = failure_for(
            2,
            ClientError::Rpc(RpcError::duplicate_download(
                "https://example.com/x",
                "dl_1",
            )),
        );
        assert_eq!(
            duplicate.error.as_ref().unwrap().kind,
            HostErrorKind::Duplicate
        );
        assert_eq!(
            duplicate.error.as_ref().unwrap().code,
            Some(CODE_DUPLICATE_DOWNLOAD)
        );

        let invalid = failure_for(2, ClientError::Rpc(RpcError::invalid_params("bad")));
        assert_eq!(invalid.error.unwrap().kind, HostErrorKind::Invalid);

        let other = failure_for(2, ClientError::Rpc(RpcError::daemon_shutting_down()));
        assert_eq!(other.error.unwrap().kind, HostErrorKind::Rejected);

        let gone = failure_for(2, ClientError::NotRunning);
        assert_eq!(gone.error.unwrap().kind, HostErrorKind::NotRunning);
    }

    fn summary(status: DownloadStatus) -> DownloadSummary {
        DownloadSummary {
            id: "dl_1".to_string(),
            url: "https://e.com/watch?v=x".to_string(),
            destination: std::path::PathBuf::from("/home/u/Downloads/x.mp4"),
            filename: "Angel One.mp4".to_string(),
            status,
            downloaded_bytes: 50,
            total_bytes: Some(200),
            speed_bps: 0,
            eta_secs: None,
            error_message: None,
            max_bytes_per_sec: 0,
            video: None,
            step: None,
            added_by: Some(AddedBy::Browser),
            wait_reason: None,
            ..Default::default()
        }
    }

    fn choosing_video() -> VideoSummary {
        VideoSummary {
            title: "Angel One".to_string(),
            duration_secs: Some(60),
            choices: vec![VideoChoice {
                id: "1080-mp4".to_string(),
                label: "1080p".to_string(),
                container: Container::Mp4,
                height: Some(1080),
                size_bytes: Some(40_000_000),
                size_is_estimate: true,
                streams: vec![StreamPick {
                    format_id: "fmt-137-secret".to_string(),
                    kind: StreamKind::Video,
                    ext: "mp4".to_string(),
                }],
            }],
            default: Some(0),
            chosen: None,
            size_is_estimate: true,
        }
    }

    #[test]
    fn status_of_a_browser_download_is_trimmed() {
        let mut row = summary(DownloadStatus::Choosing);
        row.video = Some(choosing_video());

        let reply = trimmed_status(&row);

        assert_eq!(reply["download_id"], "dl_1");
        assert_eq!(reply["status"], "choosing");
        assert_eq!(reply["filename"], "Angel One.mp4");
        assert_eq!(reply["video"]["title"], "Angel One");
        assert_eq!(reply["video"]["duration_secs"], 60);
        assert_eq!(reply["video"]["default"], 0);
        let choice = &reply["video"]["choices"][0];
        assert_eq!(choice["id"], "1080-mp4");
        assert_eq!(choice["label"], "1080p");
        assert_eq!(choice["container"], "MP4");
        assert_eq!(choice["height"], 1080);
        assert_eq!(choice["size_bytes"], 40_000_000);
        assert_eq!(choice["size_is_estimate"], true);
        let text = reply.to_string();
        for leak in [
            "http",
            "/home/",
            "fmt-137-secret",
            "streams",
            "destination",
            "\"url\"",
        ] {
            assert!(!text.contains(leak), "{leak} leaked: {text}");
        }
    }

    #[test]
    fn a_chosen_quality_and_an_error_are_reported() {
        let mut row = summary(DownloadStatus::Failed);
        let mut video = choosing_video();
        video.choices.clear();
        video.chosen = Some(ChosenQuality {
            label: "720p".to_string(),
            container: Container::Webm,
            choice_id: "720-webm".to_string(),
        });
        row.video = Some(video);
        row.error_message = Some("The site refused the video.".to_string());

        let reply = trimmed_status(&row);

        assert_eq!(
            reply["video"]["chosen"],
            json!({"label": "720p", "container": "WebM"})
        );
        assert_eq!(reply["video"]["choices"], json!([]));
        assert_eq!(reply["error"], "The site refused the video.");
    }

    #[test]
    fn progress_is_the_done_share_when_known() {
        assert_eq!(
            trimmed_status(&summary(DownloadStatus::Active))["progress"],
            0.25
        );
    }

    #[test]
    fn a_look_up_may_wait_longer_than_other_requests() {
        let usual = Duration::from_secs(10);
        let parse = |v: Value| HostRequest::parse(v.to_string().as_bytes()).unwrap();
        let look_up = parse(json!({"type": "look_up", "id": 1, "url": "https://e.com/watch"}));
        let ping = parse(json!({"type": "ping", "id": 2}));
        assert_eq!(time_limit(&look_up, usual), Duration::from_secs(60));
        assert_eq!(time_limit(&ping, usual), usual);
    }

    #[test]
    fn progress_never_passes_one() {
        let row = DownloadSummary {
            downloaded_bytes: 260,
            ..summary(DownloadStatus::Active)
        };
        assert_eq!(trimmed_status(&row)["progress"], 1.0);
    }

    #[test]
    fn an_unknown_height_or_size_is_left_out_not_sent_as_null() {
        let mut video = choosing_video();
        video.choices[0].height = None;
        video.choices[0].size_bytes = None;
        let row = DownloadSummary {
            video: Some(video),
            ..summary(DownloadStatus::Choosing)
        };

        let choice = trimmed_status(&row)["video"]["choices"][0].clone();

        let fields = choice.as_object().unwrap();
        assert!(!fields.contains_key("height"), "{choice}");
        assert!(!fields.contains_key("size_bytes"), "{choice}");
        assert_eq!(choice["label"], "1080p");
    }

    #[test]
    fn progress_is_left_out_when_the_total_is_unknown() {
        for total in [None, Some(0)] {
            let row = DownloadSummary {
                total_bytes: total,
                ..summary(DownloadStatus::Active)
            };
            let reply = trimmed_status(&row);
            assert!(reply.get("progress").is_none(), "{total:?}");
            assert!(reply.get("video").is_none());
            assert!(reply.get("error").is_none());
        }
    }

    #[test]
    fn a_duplicate_carries_the_existing_id() {
        let reply = failure_for(
            3,
            ClientError::Rpc(RpcError::duplicate_download("https://e.com/x", "dl_7")),
        );
        let value: Value = serde_json::from_slice(&reply.to_bytes()).unwrap();
        assert_eq!(value["error"]["kind"], "duplicate");
        assert_eq!(value["error"]["existing_id"], "dl_7");
    }

    #[test]
    fn a_malformed_existing_id_is_dropped() {
        for data in [
            Some(json!({"existing_id": "dl 7/.."})),
            Some(json!({"existing_id": 7})),
            None,
        ] {
            let rpc = RpcError {
                code: CODE_DUPLICATE_DOWNLOAD,
                message: "dup".to_string(),
                data: data.clone(),
            };
            let value: Value =
                serde_json::from_slice(&failure_for(3, ClientError::Rpc(rpc)).to_bytes()).unwrap();
            assert_eq!(value["error"]["kind"], "duplicate", "{data:?}");
            assert!(value["error"].get("existing_id").is_none(), "{data:?}");
        }
    }

    #[test]
    fn other_failures_carry_no_existing_id() {
        let value: Value =
            serde_json::from_slice(&failure_for(3, ClientError::NotRunning).to_bytes()).unwrap();
        assert!(value["error"].get("existing_id").is_none());
    }

    #[test]
    fn an_error_never_carries_a_link_or_a_path() {
        for message in [
            "error sending request for url (https://cdn.example/seg1.ts?sig=abc)",
            "Not enough disk space: C:\\Users\\amal\\Downloads\\x.mp4 needs 2 GiB",
            "could not write /home/amal/Downloads/x.mp4",
            "cannot reach \\\\nas\\share\\x.mp4",
        ] {
            let row = DownloadSummary {
                error_message: Some(message.to_string()),
                ..summary(DownloadStatus::Failed)
            };
            let reply = trimmed_status(&row);
            let text = reply["error"].as_str().unwrap();
            for leak in ["://", "Users", "/home/", "nas", "sig="] {
                assert!(!text.contains(leak), "{leak} in {text:?}");
            }
            assert_eq!(text, HIDDEN_ERROR);
        }
    }

    #[test]
    fn a_plain_failure_message_is_kept() {
        let row = DownloadSummary {
            error_message: Some("The site says you need to sign in to watch it.".to_string()),
            ..summary(DownloadStatus::Failed)
        };
        assert_eq!(
            trimmed_status(&row)["error"],
            "The site says you need to sign in to watch it."
        );
    }

    #[test]
    fn only_a_failed_download_reports_its_error() {
        let row = DownloadSummary {
            error_message: Some("Connection reset; trying again".to_string()),
            ..summary(DownloadStatus::Retrying)
        };
        assert!(trimmed_status(&row).get("error").is_none());
    }

    #[tokio::test]
    async fn a_look_up_with_no_daemon_does_not_start_one() {
        let mut input = Vec::new();
        let frame = br#"{"type":"look_up","id":3,"url":"https://example.com/watch"}"#;
        write_frame(&mut input, frame).await.unwrap();
        let mut output = Vec::new();
        let endpoint = IpcEndpoint::test_endpoint("relay_look_up");
        let spawned = std::sync::atomic::AtomicUsize::new(0);
        run_host_with(&mut &input[..], &mut output, &endpoint, || {
            spawned.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(io::Error::other("no daemon in unit tests"))
        })
        .await
        .unwrap();
        let body = read_frame(&mut &output[..]).await.unwrap().unwrap();
        let reply: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["id"], 3);
        assert_eq!(reply["error"]["kind"], "not_running");
        assert_eq!(spawned.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_lookup_failure_naming_a_path_is_hidden() {
        let rpc = RpcError::new(
            CODE_LOOKUP_FAILED,
            r"yt-dlp failed writing C:\Users\x\video.part",
            None,
        );
        let reply = look_up_failure(9, ClientError::Rpc(rpc));
        let error = reply.error.unwrap();
        assert_eq!(error.kind, HostErrorKind::LookupFailed);
        assert_eq!(error.message, HIDDEN_ERROR);
        let plain = RpcError::new(CODE_LOOKUP_FAILED, "No video was found on this page.", None);
        let reply = look_up_failure(9, ClientError::Rpc(plain));
        assert_eq!(
            reply.error.unwrap().message,
            "No video was found on this page."
        );
    }

    #[test]
    fn a_look_up_answer_carries_no_stream_links() {
        let video = choosing_video();
        let found = LookUpResult {
            title: video.title.clone(),
            duration_secs: video.duration_secs,
            choices: video.choices.clone(),
            default: 0,
        };
        let reply = look_up_reply(2, &found);
        let text = serde_json::to_string(&reply).unwrap();
        assert!(!text.contains("fmt-137-secret"), "{text}");
        let result = reply.result.unwrap();
        assert_eq!(result["choices"][0]["id"], "1080-mp4");
        assert_eq!(result["choices"][0]["size_bytes"], 40_000_000);
        assert_eq!(result["default"], 0);
        assert_eq!(result["duration_secs"], 60);
    }
}
