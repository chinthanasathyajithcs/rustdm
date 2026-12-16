//! After a download (N1c): unpack it into a new folder beside it, or scan
//! it for viruses. Each runs on a thread of its own and shows on the
//! download as it goes; the file itself is never changed.

use super::core::DaemonCore;
use super::task::TaskRecord;
use crate::ipc::protocol::{
    ControlParams, DownloadStatus, DownloadSummary, RpcError, ScanState, UnpackParams, UnpackState,
};
use crate::scan::Verdict;
use crate::unpack::{archive_of, UnpackError};
use std::path::PathBuf;
use std::sync::atomic::AtomicU8;
use std::sync::{Arc, Mutex};

const NOT_FINISHED: &str = "it isn't finished: wait until it completes";
const UNPACK_KINDS: &str =
    "rustdm unpacks .zip, .7z, .rar and numbered parts (.part1.rar, .7z.001)";

impl DaemonCore {
    /// `download.unpack`: start unpacking a finished download.
    pub fn unpack_by(&self, p: UnpackParams) -> Result<DownloadSummary, RpcError> {
        let task = self.get_task(&p.id)?;
        let (archive, percent) = {
            let mut t = task.lock().unwrap();
            let file = finished_file(&t)?;
            if matches!(t.unpack, Some(UnpackState::Running { .. })) {
                return Err(RpcError::operation_in_progress(&p.id, "unpack"));
            }
            let name = t.filename.clone();
            let archive = archive_of(&file).ok_or_else(|| {
                RpcError::invalid_params(format!("{name} isn't an archive: {UNPACK_KINDS}"))
            })?;
            let percent = Arc::new(AtomicU8::new(u8::MAX));
            t.unpack = Some(UnpackState::Running { percent: None });
            t.unpack_percent = Some(Arc::clone(&percent));
            (archive, percent)
        };
        self.persist();
        let summary = task.lock().unwrap().to_summary();
        self.note_after(p.by, p.ai_app.as_deref(), true, &summary);
        let core = self.clone();
        let job_task = Arc::clone(&task);
        let started = run_apart("rustdm-unpack", move || {
            let task = job_task;
            let result = crate::unpack::unpack(&archive, p.password.as_deref(), &percent);
            let state = match result {
                Ok(done) => UnpackState::Done {
                    folder: done.folder,
                    files: done.files,
                },
                Err(UnpackError::NeedsPassword) => UnpackState::NeedsPassword,
                Err(UnpackError::Needs7Zip) => UnpackState::Needs7Zip,
                Err(UnpackError::Failed(error)) => UnpackState::Failed { error },
            };
            core.finish(&task, |t| {
                t.unpack = Some(state);
                t.unpack_percent = None;
            });
        });
        if let Err(error) = started {
            self.finish(&task, |t| {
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
