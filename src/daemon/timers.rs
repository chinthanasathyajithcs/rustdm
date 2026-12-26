//! Times that act by themselves (N1d): a download that starts or pauses at a
//! set time, and speed caps that end and give back the cap from before.

use super::core::DaemonCore;
use super::task::TaskRecord;
use crate::ipc::protocol::{
    AddedBy, CapUntil, DownloadStatus, DownloadSummary, RpcError, ScheduleParams,
};
use crate::when::{now_unix, MAX_AHEAD_SECS};

/// A queued download whose start time is still to come: it stays in line.
pub(super) fn waits_for_its_time(task: &TaskRecord, now: u64) -> bool {
    task.schedule.start_at.is_some_and(|at| at > now)
}

/// A cap for `for_secs`, giving back `before` then: the cap from before an
/// earlier timed cap, when one is still running, so caps don't stack.
pub(super) fn timed_cap(
    for_secs: Option<u64>,
    now: u64,
    before: u64,
    running: Option<CapUntil>,
) -> Result<Option<CapUntil>, RpcError> {
    let Some(secs) = for_secs else {
        return Ok(None);
    };
    if !(1..=MAX_AHEAD_SECS).contains(&secs) {
        return Err(RpcError::invalid_params(
            "a timed speed cap lasts 1 second to 30 days",
        ));
    }
    Ok(Some(CapUntil {
        until: now + secs,
        then_bytes_per_sec: running.map_or(before, |cap| cap.then_bytes_per_sec),
    }))
}

/// The cap to set, and the user's own cap to keep for later. An AI app that
/// takes its cap off gives back the one from before; what the user sets counts
/// from then on. `before` is the cap without a timed one that is running.
pub(super) fn cap_with_ai(
    by: Option<AddedBy>,
    wanted: u64,
    is_timed: bool,
    before: u64,
    kept: Option<u64>,
) -> (u64, Option<u64>) {
    if by != Some(AddedBy::Ai) {
        return (wanted, None);
    }
    match (is_timed, wanted) {
        // It ends by itself and gives back what was there.
        (true, _) => (wanted, kept),
        (false, 0) => (kept.unwrap_or(0), None),
        (false, _) => (wanted, kept.or(Some(before))),
    }
}

fn check_times(p: &ScheduleParams, now: u64) -> Result<(), RpcError> {
    let too_far = |at: Option<u64>| at.is_some_and(|at| at > now + MAX_AHEAD_SECS);
    if too_far(p.start_at) || too_far(p.pause_at) {
        return Err(RpcError::invalid_params("a time more than 30 days away"));
    }
    if p.pause_at.is_some_and(|at| at <= now) {
        return Err(RpcError::invalid_params(
            "the pause time has already passed",
        ));
    }
    if let (Some(start), Some(pause)) = (p.start_at, p.pause_at) {
        if pause <= start {
            return Err(RpcError::invalid_params(
                "the pause time must come after the start time",
            ));
        }
    }
    Ok(())
}

impl DaemonCore {
    /// `download.schedule`: set when a download starts and pauses by itself.
    /// A later start puts a running download back in line, and a paused or
    /// failed one in line for then; a start time already come starts it now.
    pub fn set_schedule(&self, p: &ScheduleParams) -> Result<DownloadSummary, RpcError> {
        let now = now_unix();
        check_times(p, now)?;
        let later = p.start_at.filter(|at| *at > now);
        let task_lock = self.get_task(&p.id)?;
        let resume = {
            let mut task = task_lock.lock().unwrap();
            match task.status {
                DownloadStatus::Completed => return Err(RpcError::already_completed(&p.id)),
                DownloadStatus::Pausing => {
                    return Err(RpcError::operation_in_progress(&p.id, "pausing"))
                }
                DownloadStatus::Cancelled if task.running => {
                    return Err(RpcError::operation_in_progress(&p.id, "cancelling"))
                }
                _ => {}
            }
            task.schedule.start_at = later;
            task.schedule.pause_at = p.pause_at;
            match task.status {
                DownloadStatus::Active | DownloadStatus::Retrying if later.is_some() => {
                    task.status = DownloadStatus::Queued;
                    task.retry_at = None;
                    if let Some(tx) = task.cancel_tx.as_ref().filter(|_| task.running) {
                        let _ = tx.send(true);
                    }
                    false
                }
                DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled => {
                    p.start_at.is_some()
                }
                _ => false,
            }
        };
        if resume {
            // In line now; `schedule` holds it back until its time.
            return self.resume_download(&p.id);
        }
        self.persist();
        self.schedule();
        let summary = task_lock.lock().unwrap().to_summary();
        Ok(summary)
    }

    /// Act on every time that has come: start, pause, and end speed caps.
    /// Called on every daemon tick.
    pub fn run_timers(&self) {
        let now = now_unix();
        let mut to_pause = Vec::new();
        let mut changed = false;
        {
            let mut state = self.state.lock().unwrap();
            if state.is_shutting_down {
                return;
            }
            if let Some(cap) = state.limits.speed_until.filter(|c| c.until <= now) {
                state.limits.max_bytes_per_sec = cap.then_bytes_per_sec;
                state.limits.speed_until = None;
                changed = true;
            }
            for task_lock in state.downloads.values() {
                let mut task = task_lock.lock().unwrap();
                let schedule = &mut task.schedule;
                let ended_cap = schedule.speed_until.filter(|c| c.until <= now);
                if ended_cap.is_some() {
                    schedule.speed_until = None;
                }
                if schedule.start_at.is_some_and(|at| at <= now) {
                    schedule.start_at = None;
                    changed = true;
                }
                if schedule.pause_at.is_some_and(|at| at <= now) {
                    schedule.pause_at = None;
                    to_pause.push(task.id.clone());
                }
                if let Some(cap) = ended_cap {
                    task.speed_limiter.set_bytes_per_sec(cap.then_bytes_per_sec);
                    changed = true;
                }
            }
        }
        for id in &to_pause {
            if let Err(e) = self.pause_download(id) {
                tracing::warn!("could not pause {id} at its set time: {}", e.message);
            }
        }
        if changed || !to_pause.is_empty() {
            self.persist();
            self.schedule();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timed_cap_gives_back_the_cap_from_before() {
        let cap = timed_cap(Some(600), 1000, 5000, None).unwrap();
        assert_eq!(
            cap,
            Some(CapUntil {
                until: 1600,
                then_bytes_per_sec: 5000
            })
        );
        // A second timed cap still gives back the first one's "before".
        let again = timed_cap(Some(60), 1100, 99, cap).unwrap();
        assert_eq!(again.unwrap().then_bytes_per_sec, 5000);
        assert_eq!(timed_cap(None, 1000, 5000, cap), Ok(None));
        assert!(timed_cap(Some(0), 1000, 0, None).is_err());
    }

    #[test]
    fn times_must_be_in_order_and_ahead() {
        let p = |start_at, pause_at| ScheduleParams {
            id: "dl_1".into(),
            start_at,
            pause_at,
            ..Default::default()
        };
        assert!(check_times(&p(Some(200), Some(300)), 100).is_ok());
        assert!(check_times(&p(None, None), 100).is_ok());
        assert!(check_times(&p(Some(300), Some(200)), 100).is_err());
        assert!(check_times(&p(None, Some(50)), 100).is_err());
        assert!(check_times(&p(Some(100 + MAX_AHEAD_SECS + 1), None), 100).is_err());
    }
}
