use crate::daemon::ai_rules::{self, FolderVerdict};
use crate::daemon::folder_check::{self, FolderProblem};
use crate::daemon::queue_store::{QueueSnapshot, QueueStore, QUEUE_VERSION};
use crate::daemon::saved_answers::SavedAnswers;
use crate::daemon::secrets::SecretStore;
use crate::daemon::task::TaskRecord;
use crate::daemon::video_run;
use crate::daemon::video_task::{self, ExtractorUpdateGate};
use crate::daemon::{defaults, fair_share, queue_order, sign_in};
use crate::engine::{self, build_client, DownloadRequest, Outcome};
use crate::error::Error;
use crate::ipc::protocol::*;
use crate::video::{parse_quality, Quality};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use url::Url;

/// Downloads that run at once unless the user changes it.
pub const DEFAULT_MAX_ACTIVE: usize = 3;
/// Highest accepted `max_active`.
pub const MAX_ACTIVE_LIMIT: usize = 32;
/// Lowest accepted speed cap. Slower caps would make pause and cancel sluggish,
/// because a connection waits out its throttle delay before noticing.
pub const MIN_BYTES_PER_SEC: u64 = 16 * 1024;
const MAX_CONNECTIONS: usize = 16;

/// How often `wait_until_settled` re-checks task states.
const SETTLE_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub struct DaemonState {
    pub downloads: HashMap<String, Arc<Mutex<TaskRecord>>>,
    /// Every download id in queue order. Queued downloads start in this order.
    pub order: Vec<String>,
    pub next_id: u64,
    pub start_time: Instant,
    pub is_shutting_down: bool,
    pub limits: DaemonLimits,
    /// Defaults for new downloads, as saved.
    pub defaults: SavedDefaults,
}

impl DaemonState {
    /// Every download's record, in queue order.
    pub fn in_order(&self) -> impl Iterator<Item = &Arc<Mutex<TaskRecord>>> {
        self.order.iter().filter_map(|id| self.downloads.get(id))
    }
}

/// Give each running download its fair share of the overall speed cap.
/// Called whenever downloads start or stop, and on every telemetry tick.
fn rebalance_shares(state: &DaemonState, now: Instant) {
    let running: Vec<_> = state
        .in_order()
        .filter(|t| t.lock().unwrap().running)
        .collect();
    let demands: Vec<_> = running
        .iter()
        .map(|t| {
            let t = t.lock().unwrap();
            let held_back = t
                .share_limiter
                .held_back_within(fair_share::HELD_BACK_WINDOW);
            fair_share::demand(
                t.speed_bps,
                t.share_limiter.bytes_per_sec(),
                t.max_bytes_per_sec(),
                t.speed_is_settled(now) && !held_back,
            )
        })
        .collect();
    let shares = fair_share::fair_shares(state.limits.max_bytes_per_sec, &demands);
    for (task, share) in running.iter().zip(shares) {
        task.lock().unwrap().share_limiter.set_bytes_per_sec(share);
    }
}

/// A download's folder must be usable before it is queued, so a bad one is
/// reported to the client (under the Add dialog's Folder field) instead of
/// failing later in the table.
pub(super) fn check_download_folder(folder: &std::path::Path) -> Result<(), RpcError> {
    folder_check::check_folder(folder).map_err(|problem| {
        folder_check::blocked_error(&problem).unwrap_or_else(|| match problem {
            FolderProblem::CantWrite(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                RpcError::permission_denied(folder)
            }
            other => RpcError::invalid_path(folder, &other.to_string()),
        })
    })
}

/// Refuse to go on in a folder Windows Security keeps rustdm out of, so the
/// user is told how to allow it. Any other trouble with the folder is the
/// download's own to report.
fn refuse_blocked_folder(folder: &std::path::Path) -> Result<(), RpcError> {
    match folder_check::check_folder(folder) {
        Err(problem) => folder_check::blocked_error(&problem).map_or(Ok(()), Err),
        Ok(()) => Ok(()),
    }
}

/// A file name a client asked for must leave something once made safe.
pub(super) fn check_file_name(name: &str) -> Result<(), RpcError> {
    if crate::template::sanitize_component(name).is_empty() {
        return Err(RpcError::invalid_params(format!(
            "{name:?} is not a usable file name"
        )));
    }
    Ok(())
}

/// A speed cap must be 0 (none) or at least `MIN_BYTES_PER_SEC`.
/// What a client asked for when it added a link, once the defaults are filled in.
struct NewDownload {
    url: String,
    directory: std::path::PathBuf,
    filename: Option<String>,
    connections: u32,
    max_bytes_per_sec: u64,
    /// The quality asked for, with the text it was asked in.
    quality: Option<(Quality, String)>,
    added_by: Option<AddedBy>,
    from_browser: Option<crate::browsers::Browser>,
    /// A choice id from a browser lookup (spec 1f).
    wanted_choice: Option<String>,
    /// The link is a page: straight to the video lookup, no link check.
    page: bool,
    /// An AI download that waits for the user's OK, and why.
    wait: Option<WaitReason>,
    /// The AI app that added it, cleaned (AI downloads only).
    ai_app: Option<String>,
    /// The AI request it came in with (AI downloads only).
    request: Option<String>,
    /// The size the adding app checked, until the real one is known.
    size_hint: Option<u64>,
    /// The file's SHA-256, lower case (AI downloads only).
    sha256: Option<String>,
    /// Unix seconds: it waits in the queue until then.
    start_at: Option<u64>,
}

const SHA256_FORMAT: &str = "sha256 must be 64 hex digits.";

/// The SHA-256 an add carries, lower case: an AI's, or the user's from the
/// dashboard or `rdm`, never the browser's; only as 64 hex digits (spaces
/// around and either case allowed).
fn checked_sha256(params: &AddDownloadParams) -> Result<Option<String>, RpcError> {
    let Some(raw) = &params.sha256 else {
        return Ok(None);
    };
    // The page a browser download came from is not the project's word on its hash.
    if params.added_by == Some(AddedBy::Browser) {
        return Err(RpcError::invalid_params(
            "a browser download can't carry a sha256",
        ));
    }
    crate::tools::checksum::normalize_hash(raw)
        .map(Some)
        .ok_or_else(|| RpcError::invalid_params(SHA256_FORMAT))
}

/// How the AI rules apply on this machine (spec MCP1, section 4.3).
#[derive(Debug, Clone)]
pub(super) struct AiRuleSettings {
    /// The system folders AI downloads may never go into.
    blocked: Vec<std::path::PathBuf>,
    /// The home-network rule is off (tests: their server runs on 127.0.0.1).
    pub(super) local_network_ok: bool,
}

impl Default for AiRuleSettings {
    fn default() -> Self {
        Self {
            blocked: ai_rules::blocked_folders(),
            local_network_ok: false,
        }
    }
}

/// An add of `url` is turned away while the daemon shuts down, or while that
/// link is already queued or downloading.
fn refuse_unless_open(state: &DaemonState, url: &str) -> Result<(), RpcError> {
    if state.is_shutting_down {
        return Err(RpcError::daemon_shutting_down());
    }
    for task_lock in state.downloads.values() {
        let task = task_lock.lock().unwrap();
        let unfinished = matches!(
            task.status,
            DownloadStatus::Active
                | DownloadStatus::Queued
                | DownloadStatus::Pausing
                | DownloadStatus::Waiting
                | DownloadStatus::Choosing
        );
        if task.url == url && unfinished {
            return Err(RpcError::duplicate_download(url, &task.id));
        }
    }
    Ok(())
}

pub(super) fn validate_speed(bytes_per_sec: u64) -> Result<(), RpcError> {
    if bytes_per_sec != 0 && bytes_per_sec < MIN_BYTES_PER_SEC {
        return Err(RpcError::invalid_params(format!(
            "The speed cap must be at least {}K, or off",
            MIN_BYTES_PER_SEC / 1024
        )));
    }
    Ok(())
}

/// Owns every download and the queue rules. Lock order: `state`, then a task.
/// `persist` and `schedule` take the locks themselves, so call them with none held.
#[derive(Clone)]
pub struct DaemonCore {
    pub state: Arc<Mutex<DaemonState>>,
    pub client: reqwest::Client,
    /// For what an AI app asks for: a redirect doesn't lead it to this
    /// computer or the home network.
    pub ai_client: reqwest::Client,
    pub telemetry_tx: broadcast::Sender<TelemetryTick>,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
    store: Option<Arc<QueueStore>>,
    /// Folder holding the queue file and the log, when the queue is saved.
    data_dir: Option<std::path::PathBuf>,
    /// Fetches and updates yt-dlp, ffmpeg and deno. `None` for a core that keeps
    /// its queue in memory only.
    pub(crate) tools: Option<Arc<crate::tools::ToolStore>>,
    /// Browser cookies of downloads that came with them, when the queue is saved.
    pub(super) secrets: Option<Arc<SecretStore>>,
    /// Lets extractor errors ask for a newer yt-dlp once an hour, daemon-wide.
    pub(super) extractor_gate: Arc<ExtractorUpdateGate>,
    /// Final names that running video downloads have claimed but not yet
    /// written, so two of them never take the same one.
    pub(super) claimed_names: Arc<Mutex<std::collections::HashSet<std::path::PathBuf>>>,
    /// Videos looked up for the browser before a click (spec 1f).
    pub(super) saved_answers: Arc<SavedAnswers>,
    /// The browser's lookup still running: joined by a call for the same
    /// video, stopped by a call for another.
    pub(super) hover_running: Arc<Mutex<Option<crate::daemon::hover_lookup::RunningLookup>>>,
    pub(super) ai_rules: AiRuleSettings,
    /// How a finished download is checked against its SHA-256.
    pub(super) check: super::file_check::CheckSettings,
    /// Where Google Drive and Dropbox are.
    pub(super) cloud: crate::cloud::CloudHosts,
    /// How a download with network trouble looks for the internet.
    pub(super) internet: super::internet::Internet,
    /// Dashboards open now: connections that follow the progress.
    pub(super) dashboards: Arc<std::sync::atomic::AtomicUsize>,
    /// What AI apps did (spec MCP2b, section 6).
    pub(super) activity: Arc<Mutex<super::activity::ActivityLog>>,
    /// A page the browser asked to find files on, until the dashboard takes it.
    pub(super) page_ask: Arc<Mutex<Option<String>>>,
    pub(super) seen_pages: Arc<Mutex<super::seen_pages::SeenPages>>,
    pub(super) found_pages: Arc<Mutex<super::seen_pages::FoundPages>>,
    pub(super) parts_tabs: Arc<Mutex<super::parts_tabs::PartsTabs>>,
}

impl Default for DaemonCore {
    fn default() -> Self {
        Self::new()
    }
}

impl DaemonCore {
    /// A daemon core that keeps its queue in memory only.
    pub fn new() -> Self {
        Self::from_snapshot(None, None)
    }

    /// A daemon core that restores its queue from `store` and saves every change to it.
    pub fn with_store(store: QueueStore) -> std::io::Result<Self> {
        let snapshot = store.load()?;
        if let Some(ref s) = snapshot {
            tracing::info!(
                "restored {} downloads from {}",
                s.downloads.len(),
                store.path().display()
            );
        }
        Ok(Self::from_snapshot(snapshot, Some(store)))
    }

    fn from_snapshot(snapshot: Option<QueueSnapshot>, store: Option<QueueStore>) -> Self {
        let limits = snapshot
            .as_ref()
            .map(|s| s.limits.clone())
            .unwrap_or(DaemonLimits {
                max_active: DEFAULT_MAX_ACTIVE,
                max_bytes_per_sec: 0,
                speed_until: None,
                cap_before_ai: None,
            });

        let defaults = snapshot
            .as_ref()
            .map(|s| s.defaults.clone())
            .unwrap_or_default();

        let data_dir = store
            .as_ref()
            .and_then(|s| s.path().parent())
            .map(|p| p.to_path_buf());
        if let Some(dir) = &data_dir {
            video_task::sweep_lookup_files(dir);
        }
        let secrets = data_dir
            .as_deref()
            .map(|d| Arc::new(SecretStore::in_dir(d)));

        let mut downloads = HashMap::new();
        let mut order = Vec::new();
        let mut next_id = 0;
        let mut restored_changes = false;
        if let Some(snapshot) = snapshot {
            next_id = snapshot.next_id;
            // Saved in queue order.
            for saved in snapshot.downloads {
                next_id = next_id.max(download_id_number(&saved.id));
                let mut rec = TaskRecord::from_saved(saved);
                restored_changes |= sign_in::restore(secrets.as_deref(), &mut rec);
                order.push(rec.id.clone());
                downloads.insert(rec.id.clone(), Arc::new(Mutex::new(rec)));
            }
        }
        if let Some(secrets) = &secrets {
            let records: Vec<_> = downloads.values().map(|t| t.lock().unwrap()).collect();
            let records: Vec<&TaskRecord> = records.iter().map(|r| &**r).collect();
            sign_in::sweep(secrets, &records);
        }

        let client = build_client();
        let tools = data_dir.as_deref().and_then(|dir| {
            crate::tools::ToolStore::open(dir.join("tools"), client.clone())
                .map(Arc::new)
                .map_err(|e| tracing::warn!("tools folder unavailable: {e}"))
                .ok()
        });

        let activity = data_dir
            .as_deref()
            .map(super::activity::ActivityLog::open)
            .unwrap_or_default();
        let (telemetry_tx, _) = broadcast::channel(1024);
        let core = Self {
            state: Arc::new(Mutex::new(DaemonState {
                downloads,
                order,
                next_id,
                start_time: Instant::now(),
                is_shutting_down: false,
                limits,
                defaults,
            })),
            client,
            ai_client: engine::build_ai_client(),
            telemetry_tx,
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
            data_dir,
            store: store.map(Arc::new),
            tools,
            secrets,
            extractor_gate: Arc::default(),
            claimed_names: Arc::default(),
            saved_answers: Arc::default(),
            hover_running: Arc::default(),
            ai_rules: AiRuleSettings::default(),
            check: Default::default(),
            cloud: crate::cloud::CloudHosts::default(),
            internet: super::internet::Internet::Real,
            dashboards: Arc::default(),
            activity: Arc::new(Mutex::new(activity)),
            page_ask: Arc::default(),
            seen_pages: Arc::default(),
            found_pages: Arc::default(),
            parts_tabs: Arc::default(),
        };
        if restored_changes {
            core.persist();
        }
        core
    }

    /// Folder holding the queue file and the log, if this core saves its queue.
    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }

    pub fn shutdown(&self) {
        {
            let mut state = self.state.lock().unwrap();
            state.is_shutting_down = true;
            for task_lock in state.downloads.values() {
                let mut task = task_lock.lock().unwrap();
                if !task.running {
                    continue;
                }
                if let Some(ref tx) = task.cancel_tx {
                    let _ = tx.send(true);
                }
                if task.status == DownloadStatus::Active {
                    task.status = DownloadStatus::Pausing;
                    task.resume_after_restart = true;
                }
            }
        }
        self.persist();
        self.shutdown_notify.notify_waiters();
    }

    pub fn is_shutting_down(&self) -> bool {
        self.state.lock().unwrap().is_shutting_down
    }

    /// Wait until no download is still running or saving its state.
    /// Returns false if some were still busy when `timeout` ran out.
    pub async fn wait_until_settled(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.has_running_tasks() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
        }
    }

    fn has_running_tasks(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.downloads.values().any(|t| t.lock().unwrap().running)
    }

    pub(super) fn get_task(&self, id: &str) -> Result<Arc<Mutex<TaskRecord>>, RpcError> {
        let state = self.state.lock().unwrap();
        state
            .downloads
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::download_not_found(id))
    }

    pub fn add_download(&self, params: AddDownloadParams) -> Result<DownloadSummary, RpcError> {
        // A download caught from a part page opened as a tab (N1f B) goes to
        // its list's folder.
        match self.parts_catch_for(&params) {
            Some(catch) => {
                let added =
                    self.add_download_as(super::parts_rpc::as_part(params, &catch), true)?;
                self.parts_caught(&catch, &added.id);
                Ok(added)
            }
            None => self.add_download_as(params, false),
        }
    }

    /// Add a download; `part` (from a parts list) skips every wait: the user
    /// pressed the download button and the folder is chosen.
    fn add_download_as(
        &self,
        params: AddDownloadParams,
        part: bool,
    ) -> Result<DownloadSummary, RpcError> {
        Url::parse(&params.url)
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {}", e)))?;
        let params = self.cloud_add(params)?;
        // Every field the client left out comes from the defaults.
        let defaults = self.get_defaults();
        let max_bytes_per_sec = params
            .max_bytes_per_sec
            .unwrap_or(defaults.max_bytes_per_sec);
        validate_speed(max_bytes_per_sec)?;
        let quality = params
            .quality
            .as_deref()
            .map(|text| {
                parse_quality(text)
                    .map(|quality| (quality, text.to_string()))
                    .map_err(RpcError::invalid_params)
            })
            .transpose()?;
        if quality.is_some() && params.choice_id.is_some() {
            return Err(RpcError::invalid_params(
                "give choice_id or quality, not both",
            ));
        }
        if let Some(name) = &params.filename {
            check_file_name(name)?;
        }
        let sha256 = checked_sha256(&params)?;
        let start_at = params.start_at.filter(|at| *at > crate::when::now_unix());

        let asked_folder = params.destination.clone();
        let mut directory = super::place::folder_for(&params, &defaults);
        let wait = match params.added_by {
            _ if part => None,
            Some(AddedBy::Ai) => self
                .ai_wait(&params, &directory, &defaults.folder)
                .inspect_err(|e| self.note_refused(&params.url, params.ai_app.as_deref(), e))?
                .or(defaults
                    .ask_before_ai_downloads
                    .then_some(WaitReason::AskMe)),
            _ => super::place::browser_wait(&params, &defaults),
        };
        match &wait {
            // Not touched until the user allows it (spec MCP1, 4.3): the folder
            // is checked then. It is kept worked out, as the user is shown it.
            Some(WaitReason::OutsideFolder { folder }) => directory = folder.clone(),
            // Only offered so far; the folder the user picks is checked then.
            Some(WaitReason::ChooseFolder) => {}
            _ => check_download_folder(&directory)?,
        }
        let validated = params.context.as_ref().map(sign_in::validate).transpose()?;
        // Turn the add away before paying for a client when it will be turned away anyway.
        self.refuse_unless_open_for(&params.url)?;
        let for_ai = params.added_by == Some(AddedBy::Ai);
        let context = validated
            .map(|context| sign_in::with_client(context, for_ai))
            .transpose()?;

        let task = {
            let mut state = self.state.lock().unwrap();
            refuse_unless_open(&state, &params.url)?;
            // An AI asking for a file the user already has gets its path instead.
            if params.added_by == Some(AddedBy::Ai) && !params.again {
                if let Some(found) = super::duplicates::already_have(&state, &params.url) {
                    return Err(RpcError::already_downloaded(&found));
                }
            }

            // Started again from the browser, with a fresh sign-in: carry on
            // with the stopped download, from its partial file. Anything less
            // (no cookies, another folder or name) is a different download.
            let ask = sign_in::AddRequest {
                url: &params.url,
                folder: asked_folder.as_deref(),
                file_name: params.filename.as_deref(),
            };
            let continuing = context
                .as_ref()
                .filter(|c| !c.context.cookies.is_empty())
                .and_then(|c| Some((sign_in::stopped_download_of(&state, &ask)?, c)));
            match continuing {
                Some((stopped, checked)) => self.continue_stopped(&stopped, checked),
                None => {
                    let connections = params
                        .connections
                        .unwrap_or(defaults.connections as usize)
                        .clamp(1, MAX_CONNECTIONS) as u32;
                    self.insert_new_download(
                        &mut state,
                        NewDownload {
                            url: params.url,
                            directory,
                            filename: params.filename,
                            connections,
                            max_bytes_per_sec,
                            quality,
                            added_by: params.added_by,
                            from_browser: params.from_browser,
                            wanted_choice: params.choice_id,
                            page: params.page == Some(true),
                            wait,
                            sha256,
                            ai_app: match params.added_by {
                                Some(AddedBy::Ai) => {
                                    params.ai_app.as_deref().and_then(ai_rules::clean_app_name)
                                }
                                _ => None,
                            },
                            request: params
                                .request
                                .filter(|_| params.added_by == Some(AddedBy::Ai)),
                            size_hint: params.size_hint,
                            start_at,
                        },
                        context.as_ref(),
                    )
                }
            }
        };
        self.persist();
        self.schedule();
        // After scheduling, so the summary shows a download that started.
        let summary = task.lock().unwrap().to_summary();
        if summary.added_by == Some(AddedBy::Ai) {
            self.note_added(&summary);
        }
        Ok(summary)
    }

    /// The AI rules for an add (spec MCP1, section 4.3): a sign-in or a system
    /// folder is refused; outside the download folder or on the home network,
    /// the download waits for the user's OK.
    fn ai_wait(
        &self,
        params: &AddDownloadParams,
        directory: &std::path::Path,
        download_folder: &std::path::Path,
    ) -> Result<Option<WaitReason>, RpcError> {
        if let Some(context) = &params.context {
            ai_rules::refuse_sign_in(context).map_err(RpcError::invalid_params)?;
        }
        // Before anything looks at the path: Windows would connect to the server.
        if ai_rules::is_network_path(directory) {
            return Err(RpcError::invalid_params(ai_rules::NETWORK_PATH));
        }
        let rules = &self.ai_rules;
        match ai_rules::folder_verdict(directory, download_folder, &rules.blocked) {
            FolderVerdict::Blocked => Err(RpcError::invalid_params(ai_rules::BLOCKED_FOLDER)),
            FolderVerdict::Outside => Ok(Some(WaitReason::OutsideFolder {
                folder: ai_rules::normalise(directory),
            })),
            FolderVerdict::Inside if rules.local_network_ok => Ok(None),
            FolderVerdict::Inside => Ok(Url::parse(&params.url)
                .ok()
                .and_then(|url| ai_rules::local_host(&url))
                .map(|host| WaitReason::LocalNetwork { host })),
        }
    }

    /// Use `blocked` as the system folders AI downloads may never go into. For tests.
    pub fn with_ai_blocked_folders(mut self, blocked: Vec<std::path::PathBuf>) -> Self {
        self.ai_rules.blocked = blocked;
        self
    }

    /// Turn the home-network rule off. For tests, whose servers run on 127.0.0.1.
    pub fn allowing_local_network(mut self) -> Self {
        self.ai_rules.local_network_ok = true;
        self
    }

    /// `download.allow`: start a download that waits for the user's OK.
    pub fn allow_download(&self, id: &str) -> Result<DownloadSummary, RpcError> {
        let task_lock = self.get_task(id)?;
        {
            let mut task = task_lock.lock().unwrap();
            if task.status != DownloadStatus::Waiting {
                return Err(RpcError::invalid_params(format!("{id} is not waiting")));
            }
            // Its folder is picked with `download.place`.
            if task.wait_reason == Some(WaitReason::ChooseFolder) {
                return Err(RpcError::invalid_params(format!(
                    "{id} is waiting for a folder"
                )));
            }
            if matches!(task.wait_reason, Some(WaitReason::OutsideFolder { .. })) {
                check_download_folder(&task.directory)?;
            }
            task.wait_reason = None;
            task.requeue();
        }
        self.persist();
        self.schedule();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }

    /// Refuse an add of `url` while the daemon is shutting down or already
    /// downloads it.
    fn refuse_unless_open_for(&self, url: &str) -> Result<(), RpcError> {
        refuse_unless_open(&self.state.lock().unwrap(), url)
    }

    /// Carry on a stopped download with the fresh sign-in the browser brought.
    /// Called with the state lock held, so nothing changed it since it was chosen.
    fn continue_stopped(
        &self,
        stopped: &Arc<Mutex<TaskRecord>>,
        checked: &sign_in::CheckedContext,
    ) -> Arc<Mutex<TaskRecord>> {
        {
            let mut task = stopped.lock().unwrap();
            task.set_context(&checked.context, checked.client.clone());
            task.requeue();
            // A fresh sign-in may turn a sign-in page into the file: check the link first.
            task.lookup_next = false;
            // Saved under the task's lock, so a cancel cannot slip in between.
            self.keep_secret(&task, &checked.context.cookies);
            sign_in::log_context(&task.id, &checked.context, "continued with");
        }
        Arc::clone(stopped)
    }

    /// Put a new download in the queue. Called with the state lock held.
    fn insert_new_download(
        &self,
        state: &mut DaemonState,
        new: NewDownload,
        context: Option<&sign_in::CheckedContext>,
    ) -> Arc<Mutex<TaskRecord>> {
        state.next_id += 1;
        let id = format!("dl_{}", state.next_id);
        let mut task = TaskRecord::new(
            id.clone(),
            new.url,
            new.directory,
            new.filename,
            new.connections,
        );
        task.speed_limiter.set_bytes_per_sec(new.max_bytes_per_sec);
        task.added_by = new.added_by;
        task.from_browser = new.from_browser;
        task.wanted_choice = new.wanted_choice;
        task.lookup_next = new.page;
        if task.added_by == Some(AddedBy::Ai) {
            tracing::info!("{id} added by {}", ai_rules::who(new.ai_app.as_deref()));
        }
        task.ai_app = new.ai_app;
        task.request = new.request;
        task.size_hint = new.size_hint;
        task.schedule.start_at = new.start_at;
        task.sha256 = new.sha256;
        if let Some(reason) = new.wait {
            task.status = DownloadStatus::Waiting;
            task.wait_reason = Some(reason);
        }
        (task.quality, task.quality_text) = match new.quality {
            Some((quality, text)) => (Some(quality), Some(text)),
            None => (None, None),
        };
        if let Some(checked) = context {
            task.set_context(&checked.context, checked.client.clone());
            self.keep_secret(&task, &checked.context.cookies);
            sign_in::log_context(&id, &checked.context, "added with");
        }
        let task = Arc::new(Mutex::new(task));
        state.order.push(id.clone());
        state.downloads.insert(id, Arc::clone(&task));
        task
    }

    pub fn pause_download(&self, id: &str) -> Result<DownloadSummary, RpcError> {
        let task_lock = self.get_task(id)?;
        let summary = {
            let mut task = task_lock.lock().unwrap();
            // Paused by hand, it no longer starts by itself.
            task.schedule.start_at = None;
            match task.status {
                DownloadStatus::Completed => return Err(RpcError::cannot_pause_completed(id)),
                DownloadStatus::Queued => task.status = DownloadStatus::Paused,
                DownloadStatus::Retrying if !task.running => {
                    task.status = DownloadStatus::Paused;
                    task.retry_at = None;
                }
                DownloadStatus::Active | DownloadStatus::Retrying => {
                    task.status = DownloadStatus::Pausing;
                    if let Some(ref tx) = task.cancel_tx {
                        let _ = tx.send(true);
                    }
                }
                // Nothing runs while the user picks a quality, so there is
                // nothing to pause; like any other stopped download it stays as it is.
                DownloadStatus::Pausing
                | DownloadStatus::Paused
                | DownloadStatus::Failed
                | DownloadStatus::Cancelled
                | DownloadStatus::Choosing
                | DownloadStatus::Waiting => {}
            }
            task.to_summary()
        };
        self.persist();
        Ok(summary)
    }

    /// Put a paused, failed, or cancelled download back in the queue; it starts
    /// when a slot is free.
    pub fn resume_download(&self, id: &str) -> Result<DownloadSummary, RpcError> {
        let task_lock = self.get_task(id)?;
        // The check touches the disk, so no lock is held for it.
        let (stopped, folder) = {
            let task = task_lock.lock().unwrap();
            let stopped = matches!(
                task.status,
                DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled
            );
            (stopped, task.directory.clone())
        };
        if stopped {
            refuse_blocked_folder(&folder)?;
        }
        {
            let mut task = task_lock.lock().unwrap();
            match task.status {
                DownloadStatus::Completed => return Err(RpcError::already_completed(id)),
                DownloadStatus::Cancelled if task.running => {
                    return Err(RpcError::operation_in_progress(id, "cancelling"))
                }
                DownloadStatus::Pausing => {
                    return Err(RpcError::operation_in_progress(id, "pausing"))
                }
                // A download waiting for a quality stays so until one is chosen,
                // and one waiting for the user's OK until `download.allow`.
                // One that waits for its start time starts now.
                DownloadStatus::Queued => task.schedule.start_at = None,
                DownloadStatus::Active | DownloadStatus::Choosing | DownloadStatus::Waiting => {}
                // A stopped cancel continues from its partial file, or starts
                // over if `--delete` removed it.
                DownloadStatus::Paused
                | DownloadStatus::Failed
                | DownloadStatus::Retrying
                | DownloadStatus::Cancelled => {
                    task.forget_mismatched_copy();
                    task.requeue();
                    // Only `download.allow` ends a wait for the user's OK.
                    if task.wait_reason.is_some() {
                        task.status = DownloadStatus::Waiting;
                    }
                    // The user's `r` lets a video's links be refreshed again.
                    if let Some(plan) = task.video.as_mut() {
                        plan.refreshes.clear();
                    }
                }
            }
        }

        self.persist();
        self.schedule();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }

    pub fn cancel_download(
        &self,
        params: CancelDownloadParams,
    ) -> Result<DownloadSummary, RpcError> {
        let task_lock = self.get_task(&params.id)?;
        let summary = {
            let mut task = task_lock.lock().unwrap();
            if task.status == DownloadStatus::Completed {
                return Err(RpcError::already_completed(&params.id));
            }
            if task.status != DownloadStatus::Cancelled {
                task.status = DownloadStatus::Cancelled;
                task.resume_after_restart = false;
                if let Some(ref tx) = task.cancel_tx {
                    let _ = tx.send(true);
                }
                if task.drop_cookies() {
                    self.delete_secret(&task.id);
                }
            }
            if params.delete_partial {
                if task.running {
                    // The engine still has the files open; delete them once it stops.
                    task.delete_on_stop = true;
                } else {
                    task.delete_partial_files();
                }
            }
            task.to_summary()
        };
        self.refresh_client(&task_lock);
        self.persist();
        Ok(summary)
    }

    /// Forget a download that is not running. Its files are left alone.
    pub fn remove_download(&self, id: &str) -> Result<DownloadSummary, RpcError> {
        let summary = {
            let mut state = self.state.lock().unwrap();
            let summary = {
                let task = state
                    .downloads
                    .get(id)
                    .ok_or_else(|| RpcError::download_not_found(id))?
                    .lock()
                    .unwrap();
                if task.running {
                    return Err(RpcError::operation_in_progress(id, "download"));
                }
                // Saves happen under the state lock too, so none is on its way.
                self.delete_secret(id);
                task.to_summary()
            };
            state.downloads.remove(id);
            state.order.retain(|x| x != id);
            summary
        };
        self.persist();
        Ok(summary)
    }

    /// Every download, in queue order.
    pub fn list_downloads(&self) -> Vec<DownloadSummary> {
        let state = self.state.lock().unwrap();
        state
            .in_order()
            .map(|t| t.lock().unwrap().to_summary())
            .collect()
    }

    /// Move a download within the queue. Running downloads keep running; the new
    /// order decides which queued download starts next.
    pub fn move_download(&self, params: MoveDownloadParams) -> Result<DownloadSummary, RpcError> {
        let task_lock = {
            let mut state = self.state.lock().unwrap();
            let order = queue_order::moved(&state.order, &params.id, params.position)
                .ok_or_else(|| RpcError::download_not_found(&params.id))?;
            state.order = order;
            state
                .downloads
                .get(&params.id)
                .cloned()
                .ok_or_else(|| RpcError::download_not_found(&params.id))?
        };
        self.persist();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }

    /// Cap one download's speed, or remove its cap with 0. Takes effect at once,
    /// including for a download that is running.
    pub fn set_download_speed(
        &self,
        params: SetDownloadSpeedParams,
    ) -> Result<DownloadSummary, RpcError> {
        validate_speed(params.max_bytes_per_sec)?;
        let task_lock = self.get_task(&params.id)?;
        let summary = {
            let mut task = task_lock.lock().unwrap();
            let before = task.max_bytes_per_sec();
            let running = task.schedule.speed_until;
            let (cap, kept) = super::timers::cap_with_ai(
                params.by,
                params.max_bytes_per_sec,
                params.for_secs.is_some(),
                running.map_or(before, |timed| timed.then_bytes_per_sec),
                task.schedule.cap_before_ai,
            );
            task.schedule.speed_until = super::timers::timed_cap(
                params.for_secs,
                crate::when::now_unix(),
                before,
                running,
            )?;
            task.schedule.cap_before_ai = kept;
            task.speed_limiter.set_bytes_per_sec(cap);
            task.to_summary()
        };
        self.persist();
        Ok(summary)
    }

    pub fn get_status(&self, id: &str) -> Result<DownloadSummary, RpcError> {
        let summary = self.get_task(id)?.lock().unwrap().to_summary();
        Ok(summary)
    }

    pub fn limits(&self) -> DaemonLimits {
        self.state.lock().unwrap().limits.clone()
    }

    /// Defaults for new downloads, with the built-in values filled in.
    pub fn get_defaults(&self) -> DownloadDefaults {
        defaults::resolve(&self.state.lock().unwrap().defaults)
    }

    /// Change the defaults for new downloads; fields left out are kept.
    pub fn set_defaults(&self, params: SetDefaultsParams) -> Result<DownloadDefaults, RpcError> {
        defaults::check_folder(&params)?;
        let resolved = {
            let mut state = self.state.lock().unwrap();
            state.defaults = defaults::updated(&state.defaults, params, validate_speed)?;
            defaults::resolve(&state.defaults)
        };
        self.persist();
        Ok(resolved)
    }

    /// Change the queue limits. When `max_active` drops below the number running,
    /// the downloads furthest down the queue are stopped and queued again; they
    /// resume from their state files once a slot is free.
    pub fn set_limits(&self, params: SetLimitsParams) -> Result<DaemonLimits, RpcError> {
        if let Some(n) = params.max_active {
            if !(1..=MAX_ACTIVE_LIMIT).contains(&n) {
                return Err(RpcError::invalid_params(format!(
                    "Downloads at once must be between 1 and {MAX_ACTIVE_LIMIT}"
                )));
            }
        }
        if let Some(bps) = params.max_bytes_per_sec {
            validate_speed(bps)?;
        }

        let limits = {
            let mut state = self.state.lock().unwrap();
            if let Some(n) = params.max_active {
                state.limits.max_active = n;
            }
            if let Some(bps) = params.max_bytes_per_sec {
                let before = state.limits.max_bytes_per_sec;
                let running = state.limits.speed_until;
                let (cap, kept) = super::timers::cap_with_ai(
                    params.by,
                    bps,
                    params.speed_for_secs.is_some(),
                    running.map_or(before, |timed| timed.then_bytes_per_sec),
                    state.limits.cap_before_ai,
                );
                state.limits.speed_until = super::timers::timed_cap(
                    params.speed_for_secs,
                    crate::when::now_unix(),
                    before,
                    running,
                )?;
                state.limits.cap_before_ai = kept;
                state.limits.max_bytes_per_sec = cap;
            }
            state.limits.clone()
        };
        self.requeue_extra_downloads();
        self.persist();
        self.schedule();
        Ok(limits)
    }

    /// Stop the downloads beyond `max_active`, furthest down the queue first, and
    /// put them back in the queue. Their engines save state as they stop.
    fn requeue_extra_downloads(&self) {
        let state = self.state.lock().unwrap();
        let mut downloading = 0;
        for task_lock in state.in_order() {
            let mut task = task_lock.lock().unwrap();
            let downloading_now = task.running
                && matches!(
                    task.status,
                    DownloadStatus::Active | DownloadStatus::Retrying
                );
            if !downloading_now {
                continue;
            }
            downloading += 1;
            if downloading <= state.limits.max_active {
                continue;
            }
            task.status = DownloadStatus::Queued;
            if let Some(ref tx) = task.cancel_tx {
                let _ = tx.send(true);
            }
        }
    }

    /// Start queued downloads in queue order until `max_active` are running.
    /// Downloads still stopping count as running, since they hold connections.
    pub fn schedule(&self) {
        let state = self.state.lock().unwrap();
        if state.is_shutting_down {
            return;
        }

        let now = crate::when::now_unix();
        let mut running = 0;
        let mut queued = Vec::new();
        for task_lock in state.in_order() {
            let task = task_lock.lock().unwrap();
            if task.running {
                running += 1;
            } else if task.status == DownloadStatus::Queued
                && !task.client_pending
                && !super::timers::waits_for_its_time(&task, now)
            {
                queued.push(Arc::clone(task_lock));
            }
        }

        let free = state.limits.max_active.saturating_sub(running);
        for task_lock in queued.into_iter().take(free) {
            self.start_task(&task_lock);
        }
        rebalance_shares(&state, Instant::now());
    }

    /// Spawn the engine for a queued task: a resume when its state file exists,
    /// otherwise a fresh download. Called by `schedule` with the state lock held.
    fn start_task(&self, task_lock: &Arc<Mutex<TaskRecord>>) {
        let mut task = task_lock.lock().unwrap();
        // One that waits for its client starts when `refresh_client` has built it.
        if task.running || task.status != DownloadStatus::Queued || task.client_pending {
            return;
        }

        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let resume_from = task.state_file().filter(|p| p.exists());
        // Stopped or restarted while its file was being checked: the file is
        // whole, so only the check runs again.
        let check_only = match (&task.checksum, &task.output) {
            (Some(ChecksumState::Checking), Some(path)) if path.is_file() => Some(path.clone()),
            _ => None,
        };
        if check_only.is_none() && task.checksum == Some(ChecksumState::Checking) {
            // Its file is gone: it downloads again and is checked at the end.
            task.checksum = None;
        }
        let progress = task.start_progress(resume_from.is_some() || check_only.is_some());

        task.status = DownloadStatus::Active;
        task.running = true;
        task.cancel_tx = Some(cancel_tx);
        task.error_message = None;
        task.begin_run();

        // The requested name is a value for {name}, never part of the template,
        // so it is sanitized and cannot reach outside the folder.
        let template = "{downloads}/{name}".to_string();
        let file_name = task.requested_name.clone();
        let url = task.url.clone();
        let directory = task.directory.clone();
        let connections = task.connections;
        let shared = if task.is_from_ai() {
            &self.ai_client
        } else {
            &self.client
        };
        let client = task.client.clone().unwrap_or_else(|| shared.clone());
        let core = self.clone();
        let record = Arc::clone(task_lock);
        let fresh = resume_from.is_none();
        let video_cancel = cancel_rx.clone();
        let check_cancel = cancel_rx.clone();

        tokio::spawn(async move {
            if let Some(path) = check_only {
                let whole = Ok(Outcome::Completed { path, steals: 0 });
                let outcome = core.check_finished(&record, whole, cancel_rx).await;
                core.finish_task(&record, outcome);
                return;
            }
            // A download that already has a video plan needs no link check.
            if core
                .continue_video_plan(&record, video_cancel.clone())
                .await
            {
                return;
            }
            let outcome = match resume_from {
                Some(state_file) => {
                    engine::resume_with_options(
                        &client,
                        &state_file,
                        None,
                        Some(progress),
                        Some(cancel_rx),
                    )
                    .await
                }
                None => match Url::parse(&url) {
                    Ok(url) => {
                        let req = DownloadRequest {
                            url,
                            template,
                            file_name,
                            downloads_dir: directory,
                            connections,
                            progress,
                            cancel: Some(cancel_rx),
                            max_request_bytes: None,
                        };
                        engine::download(&client, req).await
                    }
                    Err(e) => Err(Error::Protocol(format!("invalid URL: {e}"))),
                },
            };
            let outcome = core.cloud_page_to_error(&record, outcome).await;
            // A playlist is read as a video, a web page may be a video page.
            let Some(outcome) = core
                .playlist_to_video(&record, outcome, video_cancel.clone(), fresh)
                .await
            else {
                return;
            };
            if let Some(outcome) = core
                .web_page_to_video(&record, outcome, video_cancel, fresh)
                .await
            {
                let outcome = core.check_finished(&record, outcome, check_cancel).await;
                core.finish_task(&record, outcome);
            }
        });
    }

    pub(super) fn finish_task(
        &self,
        record: &Arc<Mutex<TaskRecord>>,
        outcome: Result<Outcome, Error>,
    ) {
        {
            let mut rec = record.lock().unwrap();
            let had_cookies = rec.has_cookies;
            rec.apply_outcome(outcome);
            if rec.status == DownloadStatus::Completed {
                if let Some(path) = &rec.output {
                    if let Err(e) = crate::zone_mark::mark_from_internet(path, &rec.url) {
                        tracing::debug!(id = %rec.id, "no from-the-internet mark: {e}");
                    }
                }
            }
            if rec.delete_on_stop {
                rec.delete_partial_files();
                rec.delete_on_stop = false;
            }
            // Done, or turned down by the site: the cookies are of no more use.
            if had_cookies && !rec.has_cookies {
                self.delete_secret(&rec.id);
            }
        }
        self.refresh_client(record);
        self.unpack_if_wanted(record);
        self.persist();
        self.schedule();
    }

    /// Put downloads whose retry wait is over back in the queue.
    pub fn retry_due_downloads(&self) {
        let now = Instant::now();
        let mut any = false;
        {
            let state = self.state.lock().unwrap();
            if state.is_shutting_down {
                return;
            }
            for task_lock in state.downloads.values() {
                let mut task = task_lock.lock().unwrap();
                if task.retry_is_due(now) {
                    task.status = DownloadStatus::Queued;
                    task.retry_at = None;
                    any = true;
                }
            }
        }
        if any {
            self.persist();
            self.schedule();
        }
    }

    pub fn tick_telemetry(&self) {
        let mut changed = false;
        {
            let state = self.state.lock().unwrap();
            let now = Instant::now();

            for task_lock in state.downloads.values() {
                let mut task = task_lock.lock().unwrap();
                if task.status != DownloadStatus::Active {
                    continue;
                }
                changed |= task.sync_from_progress();
                video_task::refresh_step(&mut task);
                video_run::refresh_stream_step(&mut task);
                let current_bytes = task.measure(now);
                let speed = task.speed_bps;

                let segments = task
                    .progress
                    .completed
                    .lock()
                    .unwrap()
                    .ranges()
                    .iter()
                    .map(|r| SegmentProgress {
                        start: r.start,
                        end: r.end,
                        downloaded_bytes: r.len(),
                        state: "completed".to_string(),
                    })
                    .collect();

                let lanes: Vec<SegmentProgress> = task
                    .progress
                    .lane_snapshots()
                    .into_iter()
                    .map(|lane| SegmentProgress {
                        start: lane.start,
                        end: lane.end,
                        downloaded_bytes: lane.cursor.saturating_sub(lane.start),
                        state: if lane.cursor < lane.end {
                            "active"
                        } else {
                            "done"
                        }
                        .to_string(),
                    })
                    .collect();
                let pieces = task
                    .pieces_counter
                    .as_deref()
                    .map(super::video_pieces::piece_map);
                let active_connections = match &pieces {
                    Some(map) => map.running.len(),
                    None if lanes.is_empty() => task.connections as usize,
                    None => lanes.iter().filter(|l| l.state == "active").count(),
                };

                let tick = TelemetryTick {
                    id: task.id.clone(),
                    downloaded_bytes: current_bytes,
                    total_bytes: task.total_bytes,
                    speed_bps: speed,
                    active_connections,
                    segments,
                    lanes,
                    stall: if video_task::is_waiting_on_video_work(&task) {
                        None
                    } else {
                        task.stall(now)
                    },
                    step: task.step.clone(),
                    pieces,
                };
                let _ = self.telemetry_tx.send(tick);
            }
            rebalance_shares(&state, now);
        }

        if changed {
            self.persist();
        }
    }

    fn snapshot(&self) -> QueueSnapshot {
        let state = self.state.lock().unwrap();
        let downloads = state
            .in_order()
            .map(|t| t.lock().unwrap().to_saved())
            .collect();
        QueueSnapshot {
            version: QUEUE_VERSION,
            next_id: state.next_id,
            limits: state.limits.clone(),
            defaults: state.defaults.clone(),
            downloads,
        }
    }

    /// Save the queue to disk if this core has a store. Failures are logged; the
    /// daemon keeps running on its in-memory queue.
    pub(super) fn persist(&self) {
        let Some(ref store) = self.store else {
            return;
        };
        if let Err(e) = store.save(&self.snapshot()) {
            tracing::warn!(
                "failed to save download queue to {}: {}",
                store.path().display(),
                e
            );
        }
    }
}
