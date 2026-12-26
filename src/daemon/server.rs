use crate::daemon::core::DaemonCore;
use crate::ipc::protocol::*;
use crate::ipc::transport::{IpcEndpoint, IpcListener, IpcTransportError};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn parse_params<T: DeserializeOwned>(params: Option<Value>) -> Result<T, RpcError> {
    let params = params.ok_or_else(|| RpcError::invalid_params("Missing params"))?;
    serde_json::from_value(params).map_err(|e| RpcError::invalid_params(e.to_string()))
}

fn respond<T: Serialize>(id: RpcId, result: Result<T, RpcError>) -> RpcResponse {
    let value = result
        .and_then(|v| serde_json::to_value(v).map_err(|e| RpcError::internal_error(e.to_string())));
    match value {
        Ok(v) => RpcResponse::success(id, v),
        Err(e) => RpcResponse::error(id, e),
    }
}

/// The browser's lookup: it waits on yt-dlp, so it runs here, not on the blocking pool.
const LOOK_UP_METHOD: &str = "video.look_up";

async fn answer_look_up(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    match parse_params::<LookUpParams>(req.params) {
        Ok(params) => {
            let core = core.clone();
            let answer_id = id.clone();
            let lookup = async move { respond(answer_id, core.look_up_for_hover(params).await) };
            answer_guarded(id, lookup).await
        }
        Err(e) => RpcResponse::error(id, e),
    }
}

const LINK_CHECK_METHOD: &str = "link.check";
const REFRESH_LINK_METHOD: &str = "download.refresh_link";
const FIND_FILES_METHOD: &str = "page.find_files";
const PARTS_START_METHOD: &str = "parts.start";

/// One dashboard in `DaemonCore::dashboards`, for as long as it is alive.
struct Watching(Arc<AtomicUsize>);

impl Watching {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `link.check` probes the link and may look a video up: like a lookup, it
/// runs as its own task so a slow server holds up nothing else.
async fn answer_link_check(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    match parse_params::<LinkCheckParams>(req.params) {
        Ok(params) => {
            let core = core.clone();
            let answer_id = id.clone();
            let check = async move { respond(answer_id, core.check_link(params).await) };
            answer_guarded(id, check).await
        }
        Err(e) => RpcResponse::error(id, e),
    }
}

/// `download.refresh_link` probes the new link: its own task, like `link.check`.
async fn answer_refresh_link(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    match parse_params::<RefreshLinkParams>(req.params) {
        Ok(params) => {
            let core = core.clone();
            let answer_id = id.clone();
            let refresh = async move { respond(answer_id, core.refresh_link(params).await) };
            answer_guarded(id, refresh).await
        }
        Err(e) => RpcResponse::error(id, e),
    }
}

/// `page.find_files` reads a page and checks up to 100 links: its own task.
async fn answer_find_files(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    match parse_params::<FindFilesParams>(req.params) {
        Ok(params) => {
            let core = core.clone();
            let answer_id = id.clone();
            let find = async move { respond(answer_id, core.find_page_files(params).await) };
            answer_guarded(id, find).await
        }
        Err(e) => RpcResponse::error(id, e),
    }
}

/// `parts.start` may find the files on a page first: its own task.
async fn answer_parts_start(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    match parse_params::<StartPartsParams>(req.params) {
        Ok(params) => {
            let core = core.clone();
            let answer_id = id.clone();
            let start = async move { respond(answer_id, core.start_parts(params).await) };
            answer_guarded(id, start).await
        }
        Err(e) => RpcResponse::error(id, e),
    }
}

/// Run `answer` as its own task; one that panics is answered with an
/// internal error instead of dropping the connection.
async fn answer_guarded<F>(id: RpcId, answer: F) -> RpcResponse
where
    F: std::future::Future<Output = RpcResponse> + Send + 'static,
{
    match tokio::spawn(answer).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!("lookup failed: {}", e);
            RpcResponse::error(
                id,
                RpcError::internal_error("the daemon hit an internal error"),
            )
        }
    }
}

/// Answer `req` on the blocking pool. Requests can touch the disk (a folder's
/// write test, the queue file), and a slow network share must not hold up
/// an async worker. A handler that panics is answered with an internal error.
async fn handle_off_thread(core: &DaemonCore, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    let core = core.clone();
    match tokio::task::spawn_blocking(move || core.handle_request(req)).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::error!("RPC handler failed: {}", e);
            RpcResponse::error(
                id,
                RpcError::internal_error("the daemon hit an internal error"),
            )
        }
    }
}

/// The version this daemon answers with; a test can pretend it is an old one.
fn own_version() -> String {
    #[cfg(feature = "testing")]
    if let Ok(version) = std::env::var("RUSTDM_TEST_VERSION") {
        return version;
    }
    crate::VERSION.to_string()
}

impl DaemonCore {
    pub fn handle_request(&self, req: RpcRequest) -> RpcResponse {
        let id = req.id;
        let params = req.params;
        match req.method.as_str() {
            "daemon.ping" => {
                let uptime = self.state.lock().unwrap().start_time.elapsed().as_secs();
                respond(
                    id,
                    Ok(PingResult {
                        version: own_version(),
                        uptime_secs: uptime,
                        data_dir: self.data_dir().map(|d| d.to_path_buf()),
                        log_path: self.data_dir().map(crate::daemon::log::log_path),
                        dashboards: self.dashboards.load(Ordering::SeqCst) as u32,
                    }),
                )
            }
            "daemon.shutdown" => {
                self.shutdown();
                respond(
                    id,
                    Ok(ShutdownResult {
                        status: "shutting_down".to_string(),
                    }),
                )
            }
            "daemon.get_limits" => respond(id, Ok(self.limits())),
            "daemon.set_limits" => {
                respond(id, parse_params(params).and_then(|p| self.set_limits_by(p)))
            }
            "daemon.get_defaults" => respond(id, Ok(self.get_defaults())),
            "activity.list" => respond(id, Ok(self.activity_list())),
            "daemon.set_defaults" => {
                respond(id, parse_params(params).and_then(|p| self.set_defaults(p)))
            }
            "download.add" => respond(id, parse_params(params).and_then(|p| self.add_download(p))),
            "download.choose_quality" => respond(
                id,
                parse_params(params).and_then(|p| self.choose_quality(p)),
            ),
            "download.allow" => respond(
                id,
                parse_params::<ControlParams>(params).and_then(|p| self.allow_by(p)),
            ),
            "download.place" => respond(
                id,
                parse_params::<PlaceParams>(params).and_then(|p| self.place_download(p)),
            ),
            "download.pause" => respond(
                id,
                parse_params::<ControlParams>(params).and_then(|p| self.pause_by(p)),
            ),
            "download.resume" => respond(
                id,
                parse_params::<ControlParams>(params).and_then(|p| self.resume_by(p)),
            ),
            "download.cancel" => respond(id, parse_params(params).and_then(|p| self.cancel_by(p))),
            "download.remove" => respond(
                id,
                parse_params::<DownloadIdParam>(params).and_then(|p| self.remove_download(&p.id)),
            ),
            "download.unpack" => respond(
                id,
                parse_params::<UnpackParams>(params).and_then(|p| self.unpack_by(p)),
            ),
            "download.scan" => respond(
                id,
                parse_params::<ControlParams>(params).and_then(|p| self.scan_by(p)),
            ),
            "download.move" => respond(id, parse_params(params).and_then(|p| self.move_by(p))),
            "download.set_speed" => {
                respond(id, parse_params(params).and_then(|p| self.set_speed_by(p)))
            }
            "download.schedule" => {
                respond(id, parse_params(params).and_then(|p| self.schedule_by(p)))
            }
            "ui.find_page" => respond(
                id,
                parse_params(params)
                    .and_then(|p| self.ask_find_page(p))
                    .map(|()| serde_json::json!({})),
            ),
            "ui.take_page" => respond(id, Ok(serde_json::json!({ "url": self.take_page_ask() }))),
            "parts.next" => respond(
                id,
                parse_params::<NextPartsParams>(params)
                    .and_then(|p| self.next_parts(p))
                    .map(|pages| serde_json::json!({ "pages": pages })),
            ),
            "parts.list" => respond(id, Ok(serde_json::json!({ "lists": self.list_parts() }))),
            "parts.cancel" => respond(
                id,
                parse_params::<DownloadIdParam>(params)
                    .map(|p| serde_json::json!({ "cancelled": self.cancel_parts(&p.id) })),
            ),
            "disk.space" => respond(id, parse_params(params).and_then(|p| self.disk_space(p))),
            "download.list" => respond(id, Ok(self.list_downloads())),
            "download.status" => respond(
                id,
                parse_params::<DownloadIdParam>(params).and_then(|p| self.get_status(&p.id)),
            ),
            "tools.status" => respond(id, self.tools_status()),
            "tools.update" => respond(id, self.tools_update(params)),
            "tools.rollback" => respond(
                id,
                parse_params(params).and_then(|p| self.tools_rollback(p)),
            ),
            "subscribe.telemetry" => respond(id, Ok(serde_json::json!({ "subscribed": true }))),
            other => RpcResponse::error(id, RpcError::method_not_found(other)),
        }
    }
}

/// Standalone Server driving the IPC listener and background workers.
pub struct DaemonServer {
    pub listener: IpcListener,
    pub core: DaemonCore,
}

impl DaemonServer {
    /// Bind a server whose queue lives in memory only.
    pub async fn bind(endpoint: &IpcEndpoint) -> Result<Self, IpcTransportError> {
        Self::bind_with_core(endpoint, DaemonCore::new()).await
    }

    pub async fn bind_with_core(
        endpoint: &IpcEndpoint,
        core: DaemonCore,
    ) -> Result<Self, IpcTransportError> {
        let listener = IpcListener::bind(endpoint).await?;
        Ok(Self { listener, core })
    }

    pub async fn run(mut self) -> Result<(), IpcTransportError> {
        let core = self.core.clone();
        let shutdown_notify = Arc::clone(&core.shutdown_notify);

        // Downloads restored from disk start as soon as the daemon is up.
        core.schedule();

        // Background ticker task
        let ticker_core = core.clone();
        let ticker_notify = Arc::clone(&shutdown_notify);
        let ticker_handle = tokio::spawn(async move {
            // Register for the notification before checking the flag, so a shutdown
            // that lands between loop iterations (or before this task starts) is not lost.
            let shutdown = ticker_notify.notified();
            tokio::pin!(shutdown);
            shutdown.as_mut().enable();
            if ticker_core.is_shutting_down() {
                return;
            }

            let mut interval = tokio::time::interval(Duration::from_millis(250));
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        ticker_core.tick_telemetry();
                        ticker_core.retry_due_downloads();
                        ticker_core.run_timers();
                    }
                    _ = &mut shutdown => {
                        break;
                    }
                }
            }
        });

        let shutdown = shutdown_notify.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();

        while !core.is_shutting_down() {
            tokio::select! {
                accept_res = self.listener.accept() => {
                    let conn = match accept_res {
                        Ok(c) => c,
                        Err(e) => {
                            tracing::warn!("Failed to accept IPC connection: {}", e);
                            continue;
                        }
                    };

                    let client_core = core.clone();
                    let mut telemetry_rx = core.telemetry_tx.subscribe();

                    tokio::spawn(async move {
                        let (mut sender, mut receiver) = conn.into_split();
                        let mut is_subscribed = false;
                        // Counted while this connection follows the progress.
                        let mut watching: Option<Watching> = None;

                        loop {
                            tokio::select! {
                                msg_opt = receiver.recv() => {
                                    match msg_opt {
                                        Ok(Some(RpcMessage::Request(req))) => {
                                            if req.method == "subscribe.telemetry" {
                                                is_subscribed = true;
                                                watching.get_or_insert_with(|| {
                                                    Watching::new(&client_core.dashboards)
                                                });
                                            }
                                            let resp = if req.method == LOOK_UP_METHOD {
                                                answer_look_up(&client_core, req).await
                                            } else if req.method == LINK_CHECK_METHOD {
                                                answer_link_check(&client_core, req).await
                                            } else if req.method == REFRESH_LINK_METHOD {
                                                answer_refresh_link(&client_core, req).await
                                            } else if req.method == FIND_FILES_METHOD {
                                                answer_find_files(&client_core, req).await
                                            } else if req.method == PARTS_START_METHOD {
                                                answer_parts_start(&client_core, req).await
                                            } else {
                                                handle_off_thread(&client_core, req).await
                                            };
                                            if let Err(e) = sender.send(&resp).await {
                                                tracing::debug!("Failed to send RPC response: {}", e);
                                                break;
                                            }
                                        }
                                        Ok(Some(RpcMessage::Notification(_))) => {}
                                        Ok(Some(RpcMessage::Response(_))) => {}
                                        Ok(None) => break,
                                        Err(e) => {
                                            tracing::debug!("IPC client read error: {}", e);
                                            break;
                                        }
                                    }
                                }
                                tick_res = telemetry_rx.recv(), if is_subscribed => {
                                    if let Ok(tick) = tick_res {
                                        let notif = RpcNotification::new(
                                            "telemetry.tick",
                                            Some(serde_json::to_value(&tick).unwrap()),
                                        );
                                        if let Err(e) = sender.send(&notif).await {
                                            tracing::debug!("Failed to send telemetry tick: {}", e);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                _ = &mut shutdown => {
                    break;
                }
            }
        }

        let _ = ticker_handle.await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn requests_answered_on_the_blocking_pool_keep_their_id() {
        let core = DaemonCore::new();
        let req = RpcRequest::new(RpcId::Number(7), "daemon.get_limits", None);
        let resp = handle_off_thread(&core, req).await;
        assert_eq!(resp.id, RpcId::Number(7));
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    #[tokio::test]
    async fn a_lookup_that_panics_is_answered_with_an_internal_error() {
        let resp = answer_guarded(RpcId::Number(9), async {
            panic!("a lookup went wrong");
        })
        .await;
        assert_eq!(resp.id, RpcId::Number(9));
        assert_eq!(resp.error.map(|e| e.code), Some(CODE_INTERNAL_ERROR));
    }

    #[tokio::test]
    async fn a_lookup_that_answers_is_passed_on() {
        let resp = answer_guarded(RpcId::Number(3), async {
            RpcResponse::success(RpcId::Number(3), serde_json::json!({"ok": true}))
        })
        .await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }
}
