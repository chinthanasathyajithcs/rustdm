//! After a download (N1c): unpack it into a new folder beside it, or scan
//! it for viruses. Each runs on a thread of its own and shows on the
//! download as it goes; the file itself is never changed.

use super::core::DaemonCore;
use super::duplicates::id_number;
use super::task::TaskRecord;
use crate::disk::available_space;
use crate::ipc::protocol::{
    AddedBy, ControlParams, DownloadStatus, DownloadSummary, RpcError, ScanState, UnpackParams,
    UnpackState,
};
use crate::scan::Verdict;
use crate::unpack::{archive_of, Archive, UnpackError};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU8;
use std::sync::{Arc, Mutex};

const NOT_FINISHED: &str = "it isn't finished: wait until it completes";
const UNPACK_KINDS: &str =
    "rustdm unpacks .zip, .7z, .rar and numbered parts (.part1.rar, .7z.001)";

impl DaemonCore {
    /// `download.unpack`: start unpacking a finished download. One that isn't
    /// finished, or whose set isn't, is unpacked by itself once it is.
    pub fn unpack_by(&self, p: UnpackParams) -> Result<DownloadSummary, RpcError> {
        let task = self.get_task(&p.id)?;
        let summary = if self.may_unpack_now(&task) {
            self.start_unpack(&task, p.password)?
        } else {
            plan_unpack(&mut task.lock().unwrap(), p.password, p.by)?;
            // It may have finished just now.
            self.unpack_if_wanted(&task);
            self.persist();
            let planned = task.lock().unwrap().to_summary();
            planned
        };
        self.note_after(p.by, p.ai_app.as_deref(), true, &summary);
        Ok(summary)
    }

    /// `task` is finished, and no other part of its set is still to come.
    fn may_unpack_now(&self, task: &Arc<Mutex<TaskRecord>>) -> bool {
        let archive = {
            let t = task.lock().unwrap();
            if t.status != DownloadStatus::Completed {
                return false;
            }
            archive_of(&t.saved_as())
        };
        let to_come = |part: &Arc<Mutex<TaskRecord>>| {
            !matches!(
                part.lock().unwrap().status,
                DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
            )
        };
        archive.is_none_or(|a| !self.parts_of(&a, task).iter().any(to_come))
    }

    /// The downloads `archive` is made of: one, or every part of a set. The
    /// list may hold several of one file, such as a failed one and the one
    /// that replaced it. `asked` counts, else the one that has the file, else
    /// one still to come, and of equal ones the newest.
    fn parts_of(
        &self,
        archive: &Archive,
        asked: &Arc<Mutex<TaskRecord>>,
    ) -> Vec<Arc<Mutex<TaskRecord>>> {
        let all: Vec<_> = {
            let state = self.state.lock().unwrap();
            state.downloads.values().cloned().collect()
        };
        let mut parts = HashMap::new();
        for task in all {
            let (file, status, number) = {
                let t = task.lock().unwrap();
                (t.saved_as(), t.status, id_number(&t.id))
            };
            if archive_of(&file).as_ref() != Some(archive) {
                continue;
            }
            let use_of_it = match status {
                DownloadStatus::Completed if file.is_file() => 2,
                DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled => 0,
                _ => 1,
            };
            let rank = (Arc::ptr_eq(&task, asked), use_of_it, number);
            match parts.get(&file) {
                Some((better, _)) if *better > rank => {}
                _ => {
                    parts.insert(file, (rank, task));
                }
            }
        }
        parts.into_values().map(|(_, task)| task).collect()
    }

    /// `done` has just finished: unpack it if that was asked for, or if every
    /// archive is. A set is unpacked once, when its last part is here.
    pub(super) fn unpack_if_wanted(&self, done: &Arc<Mutex<TaskRecord>>) {
        let every = self.get_defaults().unpack_finished;
        let archive = {
            let mut t = done.lock().unwrap();
            if t.status != DownloadStatus::Completed {
                return;
            }
            let archive = archive_of(&t.saved_as());
            if archive.is_none() && std::mem::take(&mut t.unpack_when_done) {
                let error = not_an_archive(&t.filename);
                t.unpack = Some(UnpackState::Failed { error });
            }
            archive
        };
        let Some(archive) = archive else { return };
        let parts = self.parts_of(&archive, done);
        let (mut asked, mut size, mut password) = (false, 0, None);
        for part in &parts {
            let t = part.lock().unwrap();
            if t.status != DownloadStatus::Completed {
                return;
            }
            asked |= t.unpack_when_done;
            size += t.total_bytes.unwrap_or(0);
            password = password.or_else(|| t.unpack_password.clone());
        }
        let first = parts
            .iter()
            .find(|t| t.lock().unwrap().saved_as() == archive.path())
            .unwrap_or(done);
        // Two parts can finish at the same moment: the other has seen to it.
        let is_done = match &first.lock().unwrap().unpack {
            Some(UnpackState::Done { folder, .. }) => folder.is_dir(),
            _ => false,
        };
        if !asked && (!every || is_done || !archive.path().is_file()) {
            return;
        }
        for part in &parts {
            let mut t = part.lock().unwrap();
            t.unpack_when_done = false;
            t.unpack_password = None;
        }
        if available_space(archive.path()).is_ok_and(|free| free < size) {
            let error = "there isn't enough free space for its files".to_string();
            first.lock().unwrap().unpack = Some(UnpackState::Failed { error });
            return;
        }
        if let Err(e) = self.start_unpack(first, password) {
            tracing::warn!(
                "couldn't unpack {}: {}",
                archive.path().display(),
                e.message
            );
        }
    }

    fn start_unpack(
        &self,
        task: &Arc<Mutex<TaskRecord>>,
        password: Option<String>,
    ) -> Result<DownloadSummary, RpcError> {
        let (archive, percent) = {
            let mut t = task.lock().unwrap();
            let file = finished_file(&t)?;
            if matches!(t.unpack, Some(UnpackState::Running { .. })) {
                return Err(RpcError::operation_in_progress(&t.id, "unpack"));
            }
            let archive = archive_of(&file)
                .ok_or_else(|| RpcError::invalid_params(not_an_archive(&t.filename)))?;
            let percent = Arc::new(AtomicU8::new(u8::MAX));
            t.unpack = Some(UnpackState::Running { percent: None });
            t.unpack_percent = Some(Arc::clone(&percent));
            t.unpack_when_done = false;
            (archive, percent)
        };
        self.persist();
        let summary = task.lock().unwrap().to_summary();
        let core = self.clone();
        let job_task = Arc::clone(task);
        let started = run_apart("rustdm-unpack", move || {
            let task = job_task;
            let result = crate::unpack::unpack(&archive, password.as_deref(), &percent);
            // The rest of the set may only be added later: then it is tried
            // again when the next part is finished.
            let wait_for_more = matches!(result, Err(UnpackError::MissingPart(_)));
            let state = match result {
                Ok(done) => {
                    if let Err(e) = crate::zone_mark::pass_on(archive.path(), &done.folder) {
                        tracing::warn!("couldn't mark every unpacked file: {e}");
                    }
                    UnpackState::Done {
                        folder: done.folder,
                        files: done.files,
                    }
                }
                Err(UnpackError::NeedsPassword) => UnpackState::NeedsPassword,
                Err(UnpackError::Needs7Zip) => UnpackState::Needs7Zip,
                Err(UnpackError::Failed(error) | UnpackError::MissingPart(error)) => {
                    UnpackState::Failed { error }
                }
            };
            core.finish(&task, |t| {
                t.unpack = Some(state);
                t.unpack_percent = None;
                t.unpack_when_done = wait_for_more;
                t.unpack_password = password.filter(|_| wait_for_more);
            });
        });
        if let Err(error) = started {
            self.finish(task, |t| {
                t.unpack = Some(UnpackState::Failed { error });
                t.unpack_percent = None;
            });
        }
        Ok(summary)
    }

    /// `download.scan`: start a virus scan of a finished download, and of
    /// the folder it was unpacked into, if it was.
    pub fn scan_by(&self, p: ControlParams) -> Result<DownloadSummary, RpcError> {
        let task = self.get_task(&p.id)?;
        let targets = {
            let mut t = task.lock().unwrap();
            let file = finished_file(&t)?;
            if t.scan == Some(ScanState::Running) {
                return Err(RpcError::operation_in_progress(&p.id, "scan"));
            }
            let mut targets = vec![file];
            if let Some(UnpackState::Done { folder, .. }) = &t.unpack {
                if folder.is_dir() {
                    targets.push(folder.clone());
                }
            }
            t.scan = Some(ScanState::Running);
            targets
        };
        self.persist();
        let summary = task.lock().unwrap().to_summary();
        self.note_after(p.by, p.ai_app.as_deref(), false, &summary);
        let core = self.clone();
        let job_task = Arc::clone(&task);
        let started = run_apart("rustdm-scan", move || {
            let state = scan(&targets);
            core.finish(&job_task, |t| t.scan = Some(state));
        });
        if let Err(error) = started {
            self.finish(&task, |t| t.scan = Some(ScanState::Failed { error }));
        }
        Ok(summary)
    }

    /// Write a finished job's result and save the queue.
    fn finish(&self, task: &Arc<Mutex<TaskRecord>>, write: impl FnOnce(&mut TaskRecord)) {
        write(&mut task.lock().unwrap());
        self.persist();
    }
}

fn scan(targets: &[PathBuf]) -> ScanState {
    let scanner = match crate::scan::find() {
        Ok(scanner) => scanner,
        Err(hint) => return ScanState::NoScanner { hint },
    };
    let paths: Vec<&std::path::Path> = targets.iter().map(PathBuf::as_path).collect();
    let name = scanner.name.to_string();
    match scanner.scan(&paths) {
        Verdict::Clean => ScanState::Clean { scanner: name },
        Verdict::Threats(names) => ScanState::Threats {
            scanner: name,
            names,
        },
        Verdict::NoScanner(hint) => ScanState::NoScanner { hint },
        Verdict::Failed(error) => ScanState::Failed { error },
    }
}

fn not_an_archive(name: &str) -> String {
    format!("{name} isn't an archive: {UNPACK_KINDS}")
}

/// Unpack `t` once it is finished. Asked again by the user, it is not.
fn plan_unpack(
    t: &mut TaskRecord,
    password: Option<String>,
    by: Option<AddedBy>,
) -> Result<(), RpcError> {
    if t.status == DownloadStatus::Cancelled {
        return Err(RpcError::invalid_params(format!(
            "{}: {NOT_FINISHED}",
            t.filename
        )));
    }
    // Before the engine has picked a name, a link's may say nothing.
    let other_file = t.output.as_deref().is_some_and(|f| archive_of(f).is_none());
    if t.video.is_some() || other_file {
        return Err(RpcError::invalid_params(not_an_archive(&t.filename)));
    }
    t.unpack_when_done = by == Some(AddedBy::Ai) || !t.unpack_when_done;
    t.unpack_password = password.filter(|_| t.unpack_when_done);
    Ok(())
}

impl TaskRecord {
    /// Where its file is, or will be as far as is known.
    fn saved_as(&self) -> PathBuf {
        self.output
            .clone()
            .unwrap_or_else(|| self.directory.join(&self.filename))
    }
}

/// The finished file of a completed download that is still on disk.
fn finished_file(t: &TaskRecord) -> Result<PathBuf, RpcError> {
    if t.status != DownloadStatus::Completed {
        return Err(RpcError::invalid_params(format!(
            "{}: {NOT_FINISHED}",
            t.filename
        )));
    }
    match &t.output {
        Some(path) if path.is_file() => Ok(path.clone()),
        _ => Err(RpcError::invalid_params(format!(
            "{} is no longer where it was saved",
            t.filename
        ))),
    }
}

/// Run a long job on a thread of its own, so no request waits for it.
fn run_apart(name: &str, job: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(job)
        .map(drop)
        .map_err(|e| format!("couldn't start: {e}"))
}
