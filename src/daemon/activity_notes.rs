//! Writing down what AI apps do (spec MCP2b, sections 5 and 6): adds,
//! refusals, approvals, pauses and the rest, each with the app that did it.

use super::activity::{link_name, shown_name};
use super::ai_rules;
use super::core::DaemonCore;
use crate::ipc::protocol::{
    ActivityAction, ActivityEntry, ActivityList, AddedBy, CancelDownloadParams, ControlParams,
    DaemonLimits, DownloadStatus, DownloadSummary, MoveDownloadParams, QueuePosition, RpcError,
    ScheduleParams, SetDownloadSpeedParams, SetLimitsParams,
};

/// What the log names for a cap on every download.
const ALL_DOWNLOADS: &str = "all downloads";
use std::time::{SystemTime, UNIX_EPOCH};

/// Who an AI app is in the log: the name it gave, or just "AI".
const UNNAMED_AI: &str = "AI";
/// What `RpcError::invalid_params` puts before its detail.
const INVALID_PARAMS_PREFIX: &str = "Invalid params: ";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The app for an AI's action; `None` when the request isn't an AI's.
fn ai_actor(by: Option<AddedBy>, ai_app: Option<&str>) -> Option<String> {
    (by == Some(AddedBy::Ai)).then(|| app_or_unnamed(ai_app))
}

fn app_or_unnamed(ai_app: Option<&str>) -> String {
    ai_app
        .and_then(ai_rules::clean_app_name)
        .unwrap_or_else(|| UNNAMED_AI.to_string())
}

impl DaemonCore {
    /// `activity.list`: the log, newest first.
    pub fn activity_list(&self) -> ActivityList {
        ActivityList {
            entries: self.activity.lock().unwrap().newest_first(),
        }
    }

    fn note(&self, app: Option<String>, action: ActivityAction, d: &DownloadSummary) {
        self.activity.lock().unwrap().push(ActivityEntry {
            at_ms: now_ms(),
            app,
            action,
            download_id: Some(d.id.clone()),
            name: shown_name(&d.filename),
            size_bytes: d.total_bytes,
        });
    }

    /// An AI download was added: started, or waiting for the user's OK.
    pub(super) fn note_added(&self, d: &DownloadSummary) {
        let action = match &d.wait_reason {
            Some(reason) => ActivityAction::Waiting {
                reason: reason.clone(),
            },
            None => ActivityAction::Added,
        };
        self.note(Some(app_or_unnamed(d.ai_app.as_deref())), action, d);
    }

    /// An AI's add was turned down: no download, so the link names it.
    pub(super) fn note_refused(&self, link: &str, ai_app: Option<&str>, why: &RpcError) {
        let reason = why
            .message
            .strip_prefix(INVALID_PARAMS_PREFIX)
            .unwrap_or(&why.message)
            .to_string();
        self.activity.lock().unwrap().push(ActivityEntry {
            at_ms: now_ms(),
            app: Some(app_or_unnamed(ai_app)),
            action: ActivityAction::Refused { reason },
            download_id: None,
            name: link_name(link),
            size_bytes: None,
        });
    }

    /// An AI gave a download a new link on `host`.
    pub(super) fn note_new_link(&self, d: &DownloadSummary, host: String, ai_app: Option<&str>) {
        let waiting = d.wait_reason.is_some();
        let action = ActivityAction::NewLink { host, waiting };
        self.note(Some(app_or_unnamed(ai_app)), action, d);
    }

    /// An AI started an unpack (`unpack`) or a virus scan of its download.
    pub(super) fn note_after(
        &self,
        by: Option<AddedBy>,
        ai_app: Option<&str>,
        unpack: bool,
        d: &DownloadSummary,
    ) {
        let action = if unpack {
            ActivityAction::Unpacked
        } else {
            ActivityAction::Scanned
        };
        if let Some(app) = ai_actor(by, ai_app) {
            self.note(Some(app), action, d);
        }
    }

    pub fn pause_by(&self, p: ControlParams) -> Result<DownloadSummary, RpcError> {
        let before = self.get_status(&p.id)?.status;
        let d = self.pause_download(&p.id)?;
        self.note_change(&p, before, ActivityAction::Paused, &d);
        Ok(d)
    }

    pub fn resume_by(&self, p: ControlParams) -> Result<DownloadSummary, RpcError> {
        let before = self.get_status(&p.id)?.status;
        let d = self.resume_download(&p.id)?;
        self.note_change(&p, before, ActivityAction::Resumed, &d);
        Ok(d)
    }

    /// An AI's pause or resume, when it changed something: one that leaves a
    /// download as it was (still waiting for the user's OK, already paused)
    /// would read as if it had worked.
    fn note_change(
        &self,
        p: &ControlParams,
        before: DownloadStatus,
        action: ActivityAction,
        d: &DownloadSummary,
    ) {
        if d.status == before {
            return;
        }
        if let Some(app) = ai_actor(p.by, p.ai_app.as_deref()) {
            self.note(Some(app), action, d);
        }
    }

    /// `download.move`; an AI's move to the front is written down.
    pub fn move_by(&self, p: MoveDownloadParams) -> Result<DownloadSummary, RpcError> {
        let actor = ai_actor(p.by, p.ai_app.as_deref());
        let first = p.position == QueuePosition::Top;
        let d = self.move_download(p)?;
        if let Some(app) = actor.filter(|_| first) {
            self.note(Some(app), ActivityAction::MovedFirst, &d);
        }
        Ok(d)
    }

    /// `download.set_speed`, written down when an AI asks.
    pub fn set_speed_by(&self, p: SetDownloadSpeedParams) -> Result<DownloadSummary, RpcError> {
        let actor = ai_actor(p.by, p.ai_app.as_deref());
        let action = ActivityAction::SpeedCap {
            bytes_per_sec: p.max_bytes_per_sec,
            for_secs: p.for_secs,
        };
        let d = self.set_download_speed(p)?;
        if let Some(app) = actor {
            self.note(Some(app), action, &d);
        }
        Ok(d)
    }

    /// `download.schedule`, written down when an AI asks.
    pub fn schedule_by(&self, p: ScheduleParams) -> Result<DownloadSummary, RpcError> {
        let d = self.set_schedule(&p)?;
        if let Some(app) = ai_actor(p.by, p.ai_app.as_deref()) {
            let schedule = d.schedule.unwrap_or_default();
            let action = ActivityAction::Scheduled {
                start_at: schedule.start_at,
                pause_at: schedule.pause_at,
            };
            self.note(Some(app), action, &d);
        }
        Ok(d)
    }

    /// `daemon.set_limits`; an AI's cap on every download is written down.
    pub fn set_limits_by(&self, p: SetLimitsParams) -> Result<DaemonLimits, RpcError> {
        let actor = ai_actor(p.by, p.ai_app.as_deref());
        let cap = p
            .max_bytes_per_sec
            .map(|bytes_per_sec| ActivityAction::SpeedCap {
                bytes_per_sec,
                for_secs: p.speed_for_secs,
            });
        let limits = self.set_limits(p)?;
        if let (Some(app), Some(action)) = (actor, cap) {
            self.activity.lock().unwrap().push(ActivityEntry {
                at_ms: now_ms(),
                app: Some(app),
                action,
                download_id: None,
                name: ALL_DOWNLOADS.to_string(),
                size_bytes: None,
            });
        }
        Ok(limits)
    }

    pub fn cancel_by(&self, p: CancelDownloadParams) -> Result<DownloadSummary, RpcError> {
        let actor = ai_actor(p.by, p.ai_app.as_deref());
        let d = self.cancel_download(p)?;
        if let Some(app) = actor {
            self.note(Some(app), ActivityAction::Cancelled, &d);
        }
        Ok(d)
    }

    /// The AI's OK is logged under its name, the user's as theirs. Only an
    /// AI's add or new link makes a download wait, so every OK is for one.
    pub fn allow_by(&self, p: ControlParams) -> Result<DownloadSummary, RpcError> {
        let d = self.allow_download(&p.id)?;
        self.note(
            ai_actor(p.by, p.ai_app.as_deref()),
            ActivityAction::Allowed,
            &d,
        );
        Ok(d)
    }
}
