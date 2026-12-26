use crate::daemon::internet::Seen;
use crate::daemon::queue_store::SavedDownload;
use crate::daemon::speed::SpeedMeter;
use crate::daemon::video_fields::{
    forget_stream_files, read_saved_quality, record_stream_file, summarize, video_leftovers,
};
use crate::engine::{Outcome, PauseReason, Progress};
use crate::error::{
    is_sign_in_status, link_status_message, sign_in_expired_message, web_page_with_cookies_message,
    Error,
};
use crate::ipc::protocol::{
    AddedBy, ChecksumState, DownloadStatus, DownloadSummary, ScanState, Schedule, UnpackState,
    WaitReason,
};
use crate::limiter::RateLimiter;
use crate::request_context::RequestContext;
use crate::state::{part_path, state_path};
use crate::template::{native_path, sanitize_component};
use crate::tools::Tool;
use crate::video::{Quality, VideoPlan};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Automatic retries in a row, without progress in between, before a download fails.
pub const MAX_AUTO_RETRIES: u32 = 5;
/// Wait before the first automatic retry; each later one waits twice as long.
const FIRST_RETRY_DELAY: Duration = Duration::from_secs(3);
pub(super) const MAX_RETRY_DELAY: Duration = Duration::from_secs(120);

/// Wait before automatic retry number `done + 1`.
pub fn auto_retry_delay(done: u32) -> Duration {
    FIRST_RETRY_DELAY
        .saturating_mul(1 << done.min(16))
        .min(MAX_RETRY_DELAY)
}

/// In-memory representation of a tracked download task.
pub struct TaskRecord {
    pub id: String,
    pub url: String,
    /// Folder the download saves into.
    pub directory: PathBuf,
    /// File name the user asked for, if any.
    pub requested_name: Option<String>,
    pub filename: String,
    /// Final file path once the engine has chosen it.
    pub output: Option<PathBuf>,
    pub status: DownloadStatus,
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub progress: Arc<Progress>,
    pub cancel_tx: Option<tokio::sync::watch::Sender<bool>>,
    pub error_message: Option<String>,
    /// Speed averaged over the last few seconds.
    pub speed: SpeedMeter,
    /// Bytes on disk when the current engine run started.
    pub bytes_at_start: u64,
    /// Automatic retries since the download last made progress.
    pub retries: u32,
    /// When a `Retrying` download goes back into the queue.
    pub retry_at: Option<Instant>,
    /// What this `Retrying` download knows about the internet.
    pub internet: Seen,
    /// Since when it has been without internet; `None` while it is there.
    pub offline_since: Option<Instant>,
    pub connections: u32,
    /// This download's own speed cap; a rate of 0 means none.
    pub speed_limiter: Arc<RateLimiter>,
    /// This download's share of the overall speed cap, set by the daemon
    /// (see `daemon::fair_share`); a rate of 0 means no cap.
    pub share_limiter: Arc<RateLimiter>,
    /// When the current engine run started.
    pub run_started: Instant,
    /// When new data last arrived, or the current run started.
    pub moved_at: Instant,
    /// An engine task is running for this download.
    pub running: bool,
    /// Paused by daemon shutdown rather than by the user, so it is queued again on restart.
    pub resume_after_restart: bool,
    /// Delete the partial files once the engine has stopped.
    pub delete_on_stop: bool,
    /// The download came with browser cookies, kept in the secret store.
    pub has_cookies: bool,
    /// Who added the download, when it was the browser.
    pub added_by: Option<AddedBy>,
    /// Which browser it came from, when rustdm could tell.
    pub from_browser: Option<crate::browsers::Browser>,
    /// The title of the page the link came from, when the browser sent one.
    pub page_title: Option<String>,
    /// Why a `waiting` download waits for the user's OK.
    pub wait_reason: Option<WaitReason>,
    /// Page the download came from, sent as the Referer.
    pub referer: Option<String>,
    /// The browser's User-Agent, sent with every request.
    pub user_agent: Option<String>,
    /// A client holding the cookies, Referer and User-Agent; none means the
    /// daemon's shared client.
    pub client: Option<reqwest::Client>,
    /// The cookies were just dropped and the client, which still holds them, has
    /// been let go; one with only the Referer and User-Agent is yet to be built.
    /// The build is slow, so the caller does it outside the lock.
    pub client_pending: bool,
    /// What is known of a video download; none for any other.
    pub video: Option<VideoPlan>,
    /// The quality asked for when the download was added; none means ask the user.
    pub quality: Option<Quality>,
    /// `quality` as the user wrote it, so it is saved exactly.
    pub quality_text: Option<String>,
    /// What the download is doing right now, such as "video 1 of 2". Not saved.
    pub step: Option<String>,
    /// The tool and progress of a download that is being fetched for this
    /// lookup, shown while it runs. Not saved.
    pub lookup_progress: Option<(Tool, Arc<Progress>)>,
    /// The last run failed in the lookup, so the next run (a retry or the
    /// user's resume) goes straight to the lookup without the link check.
    /// Not saved.
    pub lookup_next: bool,
    /// The choice the browser asked for at add time (spec 1f): taken when the
    /// qualities are known, the default when it is not among them. Not saved.
    pub wanted_choice: Option<String>,
    /// How far ffmpeg is in joining a video's streams, while it runs (255 until
    /// it says). Not saved.
    pub join_percent: Option<Arc<AtomicU8>>,
    /// How many pieces of a pieces stream are finished, while it runs. Not saved.
    pub pieces_counter: Option<Arc<crate::pieces::PieceCounter>>,
    /// Bytes of a video's streams before the one `progress` counts. Not saved.
    pub progress_base: u64,
    /// The SHA-256 an AI gave for the file, lower case.
    pub sha256: Option<String>,
    /// How the check of the finished file against `sha256` went.
    pub checksum: Option<ChecksumState>,
    /// The AI app that added the download, as it named itself.
    pub ai_app: Option<String>,
    /// The AI request it came in with.
    pub request: Option<String>,
    /// The size the adding app checked: the summary's size until the real
    /// one is known. Never used to download.
    pub size_hint: Option<u64>,
    /// The download once took a browser sign-in (never cleared): an AI may
    /// not give it a new link.
    pub signed_in: bool,
    /// Unpacking the finished file, once asked for.
    pub unpack: Option<UnpackState>,
    /// How far a running unpack is (255 until known). Not saved.
    pub unpack_percent: Option<Arc<AtomicU8>>,
    /// Unpack it once it is finished: asked for before it was.
    pub unpack_when_done: bool,
    /// The password given with that wish. Not saved: it would be readable.
    pub unpack_password: Option<String>,
    /// The virus scan of the finished file, once asked for.
    pub scan: Option<ScanState>,
    /// When it starts or pauses by itself, and a speed cap that ends (N1d).
    pub schedule: Schedule,
}

/// An unpack or scan that was running when rdmd stopped did not finish.
fn after_restart(
    unpack: Option<UnpackState>,
    scan: Option<ScanState>,
) -> (Option<UnpackState>, Option<ScanState>) {
    const STOPPED: &str = "rustdm stopped before it finished; start it again";
    let unpack = match unpack {
        Some(UnpackState::Running { .. }) => Some(UnpackState::Failed {
            error: STOPPED.to_string(),
        }),
        other => other,
    };
    let scan = match scan {
        Some(ScanState::Running) => Some(ScanState::Failed {
            error: STOPPED.to_string(),
        }),
        other => other,
    };
    (unpack, scan)
}

impl TaskRecord {
    pub fn new(
        id: String,
        url: String,
        directory: PathBuf,
        requested_name: Option<String>,
        connections: u32,
    ) -> Self {
        let filename = requested_name
            .clone()
            .unwrap_or_else(|| placeholder_name(&url));
        let speed_limiter = Arc::new(RateLimiter::new(0));
        let share_limiter = Arc::new(RateLimiter::new(0));
        Self {
            id,
            url,
            directory,
            requested_name,
            filename,
            output: None,
            status: DownloadStatus::Queued,
            total_bytes: None,
            downloaded_bytes: 0,
            speed_bps: 0,
            eta_secs: None,
            progress: Arc::new(Progress::with_rate_limiters(
                Arc::clone(&share_limiter),
                Arc::clone(&speed_limiter),
            )),
            cancel_tx: None,
            error_message: None,
            speed: SpeedMeter::default(),
            bytes_at_start: 0,
            retries: 0,
            retry_at: None,
            internet: Seen::NotAsked,
            offline_since: None,
            connections,
            speed_limiter,
            share_limiter,
            run_started: Instant::now(),
            moved_at: Instant::now(),
            running: false,
            resume_after_restart: false,
            delete_on_stop: false,
            has_cookies: false,
            referer: None,
            user_agent: None,
            client: None,
            client_pending: false,
            video: None,
            quality: None,
            quality_text: None,
            step: None,
            lookup_progress: None,
            lookup_next: false,
            wanted_choice: None,
            join_percent: None,
            pieces_counter: None,
            progress_base: 0,
            added_by: None,
            from_browser: None,
            page_title: None,
            wait_reason: None,
            sha256: None,
            checksum: None,
            ai_app: None,
            request: None,
            size_hint: None,
            signed_in: false,
            unpack: None,
            unpack_percent: None,
            unpack_when_done: false,
            unpack_password: None,
            scan: None,
            schedule: Schedule::default(),
        }
    }

    pub fn from_saved(saved: SavedDownload) -> Self {
        let mut rec = Self::new(
            saved.id,
            saved.url,
            saved.directory,
            saved.requested_name,
            saved.connections,
        );
        rec.filename = saved.filename;
        // Older versions saved `C:\dl/a.zip`.
        rec.output = saved.output.map(|path| native_path(&path));
        rec.total_bytes = saved.total_bytes;
        rec.downloaded_bytes = saved.downloaded_bytes;
        rec.error_message = saved.error_message;
        rec.speed_limiter.set_bytes_per_sec(saved.max_bytes_per_sec);
        rec.has_cookies = saved.has_cookies;
        rec.referer = saved.referer;
        rec.user_agent = saved.user_agent;
        rec.added_by = saved.added_by;
        rec.from_browser = saved.from_browser;
        rec.page_title = saved.page_title;
        rec.wait_reason = saved.wait_reason;
        rec.sha256 = saved.sha256;
        rec.checksum = saved.checksum;
        rec.ai_app = saved.ai_app;
        rec.request = saved.request;
        rec.size_hint = saved.size_hint;
        rec.signed_in = saved.signed_in || saved.has_cookies;
        (rec.unpack, rec.scan) = after_restart(saved.unpack, saved.scan);
        rec.unpack_when_done = saved.unpack_when_done;
        rec.schedule = saved.schedule.unwrap_or_default();
        rec.video = saved.video;
        (rec.quality, rec.quality_text) = read_saved_quality(&rec.id, saved.quality);
        // Nothing runs right after a restart; anything that was running waits in the queue.
        rec.status = match saved.status {
            DownloadStatus::Active | DownloadStatus::Retrying | DownloadStatus::Pausing => {
                DownloadStatus::Queued
            }
            other => other,
        };
        rec
    }

    pub fn to_saved(&self) -> SavedDownload {
        SavedDownload {
            id: self.id.clone(),
            url: self.url.clone(),
            directory: self.directory.clone(),
            requested_name: self.requested_name.clone(),
            filename: self.filename.clone(),
            output: self.output.clone(),
            connections: self.connections,
            status: self.status_to_save(),
            total_bytes: self.total_bytes,
            downloaded_bytes: self.downloaded_bytes,
            error_message: self.error_message.clone(),
            max_bytes_per_sec: self.max_bytes_per_sec(),
            has_cookies: self.has_cookies,
            referer: self.referer.clone(),
            user_agent: self.user_agent.clone(),
            video: self.video.clone(),
            quality: self.quality_text.clone(),
            added_by: self.added_by,
            from_browser: self.from_browser,
            page_title: self.page_title.clone(),
            wait_reason: self.wait_reason.clone(),
            sha256: self.sha256.clone(),
            checksum: self.checksum,
            ai_app: self.ai_app.clone(),
            request: self.request.clone(),
            size_hint: self.size_hint,
            signed_in: self.signed_in,
            unpack: self.unpack.clone(),
            unpack_when_done: self.unpack_when_done,
            scan: self.scan.clone(),
            schedule: self.schedule.if_set(),
        }
    }

    /// Give this download a new context: its client, Referer, User-Agent and
    /// whether it holds cookies. The caller keeps the secret store in step.
    pub fn set_context(&mut self, ctx: &RequestContext, client: Option<reqwest::Client>) {
        self.has_cookies = !ctx.cookies.is_empty();
        self.signed_in |= self.has_cookies;
        self.referer = ctx.referer.clone();
        self.user_agent = ctx.user_agent.clone();
        self.page_title = ctx.title.clone();
        self.client = client;
        self.client_pending = false;
    }

    /// Put a stopped download back in the queue as if the user had resumed it.
    /// The file it made doesn't match its SHA-256: that file stays as it is
    /// and the next run downloads a new copy next to it.
    pub fn forget_mismatched_copy(&mut self) {
        if self.checksum == Some(ChecksumState::Mismatch) {
            self.output = None;
            self.downloaded_bytes = 0;
            self.total_bytes = None;
            self.checksum = None;
        }
    }

    pub fn requeue(&mut self) {
        self.status = DownloadStatus::Queued;
        self.error_message = None;
        self.resume_after_restart = false;
        self.retries = 0;
        self.offline_since = None;
        self.retry_at = None;
    }

    /// Forget the cookies, keeping the Referer and User-Agent. Returns whether
    /// there were any, so the caller knows to delete the secret. The client that
    /// held the cookies goes too; the caller builds its replacement outside the
    /// lock (see `pending_client_context`).
    pub fn drop_cookies(&mut self) -> bool {
        let had = self.has_cookies;
        self.has_cookies = false;
        self.client = None;
        self.client_pending = self.referer.is_some() || self.user_agent.is_some();
        had
    }

    /// Whether an AI app added it, so a redirect must not lead it home.
    pub fn is_from_ai(&self) -> bool {
        self.added_by == Some(AddedBy::Ai)
    }

    /// What a replacement client must carry, when one is waited for.
    pub fn pending_client_context(&self) -> Option<RequestContext> {
        self.client_pending.then(|| RequestContext {
            cookies: Vec::new(),
            referer: self.referer.clone(),
            user_agent: self.user_agent.clone(),
            title: None,
        })
    }

    /// Take the replacement client, unless the download has taken a new
    /// context since (then the pending one is moot).
    pub fn finish_pending_client(&mut self, client: Option<reqwest::Client>) {
        if self.client_pending && !self.has_cookies && self.client.is_none() {
            self.client = client;
        }
        self.client_pending = false;
    }

    /// This download's own speed cap; 0 means none.
    pub fn max_bytes_per_sec(&self) -> u64 {
        self.speed_limiter.bytes_per_sec()
    }

    /// The status a restarted daemon should give this download.
    fn status_to_save(&self) -> DownloadStatus {
        match self.status {
            DownloadStatus::Active | DownloadStatus::Retrying => DownloadStatus::Queued,
            DownloadStatus::Pausing | DownloadStatus::Paused if self.resume_after_restart => {
                DownloadStatus::Queued
            }
            DownloadStatus::Pausing => DownloadStatus::Paused,
            other => other,
        }
    }

    pub fn to_summary(&self) -> DownloadSummary {
        DownloadSummary {
            id: self.id.clone(),
            url: self.url.clone(),
            destination: self
                .output
                .clone()
                .unwrap_or_else(|| self.directory.clone()),
            filename: self.filename.clone(),
            status: self.status,
            downloaded_bytes: self.downloaded_bytes,
            // The app's checked size stands in until the real one is known.
            total_bytes: self.total_bytes.or(self.size_hint),
            speed_bps: self.speed_bps,
            eta_secs: self.eta_secs,
            error_message: self.error_message.clone(),
            max_bytes_per_sec: self.max_bytes_per_sec(),
            video: self
                .video
                .as_ref()
                .map(|plan| summarize(plan, self.status == DownloadStatus::Choosing)),
            step: self.step.clone(),
            added_by: self.added_by,
            from_browser: self.from_browser,
            wait_reason: self.wait_reason.clone(),
            checksum: self.checksum,
            ai_app: self.ai_app.clone(),
            request: self.request.clone(),
            unpack: self.unpack_now(),
            unpack_when_done: self.unpack_when_done,
            scan: self.scan.clone(),
            schedule: self.schedule.if_set(),
        }
    }

    /// The unpack state, with a running one's latest percent.
    fn unpack_now(&self) -> Option<UnpackState> {
        match (&self.unpack, &self.unpack_percent) {
            (Some(UnpackState::Running { .. }), Some(percent)) => Some(UnpackState::Running {
                percent: Some(percent.load(Ordering::Relaxed)).filter(|p| *p <= 100),
            }),
            (state, _) => state.clone(),
        }
    }

    /// The `.part.rdm` file a resume would start from, if the output is known.
    pub fn state_file(&self) -> Option<PathBuf> {
        self.output.as_deref().map(state_path)
    }

    /// Copy the total size and output path from the engine once it knows them.
    /// Returns true if anything changed.
    pub fn sync_from_progress(&mut self) -> bool {
        // A video's total comes from its plan and its output is the final
        // name; the engine's file is the current stream's.
        if let Some(plan) = self.video.as_mut() {
            let file = self.progress.output.lock().unwrap().clone();
            return record_stream_file(plan, file);
        }
        let mut changed = false;
        if self.total_bytes.is_none() {
            let total = self.progress.total.load(Ordering::Relaxed);
            if total > 0 {
                self.total_bytes = Some(total);
                changed = true;
            }
        }
        if self.output.is_none() {
            let output = self.progress.output.lock().unwrap().clone();
            if let Some(path) = output {
                if let Some(name) = path.file_name() {
                    self.filename = name.to_string_lossy().to_string();
                }
                self.output = Some(path);
                changed = true;
            }
        }
        changed
    }

    pub fn delete_partial_files(&mut self) {
        if let Some(plan) = self.video.as_mut() {
            let final_path = self
                .output
                .clone()
                .unwrap_or_else(|| self.directory.join(&self.filename));
            for file in video_leftovers(plan, &final_path) {
                if file.is_dir() {
                    let _ = std::fs::remove_dir_all(file);
                } else {
                    let _ = std::fs::remove_file(file);
                }
            }
            // The streams are gone, so a resume starts them over.
            forget_stream_files(plan);
            return;
        }
        if let Some(output) = &self.output {
            let _ = std::fs::remove_file(part_path(output));
            let _ = std::fs::remove_file(state_path(output));
        }
    }

    /// True when this download is waiting to retry and its wait is over.
    pub fn retry_is_due(&self, now: Instant) -> bool {
        self.status == DownloadStatus::Retrying
            && !self.running
            && self.retry_at.is_some_and(|at| at <= now)
    }

    /// Record how an engine run ended. The engine reports every stop it was asked
    /// for as a pause, so a stopped download keeps the status it was given when it
    /// was stopped: cancelled, paused, or queued (sent back to the queue to free a slot).
    pub fn apply_outcome(&mut self, outcome: Result<Outcome, Error>) {
        self.sync_from_progress();
        self.downloaded_bytes =
            self.progress_base + self.progress.downloaded.load(Ordering::Relaxed);
        if self.video.is_some() {
            // The stream's step text means nothing once the run has ended.
            self.step = None;
        }
        self.speed_bps = 0;
        self.eta_secs = None;
        self.cancel_tx = None;
        self.running = false;
        let cancelled = self.status == DownloadStatus::Cancelled;
        let stopped_by_request = matches!(
            self.status,
            DownloadStatus::Cancelled | DownloadStatus::Queued | DownloadStatus::Paused
        );

        match outcome {
            Ok(Outcome::Completed { path, steals: _ }) => {
                self.status = DownloadStatus::Completed;
                if let Some(name) = path.file_name() {
                    self.filename = name.to_string_lossy().to_string();
                }
                self.output = Some(path);
                self.total_bytes = Some(self.downloaded_bytes);
                self.eta_secs = Some(0);
                self.error_message = None;
                self.retries = 0;
                self.offline_since = None;
                self.retry_at = None;
                self.has_cookies = false;
                self.client = None;
                self.client_pending = false;
            }
            Ok(Outcome::Paused { reason, state: _ }) => {
                let link_expired = matches!(reason, PauseReason::LinkExpired { .. });
                if link_expired || !stopped_by_request {
                    self.status = DownloadStatus::Paused;
                }
                if let PauseReason::LinkExpired { status } = reason {
                    self.error_message = Some(if self.has_cookies && is_sign_in_status(status) {
                        self.drop_cookies();
                        sign_in_expired_message(status)
                    } else {
                        link_status_message(status)
                    });
                }
            }
            // Stopped during the server check, before any file existed: the
            // stop that was asked for, not a failure. Settles like any stop.
            Err(Error::Cancelled) => {
                if !stopped_by_request {
                    self.status = DownloadStatus::Paused;
                }
            }
            Err(e) if cancelled => self.error_message = Some(e.to_string()),
            // The file is whole but not the one asked for: it is kept, and
            // retrying would only fetch the same bytes.
            Err(Error::ChecksumMismatch { path }) => {
                if let Some(name) = path.file_name() {
                    self.filename = name.to_string_lossy().to_string();
                }
                let e = Error::ChecksumMismatch { path: path.clone() };
                self.output = Some(path);
                self.total_bytes = Some(self.downloaded_bytes);
                self.status = DownloadStatus::Failed;
                self.retry_at = None;
                self.error_message = Some(e.to_string());
            }
            // The site turned the cookies down at the first request: they are
            // no use any more, so they go, and the user is told what to do.
            Err(Error::LinkExpired { status }) if self.has_cookies && is_sign_in_status(status) => {
                self.fail_signed_out(sign_in_expired_message(status));
            }
            Err(Error::WebPage) if self.has_cookies => {
                self.fail_signed_out(web_page_with_cookies_message());
            }
            Err(e) => self.fail_or_retry(e),
        }
    }

    /// Stop for good because the site no longer accepts the download's sign-in.
    fn fail_signed_out(&mut self, message: String) {
        self.drop_cookies();
        self.status = DownloadStatus::Failed;
        self.retry_at = None;
        self.error_message = Some(message);
    }

    /// Schedule an automatic retry for network or server trouble, unless this
    /// download has already retried `MAX_AUTO_RETRIES` times without progress.
    fn fail_or_retry(&mut self, e: Error) {
        if self.downloaded_bytes > self.bytes_at_start {
            self.retries = 0;
            self.offline_since = None;
        }
        if !e.is_transient() || self.retries >= MAX_AUTO_RETRIES {
            self.status = DownloadStatus::Failed;
            self.retry_at = None;
            self.error_message = Some(e.to_string());
            return;
        }
        let delay = auto_retry_delay(self.retries);
        self.retries += 1;
        self.status = DownloadStatus::Retrying;
        self.retry_at = Some(Instant::now() + delay);
        self.internet = Seen::NotAsked;
        self.error_message = Some(format!(
            "{}; retry {} of {MAX_AUTO_RETRIES} in {}s",
            retrying_text(&e),
            self.retries,
            delay.as_secs()
        ));
    }

    /// Give the next engine run its own counters. A run that resumes keeps the
    /// bytes it has: a video's are its finished streams, in `progress_base`.
    pub fn start_progress(&mut self, resuming: bool) -> Arc<Progress> {
        let progress = Arc::new(Progress::with_rate_limiters(
            Arc::clone(&self.share_limiter),
            Arc::clone(&self.speed_limiter),
        ));
        if !resuming {
            self.output = None;
            self.downloaded_bytes = 0;
        } else if self.video.is_none() {
            progress
                .downloaded
                .store(self.downloaded_bytes, Ordering::Relaxed);
        }
        self.progress = Arc::clone(&progress);
        progress
    }

    /// Get ready for a new engine run.
    pub fn begin_run(&mut self) {
        self.speed.reset();
        self.run_started = Instant::now();
        self.moved_at = self.run_started;
        self.bytes_at_start = self.downloaded_bytes;
        self.retry_at = None;
    }

    /// True once this run has lasted a whole speed window, so its speed means something.
    pub fn speed_is_settled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.run_started) >= crate::daemon::speed::SPEED_WINDOW
    }

    /// Update speed and time left from the engine's byte count at `now`.
    /// Returns the byte count.
    pub fn measure(&mut self, now: Instant) -> u64 {
        let bytes = self.progress_base + self.progress.downloaded.load(Ordering::Relaxed);
        if bytes != self.downloaded_bytes {
            self.moved_at = now;
        }
        self.downloaded_bytes = bytes;
        self.speed_bps = self.speed.record(now, bytes);
        self.eta_secs = match self.total_bytes {
            Some(total) if bytes >= total => Some(0),
            Some(total) if self.speed_bps > 0 => Some((total - bytes) / self.speed_bps),
            _ => None,
        };
        bytes
    }
}

impl TaskRecord {
    /// Why this active download has had no new data for a while, if it hasn't.
    pub fn stall(&self, now: Instant) -> Option<String> {
        if self.status != DownloadStatus::Active {
            return None;
        }
        let retry = *self.progress.last_retry.lock().unwrap();
        crate::daemon::stall::describe(self.moved_at, retry, now)
    }
}

/// A readable name from the URL's last path segment, shown until the engine
/// picks the real file name.
fn placeholder_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            let last = u.path_segments()?.rfind(|s| !s.is_empty())?;
            let name = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
            Some(sanitize_component(&name)).filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "download".to_string())
}

/// The error's words while an automatic retry is planned: without a final
/// period, and without "press r" advice, since rustdm tries again by itself.
fn retrying_text(e: &Error) -> String {
    let text = e.to_string();
    let text = text.trim_end_matches('.');
    text.strip_suffix("; press r to try again")
        .unwrap_or(text)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unpack_or_scan_cut_off_by_a_restart_says_so_and_results_stay() {
        let (unpack, scan) = after_restart(
            Some(UnpackState::Running { percent: Some(40) }),
            Some(ScanState::Running),
        );
        assert!(
            matches!(unpack, Some(UnpackState::Failed { error }) if error.contains("rustdm stopped"))
        );
        assert!(matches!(scan, Some(ScanState::Failed { .. })));
        let done = Some(UnpackState::Done {
            folder: "/d/a".into(),
            files: 2,
        });
        let clean = Some(ScanState::Clean {
            scanner: "ClamAV".into(),
        });
        assert_eq!(after_restart(done.clone(), clean.clone()), (done, clean));
    }
    use crate::video::{ChosenQuality, Container, VideoChoice, VideoStep};

    fn record(status: DownloadStatus) -> TaskRecord {
        let mut rec = TaskRecord::new(
            "dl_1".to_string(),
            "http://example.com/files/ubuntu.iso".to_string(),
            PathBuf::from("/downloads"),
            None,
            8,
        );
        rec.status = status;
        rec
    }

    fn choosing_plan() -> VideoPlan {
        let choice = |id: &str, label: &str| VideoChoice {
            id: id.to_string(),
            label: label.to_string(),
            container: Container::Mp4,
            height: None,
            size_bytes: None,
            size_is_estimate: false,
            streams: Vec::new(),
        };
        VideoPlan {
            page_url: "https://video.test/watch?v=1".to_string(),
            title: "A test video".to_string(),
            duration_secs: None,
            choice: None,
            choices: vec![choice("1080-mp4", "1080p"), choice("720-mp4", "720p")],
            offered: Vec::new(),
            default: 1,
            streams: Vec::new(),
            step: VideoStep::Choosing,
            refreshes: Vec::new(),
            site: String::new(),
            origin: crate::video::PlanOrigin::Page,
        }
    }

    #[test]
    fn a_waiting_download_comes_back_waiting_with_its_reason_after_a_restart() {
        let mut rec = record(DownloadStatus::Waiting);
        rec.added_by = Some(AddedBy::Ai);
        rec.wait_reason = Some(WaitReason::OutsideFolder {
            folder: PathBuf::from("/elsewhere"),
        });

        let back = TaskRecord::from_saved(rec.to_saved());

        assert_eq!(back.status, DownloadStatus::Waiting);
        assert_eq!(back.added_by, Some(AddedBy::Ai));
        assert_eq!(back.to_summary().wait_reason, rec.wait_reason);
    }

    #[test]
    fn a_choosing_download_comes_back_choosing_after_a_restart() {
        let mut rec = record(DownloadStatus::Choosing);
        rec.video = Some(choosing_plan());

        let back = TaskRecord::from_saved(rec.to_saved());

        assert_eq!(back.status, DownloadStatus::Choosing);
        assert_eq!(back.to_summary().video.and_then(|v| v.default), Some(1));
        let plan = back.video.expect("the plan is kept");
        assert_eq!(plan.title, "A test video");
        assert_eq!(plan.choices.len(), 2);
        assert_eq!(plan.default, 1);
    }

    #[test]
    fn choices_are_summarised_only_while_choosing() {
        let mut rec = record(DownloadStatus::Choosing);
        rec.video = Some(choosing_plan());
        rec.step = Some("Looking for a video on this page…".to_string());

        let summary = rec.to_summary();
        let video = summary.video.expect("video summary");
        assert_eq!(video.title, "A test video");
        assert_eq!(video.choices.len(), 2);
        assert_eq!(video.default, Some(1));
        assert_eq!(video.chosen, None);
        assert_eq!(
            summary.step.as_deref(),
            Some("Looking for a video on this page…")
        );

        let mut plan = choosing_plan();
        plan.choice = Some(ChosenQuality {
            label: "1080p".to_string(),
            container: Container::Mp4,
            choice_id: "1080-mp4".to_string(),
        });
        plan.choices = Vec::new();
        plan.step = VideoStep::Stream(0);
        rec.status = DownloadStatus::Active;
        rec.video = Some(plan);
        let video = rec.to_summary().video.expect("video summary");
        assert!(video.choices.is_empty());
        assert_eq!(video.default, None);
        assert_eq!(video.chosen.map(|c| c.label), Some("1080p".to_string()));
    }

    #[test]
    fn a_plain_download_has_no_video_in_its_summary() {
        assert_eq!(record(DownloadStatus::Queued).to_summary().video, None);
    }

    #[test]
    fn the_quality_text_the_user_gave_survives_a_restart() {
        let mut rec = record(DownloadStatus::Queued);
        rec.quality = Some(Quality::Height(1080));
        rec.quality_text = Some("1080P".to_string());

        let saved = rec.to_saved();
        assert_eq!(saved.quality.as_deref(), Some("1080P"));
        let back = TaskRecord::from_saved(saved);

        assert_eq!(back.quality, Some(Quality::Height(1080)));
        assert_eq!(back.quality_text.as_deref(), Some("1080P"));
    }

    #[test]
    fn a_saved_quality_that_cannot_be_read_becomes_none() {
        let mut saved = record(DownloadStatus::Queued).to_saved();
        saved.quality = Some("hd".to_string());
        let back = TaskRecord::from_saved(saved);
        assert_eq!(back.quality, None);
        assert_eq!(back.quality_text, None);
    }

    #[test]
    fn lookup_state_is_not_saved() {
        let mut rec = record(DownloadStatus::Choosing);
        rec.step = Some("video 1 of 2".to_string());
        rec.lookup_next = true;
        let back = TaskRecord::from_saved(rec.to_saved());
        assert_eq!(back.step, None);
        assert!(!back.lookup_next);
        assert!(back.lookup_progress.is_none());
    }

    #[test]
    fn an_active_download_without_new_data_says_it_has_stalled() {
        let mut rec = record(DownloadStatus::Active);
        rec.begin_run();
        let started = rec.moved_at;
        rec.measure(started + Duration::from_secs(6));
        assert_eq!(
            rec.stall(started + Duration::from_secs(6)).as_deref(),
            Some("no data for 6s")
        );

        rec.progress.downloaded.store(4096, Ordering::Relaxed);
        rec.measure(started + Duration::from_secs(7));
        assert_eq!(rec.stall(started + Duration::from_secs(8)), None);
    }

    #[test]
    fn only_an_active_download_can_be_stalled() {
        let mut rec = record(DownloadStatus::Paused);
        rec.begin_run();
        assert_eq!(rec.stall(rec.moved_at + Duration::from_secs(60)), None);
    }

    #[test]
    fn placeholder_name_comes_from_the_url() {
        assert_eq!(record(DownloadStatus::Queued).filename, "ubuntu.iso");
        assert_eq!(placeholder_name("http://example.com/"), "download");
        assert_eq!(
            placeholder_name("http://example.com/Dream%202%20%28slow%29.mp3"),
            "Dream 2 (slow).mp3"
        );
        assert!(!placeholder_name("http://example.com/a%2Fb%0A.zip").contains(['/', '\n']));
    }

    #[test]
    fn running_downloads_are_saved_as_queued() {
        assert_eq!(
            record(DownloadStatus::Active).to_saved().status,
            DownloadStatus::Queued
        );
    }

    #[test]
    fn user_pauses_survive_a_restart_but_shutdown_pauses_do_not() {
        let user_paused = record(DownloadStatus::Pausing);
        assert_eq!(user_paused.to_saved().status, DownloadStatus::Paused);

        let mut shutdown_paused = record(DownloadStatus::Paused);
        shutdown_paused.resume_after_restart = true;
        assert_eq!(shutdown_paused.to_saved().status, DownloadStatus::Queued);
    }

    #[test]
    fn a_download_sent_back_to_the_queue_stays_queued_when_its_engine_stops() {
        let mut rec = record(DownloadStatus::Queued);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::Cancelled,
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert_eq!(rec.status, DownloadStatus::Queued);
        assert!(!rec.running);
    }

    #[test]
    fn the_speed_cap_is_saved_and_restored() {
        let rec = record(DownloadStatus::Paused);
        rec.speed_limiter.set_bytes_per_sec(48 * 1024);
        let saved = rec.to_saved();
        assert_eq!(saved.max_bytes_per_sec, 48 * 1024);
        let restored = TaskRecord::from_saved(saved);
        assert_eq!(restored.to_summary().max_bytes_per_sec, 48 * 1024);
    }

    fn fail(rec: &mut TaskRecord, e: Error) {
        rec.status = DownloadStatus::Active;
        rec.running = true;
        rec.apply_outcome(Err(e));
    }

    #[test]
    fn a_401_pauses_the_download_and_says_it_needs_sign_in() {
        let mut rec = record(DownloadStatus::Active);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::LinkExpired { status: 401 },
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert_eq!(rec.status, DownloadStatus::Paused);
        assert_eq!(
            rec.error_message.as_deref(),
            Some("link needs sign-in (HTTP 401)")
        );
    }

    #[test]
    fn a_404_keeps_the_link_expired_message() {
        let mut rec = record(DownloadStatus::Active);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::LinkExpired { status: 404 },
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert_eq!(
            rec.error_message.as_deref(),
            Some("link expired or removed (HTTP 404)")
        );
    }

    #[test]
    fn a_web_page_fails_the_download_without_a_retry() {
        let mut rec = record(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::WebPage);
        assert_eq!(rec.status, DownloadStatus::Failed);
        assert_eq!(rec.retry_at, None);
        assert_eq!(
            rec.error_message.as_deref(),
            Some("the link opened a web page, not a file")
        );
    }

    #[test]
    fn network_trouble_schedules_a_retry_with_a_growing_wait() {
        let mut rec = record(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::Protocol("status 500".into()));
        assert_eq!(rec.status, DownloadStatus::Retrying);
        assert!(!rec.retry_is_due(Instant::now()));
        assert!(rec.retry_is_due(Instant::now() + auto_retry_delay(0)));
        assert!(rec
            .error_message
            .as_deref()
            .unwrap()
            .contains("retry 1 of 5 in 3s"));

        assert_eq!(auto_retry_delay(1), Duration::from_secs(6));
        assert_eq!(auto_retry_delay(30), MAX_RETRY_DELAY);
    }

    #[test]
    fn a_planned_retry_does_not_also_ask_the_user_to_press_r() {
        let mut rec = record(DownloadStatus::Active);
        rec.begin_run();
        let timed_out = || Error::Video {
            message: "yt-dlp took more than a minute to read this page; press r to try again."
                .into(),
            transient: true,
        };
        fail(&mut rec, timed_out());
        assert_eq!(
            rec.error_message.as_deref(),
            Some("yt-dlp took more than a minute to read this page; retry 1 of 5 in 3s")
        );

        // Once the retries are used up, pressing r is the advice again.
        rec.retries = MAX_AUTO_RETRIES;
        rec.begin_run();
        fail(&mut rec, timed_out());
        assert_eq!(
            rec.error_message.as_deref(),
            Some("yt-dlp took more than a minute to read this page; press r to try again.")
        );
    }

    #[test]
    fn retries_without_progress_run_out_and_the_download_fails() {
        let mut rec = record(DownloadStatus::Active);
        for _ in 0..MAX_AUTO_RETRIES {
            rec.begin_run();
            fail(&mut rec, Error::Protocol("status 500".into()));
            assert_eq!(rec.status, DownloadStatus::Retrying);
        }
        rec.begin_run();
        fail(&mut rec, Error::Protocol("status 500".into()));
        assert_eq!(rec.status, DownloadStatus::Failed);
        assert_eq!(rec.retry_at, None);
    }

    #[test]
    fn a_resumed_run_keeps_the_saved_bytes_while_it_is_still_connecting() {
        let mut rec = record(DownloadStatus::Active);
        rec.total_bytes = Some(100_000);
        rec.downloaded_bytes = 25_000;
        rec.start_progress(true);
        rec.begin_run();
        rec.measure(rec.run_started + Duration::from_secs(1));
        assert_eq!(rec.downloaded_bytes, 25_000);
        assert_eq!(rec.speed_bps, 0);
        fail(&mut rec, Error::Protocol("connection dropped".into()));
        assert_eq!(rec.downloaded_bytes, 25_000);
    }

    #[test]
    fn a_fresh_run_starts_from_nothing() {
        let mut rec = record(DownloadStatus::Active);
        rec.downloaded_bytes = 25_000;
        rec.start_progress(false);
        assert_eq!(rec.downloaded_bytes, 0);
        rec.measure(Instant::now());
        assert_eq!(rec.downloaded_bytes, 0);
    }

    #[test]
    fn a_video_run_does_not_count_its_finished_streams_twice() {
        let mut rec = record(DownloadStatus::Active);
        rec.video = Some(choosing_plan());
        rec.progress_base = 10_000;
        rec.downloaded_bytes = 10_000;
        rec.start_progress(true);
        rec.measure(Instant::now());
        assert_eq!(rec.downloaded_bytes, 10_000);
    }

    #[test]
    fn reading_back_saved_bytes_is_not_progress() {
        // Every other run connects, finds the saved bytes, and is dropped.
        let mut rec = record(DownloadStatus::Active);
        rec.downloaded_bytes = 25_000;
        for run in 0..=MAX_AUTO_RETRIES {
            assert_ne!(rec.status, DownloadStatus::Failed);
            rec.start_progress(true);
            rec.begin_run();
            if run % 2 == 1 {
                rec.progress.downloaded.store(25_000, Ordering::Relaxed);
            }
            fail(&mut rec, Error::Protocol("connection dropped".into()));
        }
        assert_eq!(rec.status, DownloadStatus::Failed);
    }

    #[test]
    fn a_run_that_made_progress_resets_the_retry_count() {
        let mut rec = record(DownloadStatus::Active);
        rec.retries = MAX_AUTO_RETRIES;
        rec.begin_run();
        rec.progress.downloaded.store(4096, Ordering::Relaxed);
        fail(&mut rec, Error::Protocol("connection dropped".into()));
        assert_eq!(rec.status, DownloadStatus::Retrying);
        assert_eq!(rec.retries, 1);
    }

    #[test]
    fn problems_that_will_not_go_away_fail_at_once() {
        let mut rec = record(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::FileChanged);
        assert_eq!(rec.status, DownloadStatus::Failed);
    }

    #[test]
    fn time_left_comes_from_the_averaged_speed() {
        let mut rec = record(DownloadStatus::Active);
        rec.total_bytes = Some(10_000);
        let t0 = Instant::now();
        rec.measure(t0);
        rec.progress.downloaded.store(1000, Ordering::Relaxed);
        rec.measure(t0 + Duration::from_secs(1));
        assert_eq!(rec.speed_bps, 1000);
        assert_eq!(rec.eta_secs, Some(9));
    }

    #[test]
    fn a_stop_during_the_server_check_keeps_the_status_it_was_given() {
        // Stopped before any file exists, the engine reports Cancelled as an error.
        for status in [
            DownloadStatus::Paused,
            DownloadStatus::Queued,
            DownloadStatus::Cancelled,
        ] {
            let mut rec = record(status);
            rec.apply_outcome(Err(Error::Cancelled));
            assert_eq!(rec.status, status);
            assert_eq!(rec.error_message, None, "{status:?}");
            assert_eq!(rec.retry_at, None, "{status:?}");
        }

        // A running download being paused settles as paused, as it does when
        // the engine stops after the check.
        let mut rec = record(DownloadStatus::Pausing);
        rec.apply_outcome(Err(Error::Cancelled));
        assert_eq!(rec.status, DownloadStatus::Paused);
        assert_eq!(rec.error_message, None);
    }

    #[test]
    fn cancelled_stays_cancelled_when_the_engine_reports_a_pause() {
        let mut rec = record(DownloadStatus::Cancelled);
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::Cancelled,
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert_eq!(rec.status, DownloadStatus::Cancelled);
    }

    fn with_cookies(status: DownloadStatus) -> TaskRecord {
        let mut rec = record(status);
        rec.has_cookies = true;
        rec.referer = Some("https://example.com/page".to_string());
        rec.user_agent = Some("TestBrowser/1".to_string());
        rec
    }

    #[test]
    fn request_context_survives_a_save_and_restore() {
        let rec = with_cookies(DownloadStatus::Paused);
        let restored = TaskRecord::from_saved(rec.to_saved());
        assert!(restored.has_cookies);
        assert_eq!(restored.referer, rec.referer);
        assert_eq!(restored.user_agent, rec.user_agent);
        assert!(restored.client.is_none(), "the core rebuilds the client");
    }

    #[test]
    fn a_403_on_a_download_with_cookies_says_the_sign_in_expired_and_drops_them() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::LinkExpired { status: 403 },
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert_eq!(rec.status, DownloadStatus::Paused);
        assert!(!rec.has_cookies);
        assert_eq!(
            rec.error_message.as_deref(),
            Some("sign-in expired (HTTP 403); start the download again from the browser to continue it")
        );
        assert_eq!(rec.referer.as_deref(), Some("https://example.com/page"));
        assert!(
            rec.client.is_none(),
            "the client that held the cookies is gone"
        );
        let ctx = rec
            .pending_client_context()
            .expect("a client is waited for");
        assert!(ctx.cookies.is_empty());
        assert_eq!(ctx.referer.as_deref(), Some("https://example.com/page"));
        assert_eq!(ctx.user_agent.as_deref(), Some("TestBrowser/1"));
    }

    #[test]
    fn a_replacement_client_is_taken_once_and_only_while_it_is_waited_for() {
        let mut rec = with_cookies(DownloadStatus::Paused);
        rec.drop_cookies();
        rec.finish_pending_client(Some(reqwest::Client::new()));
        assert!(rec.client.is_some());
        assert!(rec.pending_client_context().is_none());

        // A new context arrived meanwhile: the late client is not wanted.
        let mut rec = with_cookies(DownloadStatus::Paused);
        rec.drop_cookies();
        rec.set_context(&RequestContext::default(), None);
        rec.finish_pending_client(Some(reqwest::Client::new()));
        assert!(rec.client.is_none());
    }

    #[test]
    fn dropping_cookies_from_a_download_with_no_referer_or_agent_waits_for_nothing() {
        let mut rec = record(DownloadStatus::Paused);
        rec.has_cookies = true;
        assert!(rec.drop_cookies());
        assert!(rec.pending_client_context().is_none());
    }

    #[test]
    fn a_404_on_a_download_with_cookies_keeps_them_and_the_usual_message() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Paused {
            reason: PauseReason::LinkExpired { status: 404 },
            state: PathBuf::from("/downloads/ubuntu.iso.part.rdm"),
        }));
        assert!(rec.has_cookies);
        assert_eq!(
            rec.error_message.as_deref(),
            Some("link expired or removed (HTTP 404)")
        );
    }

    #[test]
    fn a_401_at_the_first_request_drops_the_cookies_too() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::LinkExpired { status: 401 });
        assert_eq!(rec.status, DownloadStatus::Failed);
        assert!(!rec.has_cookies);
        assert!(rec
            .error_message
            .as_deref()
            .unwrap()
            .starts_with("sign-in expired (HTTP 401)"));
    }

    #[test]
    fn a_web_page_on_a_download_with_cookies_says_it_is_a_web_page_and_may_need_sign_in() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::WebPage);
        assert_eq!(rec.status, DownloadStatus::Failed);
        assert!(!rec.has_cookies);
        assert_eq!(
            rec.error_message.as_deref(),
            Some("the link opened a web page, not a file; if the site wants you to sign in, sign in and start the download again from the browser")
        );
    }

    #[test]
    fn network_trouble_keeps_the_cookies() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.begin_run();
        fail(&mut rec, Error::Protocol("status 500".into()));
        assert_eq!(rec.status, DownloadStatus::Retrying);
        assert!(rec.has_cookies);
    }

    #[test]
    fn a_finished_download_lets_go_of_its_cookies_and_client() {
        let mut rec = with_cookies(DownloadStatus::Active);
        rec.running = true;
        rec.apply_outcome(Ok(Outcome::Completed {
            path: PathBuf::from("/downloads/ubuntu.iso"),
            steals: 0,
        }));
        assert!(!rec.has_cookies);
        assert!(rec.client.is_none());
    }

    #[test]
    fn added_by_survives_save_and_restore() {
        let mut rec = record(DownloadStatus::Queued);
        rec.added_by = Some(AddedBy::Browser);
        rec.from_browser = Some(crate::browsers::Browser::Brave);

        let back = TaskRecord::from_saved(rec.to_saved());

        assert_eq!(back.added_by, Some(AddedBy::Browser));
        assert_eq!(back.from_browser, Some(crate::browsers::Browser::Brave));
        assert_eq!(back.to_summary().added_by, Some(AddedBy::Browser));
        assert_eq!(record(DownloadStatus::Queued).to_summary().added_by, None);
    }

    #[test]
    fn set_context_keeps_the_page_title() {
        let mut rec = record(DownloadStatus::Queued);
        let ctx = RequestContext {
            title: Some("Angel One".to_string()),
            ..RequestContext::default()
        };

        rec.set_context(&ctx, None);

        assert_eq!(rec.page_title.as_deref(), Some("Angel One"));
    }

    #[test]
    fn the_page_title_survives_save_and_restore() {
        let mut rec = record(DownloadStatus::Queued);
        rec.page_title = Some("Angel One".to_string());

        let back = TaskRecord::from_saved(rec.to_saved());

        assert_eq!(back.page_title.as_deref(), Some("Angel One"));
    }

    #[test]
    fn a_restart_keeps_the_page_title() {
        let mut rec = record(DownloadStatus::Queued);
        rec.page_title = Some("Angel One".to_string());

        crate::daemon::sign_in::restore(None, &mut rec);

        assert_eq!(rec.page_title.as_deref(), Some("Angel One"));
    }
}
