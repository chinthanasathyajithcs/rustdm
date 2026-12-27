//! Everything the TUI says to the daemon: reloading the list, performing
//! actions, and listening for telemetry.

use crate::ipc::client::{ClientError, DaemonClient};
use crate::ipc::protocol::{
    AddDownloadParams, DownloadStatus, DownloadSummary, QueuePosition, RpcError, TelemetryTick,
    CODE_DESTINATION_EXISTS, CODE_FOLDER_BLOCKED, CODE_INVALID_PATH, CODE_PERMISSION_DENIED,
};
use crate::ipc::transport::IpcEndpoint;
use crate::mcp::install::AiApp;
use crate::tools::display::tool_label;
use crate::tui::action::Action;
use crate::tui::action::ClaudeOp;
use crate::tui::format::{format_speed_cap, status_label};
use crate::tui::open_folder::{open_folder, spawn_detached};
use crate::tui::state::{App, Screen};
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

/// Wait before the telemetry listener reconnects after losing the daemon.
const TELEMETRY_RETRY: Duration = Duration::from_secs(1);

/// What a successful action reports, and the download to select after it.
/// `added` lists the ids of the downloads an Add created, so the dashboard
/// can open the quality list for the one that turns out to be a video page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub message: String,
    pub select: Option<String>,
    pub added: Vec<String>,
}

/// Why an action failed. `code` is the daemon's error code when it sent one;
/// `not_added` lists the URLs an Add could not add.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionError {
    pub message: String,
    pub code: Option<i32>,
    pub not_added: Vec<String>,
    /// The folder Windows Security keeps rustdm out of, when that is why.
    pub blocked: Option<BlockedFolder>,
}

/// A folder Windows Security keeps rustdm out of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedFolder {
    pub path: PathBuf,
    /// rustdm is allowed by now, and only has to start again.
    pub restart: bool,
}

impl BlockedFolder {
    fn of(err: &RpcError) -> Option<Self> {
        let data = err
            .data
            .as_ref()
            .filter(|_| err.code == CODE_FOLDER_BLOCKED)?;
        Some(Self {
            path: data["path"].as_str()?.into(),
            restart: data["restart"].as_bool().unwrap_or(false),
        })
    }
}

impl ActionError {
    /// Whether the folder is what the user has to change.
    pub fn is_about_folder(&self) -> bool {
        matches!(
            self.code,
            Some(
                CODE_INVALID_PATH
                    | CODE_PERMISSION_DENIED
                    | CODE_DESTINATION_EXISTS
                    | CODE_FOLDER_BLOCKED
            )
        )
    }
}

impl From<ClientError> for ActionError {
    fn from(err: ClientError) -> Self {
        let (code, blocked) = match &err {
            ClientError::Rpc(e) => (Some(e.code), BlockedFolder::of(e)),
            _ => (None, None),
        };
        Self {
            message: err.to_string(),
            code,
            blocked,
            ..Self::default()
        }
    }
}

/// What `page.find_files` answered for a link, for `App::apply_found`.
pub(crate) type FoundAnswer = (String, Result<crate::find::FoundFiles, String>);

/// Read the page at `url` on a connection of its own, so the dashboard keeps
/// drawing and its own requests go on meanwhile; send the answer to `found`.
pub(crate) fn find_in_background(
    endpoint: IpcEndpoint,
    url: String,
    found: mpsc::Sender<FoundAnswer>,
) {
    tokio::spawn(async move {
        let answer = match DaemonClient::connect(&endpoint).await {
            Ok(mut conn) => conn.find_files(&url).await.map_err(|e| match e {
                ClientError::Rpc(err) => err.message,
                other => other.to_string(),
            }),
            Err(e) => Err(e.to_string()),
        };
        let _ = found.send((url, answer)).await;
    });
}

/// Forward telemetry ticks from a dedicated connection, reconnecting if the daemon restarts.
pub(crate) async fn listen_for_telemetry(
    endpoint: IpcEndpoint,
    ticks: mpsc::Sender<TelemetryTick>,
) {
    loop {
        if let Ok(mut client) = DaemonClient::connect(&endpoint).await {
            if client.subscribe_telemetry().await.is_ok() {
                while let Ok(Some(tick)) = client.next_tick().await {
                    if ticks.send(tick).await.is_err() {
                        return;
                    }
                }
            }
        }
        tokio::time::sleep(TELEMETRY_RETRY).await;
    }
}

/// Reload downloads and limits. A failed call drops the connection; the next
/// refresh tries to reconnect, so the dashboard survives a daemon restart.
pub(crate) async fn refresh(
    client: &mut Option<DaemonClient>,
    endpoint: &IpcEndpoint,
    app: &mut App,
) {
    if client.is_none() {
        *client = DaemonClient::connect(endpoint).await.ok();
    }
    let Some(conn) = client.as_mut() else {
        app.connected = false;
        return;
    };

    match conn.list().await {
        Ok(list) => {
            if !app.connected {
                app.notice = None;
                // Ask where the log is once per connection; an older rdmd doesn't say.
                app.log_path = conn.ping().await.ok().and_then(|p| p.log_path);
            }
            app.connected = true;
            app.refresh_downloads(list);
            // A page the browser's panel sent; an older rdmd has none to give.
            if let Ok(asked) = conn.call::<serde_json::Value>("ui.take_page", None).await {
                if let Some(url) = asked["url"].as_str() {
                    app.page_ask = Some(url.to_string());
                }
            }
            if std::mem::take(&mut app.wants_front) {
                crate::tui::window::bring_to_front();
            }
            if let Ok(limits) = conn.get_limits().await {
                app.limits = Some(limits);
            }
            // An rdmd from before defaults existed has none to report.
            app.defaults = conn.get_defaults().await.ok();
            // The tools are polled only while Settings, which shows them, is open.
            if app.screen == Screen::Settings {
                if let Ok(tools) = conn.tools_status().await {
                    app.tools = tools;
                }
            }
            // The AI activity is polled only while Logs, which shows it, is open.
            if app.screen == Screen::Logs {
                app.activity = conn.activity_list().await.ok().map(|l| l.entries);
            }
        }
        Err(e) => {
            app.connected = false;
            app.notify(
                format!("Lost the connection to rustdm ({e}); trying again"),
                true,
            );
            *client = None;
        }
    }
}

/// Carry out `action`. When Windows Security lets rustdm into the folder by
/// now, but not the daemon that was running before that, the daemon is started
/// again and the action repeated; downloads go on by themselves.
pub(crate) async fn perform_with_restart(
    client: &mut Option<DaemonClient>,
    endpoint: &IpcEndpoint,
    action: &Action,
) -> Result<Outcome, ActionError> {
    let restart = |mut old: DaemonClient| async move {
        crate::daemon::restart::restart(&mut old, endpoint).await
    };
    perform_restarting_with(client, action, restart).await
}

/// `perform_with_restart`, starting the daemon again with `restart`, at most
/// once.
async fn perform_restarting_with<F>(
    client: &mut Option<DaemonClient>,
    action: &Action,
    restart: impl FnOnce(DaemonClient) -> F,
) -> Result<Outcome, ActionError>
where
    F: Future<Output = Result<DaemonClient, ClientError>>,
{
    let result = perform(client, action).await;
    if !matches!(&result, Err(e) if e.blocked.as_ref().is_some_and(|b| b.restart)) {
        return result;
    }
    // The connection ends with the daemon it is to. Should the new one not
    // start, the next refresh tries to connect again.
    let Some(old) = client.take() else {
        return result;
    };
    *client = Some(restart(old).await?);
    perform(client, action).await
}

fn open_windows_security() -> std::io::Result<()> {
    if !cfg!(windows) {
        return Err(std::io::Error::other("this is not Windows"));
    }
    let page = crate::folder_guard::SECURITY_PAGE;
    spawn_detached("explorer".into(), vec![page.into()])
}

/// Ask the daemon to carry out `action`.
pub(crate) async fn perform(
    client: &mut Option<DaemonClient>,
    action: &Action,
) -> Result<Outcome, ActionError> {
    // Opening a folder is local; it works even while rdmd is away.
    if let Action::OpenFolder(path) = action {
        return open_folder(path)
            .map(|()| Outcome::default())
            .map_err(|e| ActionError {
                message: format!("Couldn't open the folder: {e}"),
                ..Default::default()
            });
    }
    if matches!(action, Action::OpenConnectFiles) {
        return open_connect_files().map(message).map_err(|e| ActionError {
            message: format!("Couldn't open the connection files: {e}"),
            ..Default::default()
        });
    }
    if matches!(action, Action::OpenWindowsSecurity) {
        return open_windows_security()
            .map(|()| Outcome::default())
            .map_err(|e| ActionError {
                message: format!("Couldn't open Windows Security: {e}"),
                ..Default::default()
            });
    }
    // Setting Claude up edits Claude's own files; rdmd is not involved.
    if let Action::Claude(which, op) = action {
        // `claude mcp add` starts Node and can take seconds: not on this thread.
        let (which, op) = (*which, *op);
        let text = tokio::task::spawn_blocking(move || claude_setup(which, op))
            .await
            .unwrap_or_else(|e| format!("Couldn't set {} up: {e}", which.name()));
        return Ok(message(text));
    }
    let Some(conn) = client.as_mut() else {
        return Err(ClientError::NotRunning.into());
    };
    let summary = match action {
        Action::Add(downloads) => return add_each(conn, downloads).await,
        Action::AllowAll(ids) => return allow_each(conn, ids).await,
        Action::OpenParts(page) => {
            let params = crate::ipc::protocol::StartPartsParams {
                page: page.clone(),
                set: None,
                subfolder: None,
                ai: false,
                ai_app: None,
            };
            let list: crate::ipc::protocol::PartsSummary = conn
                .call("parts.start", Some(serde_json::json!(params)))
                .await?;
            return Ok(message(parts_ready_text(&list)));
        }
        Action::ChooseQuality(params) => {
            let s = conn.choose_quality(params.clone()).await?;
            return Ok(Outcome {
                select: Some(s.id.clone()),
                ..changed(&s)
            });
        }
        Action::Pause(id) => conn.pause(id).await?,
        Action::Allow(id) => conn.allow(id).await?,
        Action::Place {
            params,
            stop_asking,
        } => {
            let s = conn.place(params.clone()).await?;
            if *stop_asking {
                conn.set_defaults(crate::ipc::protocol::SetDefaultsParams {
                    ask_where_to_save: Some(false),
                    ..Default::default()
                })
                .await?;
            }
            return Ok(Outcome {
                select: Some(s.id.clone()),
                ..message(format!("Downloading {}", s.filename))
            });
        }
        Action::Resume(id) => conn.resume(id).await?,
        Action::Cancel { id, delete_files } => conn.cancel(id, *delete_files).await?,
        Action::SetSpeed {
            id,
            max_bytes_per_sec,
        } => {
            let s = conn.set_download_speed(id, *max_bytes_per_sec).await?;
            return Ok(message(format!(
                "Speed cap for {}: {}",
                s.id,
                format_speed_cap(s.max_bytes_per_sec)
            )));
        }
        Action::SetLimits(params) => {
            conn.set_limits(params.clone()).await?;
            return Ok(message("Limits saved".to_string()));
        }
        Action::SetDefaults(params) => {
            conn.set_defaults(params.clone()).await?;
            return Ok(message("Defaults for new downloads saved".to_string()));
        }
        Action::UpdateTool(tool) => {
            conn.tools_update(Some(*tool)).await?;
            return Ok(message(format!("Checking {}", tool_label(*tool))));
        }
        Action::RollbackTool(tool) => {
            let info = conn.tools_rollback(*tool).await?;
            return Ok(message(format!(
                "{}: now {}",
                tool_label(*tool),
                info.installed.as_deref().unwrap_or("-")
            )));
        }
        Action::UpdateRustdm(undo) => {
            let (started, text) = if cfg!(windows) || *undo {
                let started = crate::update::open_window(*undo);
                (started, "rustdm's update runs in its own window")
            } else {
                let started = crate::update::open_release_page();
                (started, "The download page opens in your browser")
            };
            return match started {
                Ok(()) => Ok(message(text.to_string())),
                Err(e) => Err(ActionError {
                    message: format!("Couldn't start the update: {e}"),
                    ..Default::default()
                }),
            };
        }
        Action::StopDaemon => {
            conn.shutdown().await?;
            return Ok(message("rustdm stopped".to_string()));
        }
        Action::Unpack(id) => {
            let s = conn.unpack(id).await?;
            return Ok(message(unpack_message(&s)));
        }
        Action::Scan(id) => {
            let s = conn.scan(id).await?;
            return Ok(message(format!("Scanning {} for viruses…", s.filename)));
        }
        Action::Remove(id) => {
            let s = conn.remove(id).await?;
            return Ok(message(format!("Removed {}", s.id)));
        }
        Action::Move(id, position) => {
            let s = conn.move_download(id, *position).await?;
            return Ok(message(format!(
                "Moved {} {}",
                s.id,
                position_word(*position)
            )));
        }
        Action::Quit
        | Action::OpenFolder(_)
        | Action::Claude(..)
        | Action::ConnectApps(_)
        | Action::OpenConnectFiles
        | Action::OpenWindowsSecurity
        | Action::Browser(_)
        | Action::FindFiles(_)
        | Action::BrowseFolder(_) => return Ok(Outcome::default()),
    };
    Ok(changed(&summary))
}

/// "76 parts of Game.part*.rar are on pages only your browser can open…"
pub fn parts_ready_text(list: &crate::ipc::protocol::PartsSummary) -> String {
    format!(
        "{} parts of {} are on pages only your browser can open. In Chrome or Edge, press the rustdm button and choose Open the parts; each part is saved in {}.",
        list.total,
        list.name,
        list.folder.display()
    )
}

/// Open the folder with the files for any AI app, making them if need be.
fn open_connect_files() -> Result<String, String> {
    use crate::mcp::connect::{ready_folder, HOW_TO_FILE};
    use crate::mcp::install::{this_rdm, Places};
    let exe = this_rdm().map_err(|e| e.to_string())?;
    let how_to = ready_folder(&Places::from_env(), &exe)?.join(HOW_TO_FILE);
    open_folder(&how_to).map_err(|e| e.to_string())?;
    Ok(format!("The steps are in {}", how_to.display()))
}

/// Set an AI app up for this rdm, or remove rustdm from it.
pub(super) fn claude_setup(which: AiApp, op: ClaudeOp) -> String {
    use crate::mcp::apps;
    use crate::mcp::install::{self, Places, RealClaudeCli};
    let places = Places::from_env();
    let lines = match (which, op, install::this_rdm()) {
        (_, ClaudeOp::SetUp, Err(e)) => vec![format!("Couldn't find this rdm: {e}")],
        (AiApp::Desktop, ClaudeOp::SetUp, Ok(exe)) => {
            install::install_desktop(&places, &exe, &|file| {
                install::open_in_claude(&places, file)
            })
        }
        (AiApp::Code, ClaudeOp::SetUp, Ok(exe)) => {
            install::install_code(&places, &RealClaudeCli, &exe)
        }
        (AiApp::Desktop, ClaudeOp::Remove, _) => {
            install::remove_from_desktop(&places, &|| install::start_claude(&places, None))
        }
        (AiApp::Code, ClaudeOp::Remove, _) => install::uninstall_code(&places, &RealClaudeCli),
        (app, ClaudeOp::SetUp, Ok(exe)) => apps::install(&places, app, &exe),
        (app, ClaudeOp::Remove, _) => apps::uninstall(&places, app),
    };
    lines.join(" ")
}

/// Add each download in turn. When some fail, the error lists the links that
/// were not added, so the Add dialog can keep only those.
async fn add_each(
    conn: &mut DaemonClient,
    downloads: &[AddDownloadParams],
) -> Result<Outcome, ActionError> {
    let mut added: Vec<DownloadSummary> = Vec::new();
    let mut first_error: Option<ActionError> = None;
    let mut not_added = Vec::new();
    for params in downloads {
        match conn.add(params.clone()).await {
            Ok(summary) => added.push(summary),
            Err(e) => {
                first_error.get_or_insert_with(|| e.into());
                not_added.push(params.url.clone());
            }
        }
    }
    if let Some(first) = first_error {
        let message = match downloads.len() {
            1 => first.message,
            total => format!(
                "{} of {total} not added: {}",
                not_added.len(),
                first.message
            ),
        };
        return Err(ActionError {
            message,
            code: first.code,
            not_added,
            blocked: first.blocked,
        });
    }
    let message = match added.as_slice() {
        [one] => format!("Added {} ({})", one.id, status_label(one.status)),
        many => format!("Added {} downloads", many.len()),
    };
    Ok(Outcome {
        message,
        select: added.first().map(|s| s.id.clone()),
        added: added.iter().map(|s| s.id.clone()).collect(),
    })
}

/// Allow each download in turn; one that fails doesn't stop the rest. When
/// some were allowed the box closes and a notice names the ones that weren't;
/// when none was, the box stays with the reason.
async fn allow_each(conn: &mut DaemonClient, ids: &[String]) -> Result<Outcome, ActionError> {
    let mut allowed = 0;
    let mut failed: Vec<(&String, ActionError)> = Vec::new();
    for id in ids {
        match conn.allow(id).await {
            Ok(_) => allowed += 1,
            Err(e) => failed.push((id, e.into())),
        }
    }
    let Some((first_id, first)) = failed.first() else {
        return Ok(message(format!("Allowed {allowed} downloads")));
    };
    let text = format!(
        "Allowed {allowed} of {}; {first_id}: {}",
        ids.len(),
        first.message
    );
    match allowed {
        0 => Err(ActionError {
            message: text,
            ..first.clone()
        }),
        _ => Ok(message(text)),
    }
}

/// What `u` did: unpacking runs now, or will once the download is finished.
fn unpack_message(d: &DownloadSummary) -> String {
    let name = &d.filename;
    if d.unpack_when_done {
        format!("{name} will be unpacked when it's finished; u again takes that back")
    } else if d.status == DownloadStatus::Completed && d.unpack.is_some() {
        format!("Unpacking {name}…")
    } else {
        format!("{name} won't be unpacked by itself")
    }
}

fn message(text: String) -> Outcome {
    Outcome {
        message: text,
        ..Outcome::default()
    }
}

fn changed(s: &DownloadSummary) -> Outcome {
    message(format!("{}: {}", s.id, status_label(s.status)))
}

fn position_word(position: QueuePosition) -> &'static str {
    match position {
        QueuePosition::Top => "to the top",
        QueuePosition::Up => "up",
        QueuePosition::Down => "down",
        QueuePosition::Bottom => "to the bottom",
    }
}

#[cfg(test)]
mod allow_all_tests {
    use super::*;
    use crate::daemon::server::DaemonServer;
    use crate::daemon::DaemonCore;
    use crate::ipc::protocol::{AddedBy, SetDefaultsParams};
    use crate::ipc::transport::IpcEndpoint;
    use crate::testing::{pattern_bytes, Mode, TestServer};

    #[tokio::test]
    async fn allow_all_goes_on_after_one_fails() {
        let folder = tempfile::tempdir().unwrap();
        let core = DaemonCore::new().allowing_local_network();
        core.set_defaults(SetDefaultsParams {
            folder: Some(folder.path().to_path_buf()),
            ask_before_ai_downloads: Some(true),
            ..SetDefaultsParams::default()
        })
        .unwrap();
        let server = TestServer::start(pattern_bytes(4096), Mode::Normal).await;
        let add = |path: &str| AddDownloadParams {
            url: server.url().join(path).unwrap().to_string(),
            added_by: Some(AddedBy::Ai),
            ..Default::default()
        };
        let one = core.add_download(add("/1.bin")).unwrap().id;
        let two = core.add_download(add("/2.bin")).unwrap().id;
        let three = core.add_download(add("/3.bin")).unwrap().id;
        core.allow_download(&two).unwrap();
        let endpoint = IpcEndpoint::test_endpoint(&format!("allow_all_{}", std::process::id()));
        let daemon = DaemonServer::bind_with_core(&endpoint, core.clone())
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = daemon.run().await;
        });
        let mut client = Some(DaemonClient::connect(&endpoint).await.unwrap());
        let ids = vec![one.clone(), two.clone(), three.clone()];
        // Some were allowed: the box closes and a notice says what didn't go.
        let done = perform(&mut client, &Action::AllowAll(ids.clone()))
            .await
            .expect("two were allowed");
        assert!(
            done.message.starts_with("Allowed 2 of 3"),
            "{}",
            done.message
        );
        assert!(done.message.contains(&two), "{}", done.message);
        // None could be: the box stays with the reason.
        let err = perform(&mut client, &Action::AllowAll(ids))
            .await
            .expect_err("none is waiting now");
        assert!(err.message.starts_with("Allowed 0 of 3"), "{}", err.message);
        for id in [one, three] {
            assert_ne!(
                core.get_status(&id).unwrap().status,
                crate::ipc::protocol::DownloadStatus::Waiting
            );
        }
    }
}

#[cfg(test)]
mod blocked_folder_tests {
    use super::*;
    use crate::ipc::protocol::{RpcMessage, RpcResponse};
    use crate::ipc::transport::IpcListener;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A daemon that turns every request down because of a blocked folder,
    /// and a client connected to it.
    async fn blocked_daemon(name: &str, restart: bool, asked: &Arc<AtomicUsize>) -> DaemonClient {
        let endpoint = IpcEndpoint::test_endpoint(&format!("{name}_{}", std::process::id()));
        let mut listener = IpcListener::bind(&endpoint).await.unwrap();
        let asked = Arc::clone(asked);
        tokio::spawn(async move {
            let mut conn = listener.accept().await.unwrap();
            while let Ok(Some(RpcMessage::Request(request))) = conn.recv().await {
                asked.fetch_add(1, Ordering::SeqCst);
                let folder = Path::new("Pictures");
                let error = RpcError::folder_blocked(folder, restart, "blocked".into());
                let _ = conn.send(&RpcResponse::error(request.id, error)).await;
            }
        });
        DaemonClient::connect(&endpoint).await.unwrap()
    }

    #[tokio::test]
    async fn an_allowed_folder_restarts_the_daemon_once_and_asks_again() {
        let asked = Arc::new(AtomicUsize::new(0));
        let old = blocked_daemon("blocked_old", true, &asked).await;
        let new = blocked_daemon("blocked_new", true, &asked).await;
        let restarts = AtomicUsize::new(0);
        let mut client = Some(old);

        let err = perform_restarting_with(&mut client, &Action::Pause("dl_1".into()), |_old| {
            restarts.fetch_add(1, Ordering::SeqCst);
            async { Ok(new) }
        })
        .await
        .expect_err("the new daemon is turned away too");

        assert_eq!(restarts.load(Ordering::SeqCst), 1, "never in a circle");
        assert_eq!(asked.load(Ordering::SeqCst), 2, "asked again after it");
        assert!(client.is_some(), "connected to the new daemon");
        assert_eq!(err.blocked.unwrap().path, Path::new("Pictures"));
    }

    #[tokio::test]
    async fn a_folder_still_blocked_leaves_the_daemon_running() {
        let asked = Arc::new(AtomicUsize::new(0));
        let mut client = Some(blocked_daemon("blocked_still", false, &asked).await);

        let err =
            perform_restarting_with(&mut client, &Action::Pause("dl_1".into()), |_old| async {
                panic!("downloads must not be stopped for nothing")
            })
            .await
            .expect_err("still blocked");

        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(client.is_some());
        assert!(err.is_about_folder());
    }
}
