//! `video.look_up`: the browser asks for a video before the click (spec 1f,
//! sections 3 and 4). Nothing is added to the list; the answer is kept so the
//! click's download starts without a second lookup.

use super::core::DaemonCore;
use super::saved_answers::{AnswerKey, SavedAnswer};
use super::sign_in;
use super::task::TaskRecord;
use super::video_playlist::{is_m3u8_link, read_playlist_page};
use super::video_task::{LookupOutcome, Target, ToolSource, TOOLS_NOT_READY};
use crate::ipc::protocol::{AddedBy, LookUpParams, LookUpResult, RpcError};
use crate::video::{PlanOrigin, VideoChoices};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;
use url::Url;

/// What a lookup stopped by a newer one answers.
pub const LOOKUP_CANCELLED: &str = "cancelled";

type Answer = Result<LookUpResult, RpcError>;

/// The browser's lookup still running: which video, how to stop it, and where
/// its answer appears for anyone who joins it.
pub(super) struct RunningLookup {
    key: AnswerKey,
    stop: watch::Sender<bool>,
    done: watch::Receiver<Option<Answer>>,
}

impl DaemonCore {
    /// Look `params.url` up, or answer from a saved lookup. One runs at a
    /// time: a call for the same video joins the one running, a call for
    /// another video stops it.
    pub async fn look_up_for_hover(&self, params: LookUpParams) -> Result<LookUpResult, RpcError> {
        let url = Url::parse(&params.url)
            .map_err(|e| RpcError::invalid_params(format!("Invalid URL: {e}")))?;
        let context = params.context.as_ref().map(sign_in::validate).transpose()?;
        let key = AnswerKey {
            url: params.url.clone(),
            has_cookies: context.as_ref().is_some_and(|c| !c.cookies.is_empty()),
        };
        loop {
            if let Some(saved) = self.saved_answers.get(&key, Instant::now()) {
                return Ok(result_of(&saved.choices));
            }
            let Some(mut done) = self.running_lookup(&key) else {
                break;
            };
            let answer = done
                .wait_for(Option::is_some)
                .await
                .map(|answer| answer.clone());
            match answer {
                Ok(Some(answer)) => return answer,
                // The one running went away without an answer: ask again.
                _ => self.end_hover_turn(&key),
            }
        }
        let (cancel, finished) = self.take_hover_turn(key.clone());
        let origin = if is_m3u8_link(&params.url) {
            PlanOrigin::Playlist
        } else {
            PlanOrigin::Page
        };
        let outcome = match origin {
            PlanOrigin::Playlist => {
                read_playlist_page(&params.url, context.as_ref(), &cancel).await
            }
            PlanOrigin::Page => {
                let Some(tools) = self.tools.clone() else {
                    let answer = Err(RpcError::lookup_failed(TOOLS_NOT_READY));
                    self.finish_hover_turn(&key, &finished, &answer);
                    return answer;
                };
                let target = Target::from_request(&url, context.as_ref(), self.data_dir());
                let source = ToolSource::InstalledOnly(&tools);
                self.look_up_page(&target, source, cancel).await
            }
        };
        let answer = match outcome {
            LookupOutcome::Choices(info, choices) => {
                let result = result_of(&choices);
                let saved = SavedAnswer {
                    info: *info,
                    choices,
                    origin,
                };
                self.saved_answers.put(key.clone(), saved, Instant::now());
                Ok(result)
            }
            LookupOutcome::Message { text, .. } => Err(RpcError::lookup_failed(text)),
            LookupOutcome::NoTools(e) => Err(RpcError::lookup_failed(e.to_string())),
            LookupOutcome::Cancelled => Err(RpcError::lookup_failed(LOOKUP_CANCELLED)),
        };
        self.finish_hover_turn(&key, &finished, &answer);
        answer
    }

    /// The browser's saved lookup of this download's link, for a download the
    /// browser added, taken instead of its first lookup. A lookup of that link
    /// still running is waited for, so yt-dlp runs once. The answer is used
    /// only when it came from the same kind of lookup (`origin`). A download
    /// that has a plan already is refreshing links that failed: those need a
    /// new lookup, and the saved answer (with the same links) is dropped.
    pub(super) async fn browser_answer_for(
        &self,
        record: &Arc<Mutex<TaskRecord>>,
        origin: PlanOrigin,
        cancel: &watch::Receiver<bool>,
    ) -> Option<LookupOutcome> {
        let (key, first_lookup) = {
            let rec = record.lock().unwrap();
            if !matches!(rec.added_by, Some(AddedBy::Browser | AddedBy::Ai)) {
                return None;
            }
            let key = AnswerKey {
                url: rec.url.clone(),
                has_cookies: rec.has_cookies,
            };
            (key, rec.video.is_none())
        };
        if !first_lookup {
            self.saved_answers.forget(&key);
            return None;
        }
        if let Some(mut done) = self.running_lookup(&key) {
            let mut cancel = cancel.clone();
            tokio::select! {
                _ = done.wait_for(Option::is_some) => {}
                _ = cancel.wait_for(|stop| *stop) => return Some(LookupOutcome::Cancelled),
            }
        }
        let saved = self
            .saved_answers
            .get(&key, Instant::now())
            .filter(|saved| saved.origin == origin)?;
        tracing::info!("{}: using the browser's lookup", record.lock().unwrap().id);
        Some(LookupOutcome::Choices(Box::new(saved.info), saved.choices))
    }

    /// Where the answer of the lookup of `key` still running will appear.
    fn running_lookup(&self, key: &AnswerKey) -> Option<watch::Receiver<Option<Answer>>> {
        let running = self.hover_running.lock().unwrap_or_else(|e| e.into_inner());
        running
            .as_ref()
            .filter(|r| r.key == *key)
            .map(|r| r.done.clone())
    }

    /// Start the lookup of `key`: the one still running is stopped. Returns
    /// this lookup's stop signal and where its answer goes.
    fn take_hover_turn(
        &self,
        key: AnswerKey,
    ) -> (watch::Receiver<bool>, watch::Sender<Option<Answer>>) {
        let (stop, stopped) = watch::channel(false);
        let (finished, done) = watch::channel(None);
        let mut running = self.hover_running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(older) = running.replace(RunningLookup { key, stop, done }) {
            let _ = older.stop.send(true);
        }
        (stopped, finished)
    }

    /// Hand the answer to whoever joined, and let the next lookup run.
    fn finish_hover_turn(
        &self,
        key: &AnswerKey,
        finished: &watch::Sender<Option<Answer>>,
        answer: &Answer,
    ) {
        let _ = finished.send(Some(answer.clone()));
        self.end_hover_turn(key);
    }

    /// Forget the running lookup of `key`, if it is still the one running.
    fn end_hover_turn(&self, key: &AnswerKey) {
        let mut running = self.hover_running.lock().unwrap_or_else(|e| e.into_inner());
        if running.as_ref().is_some_and(|r| r.key == *key) {
            *running = None;
        }
    }
}

fn result_of(choices: &VideoChoices) -> LookUpResult {
    LookUpResult {
        title: choices.title.clone(),
        duration_secs: choices.duration_secs,
        choices: choices.choices.clone(),
        default: choices.default,
    }
}
