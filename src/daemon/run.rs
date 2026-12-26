//! The background daemon in the foreground: `rdm daemon run`. rdm starts it
//! this way, detached, whenever a command needs it; it can also be run by
//! hand to watch its log.

use crate::daemon::log::open_log_file;
use crate::daemon::queue_store::{default_data_dir, DATA_DIR_ENV};
use crate::daemon::service::{run_daemon, ServiceError, DEFAULT_SETTLE_TIMEOUT};
use crate::ipc::client::EXIT_ALREADY_RUNNING;
use crate::ipc::transport::IpcEndpoint;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The data folder: `data_dir` when given, then `$RUSTDM_DATA_DIR`, then the
/// usual place.
pub fn data_dir_or_default(data_dir: Option<PathBuf>) -> PathBuf {
    data_dir
        .or_else(|| std::env::var_os(DATA_DIR_ENV).map(PathBuf::from))
        .unwrap_or_else(default_data_dir)
}

/// Why `rdm daemon run` ended without being asked to.
#[derive(Debug, thiserror::Error)]
#[error("the daemon stopped: {0}")]
pub struct Stopped(#[from] ServiceError);

impl Stopped {
    /// Tells the program that started the daemon whether another one runs.
    pub fn exit_code(&self) -> u8 {
        match self.0 {
            ServiceError::AlreadyRunning(_) => EXIT_ALREADY_RUNNING,
            _ => 1,
        }
    }
}

/// Run the daemon at `endpoint` until a stop request or a signal. Sets up
/// logging itself (stderr and `rdmd.log`), so the caller must not.
pub async fn run(endpoint: IpcEndpoint, data_dir: PathBuf) -> Result<(), Stopped> {
    init_logging(&data_dir);
    crate::tray::start_beside_daemon(&endpoint);
    // The daily update check, for the usual daemon only (never a test's).
    if endpoint == IpcEndpoint::default_endpoint() {
        tokio::spawn(crate::update::keep_checking(
            data_dir.clone(),
            crate::update::Sources::github(),
        ));
    }

    run_daemon(
        &endpoint,
        Some(&data_dir),
        shutdown_signal(),
        DEFAULT_SETTLE_TIMEOUT,
    )
    .await
    .map_err(Stopped)
}

/// Log to stderr and to `<data_dir>/rdmd.log`. When `rdm` starts the daemon in
/// the background its stderr goes nowhere, so the file is the only record.
fn init_logging(data_dir: &Path) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    match open_log_file(data_dir) {
        Ok(file) => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(std::io::stderr.and(Arc::new(file)))
            .init(),
        Err(e) => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .init();
            tracing::warn!("cannot open the log file in {}: {e}", data_dir.display());
        }
    }
}

/// Resolves on Ctrl+C. If the handler cannot be registered, logs it and never
/// resolves, so the daemon keeps running. The other signal sources below do the same.
async fn ctrl_c() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        tracing::warn!("cannot listen for Ctrl+C: {e}");
        std::future::pending::<()>().await;
    }
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};

    // Registering a SIGHUP handler replaces the default action, so closing the
    // terminal that started rdmd does not kill it.
    let _hangup = signal(SignalKind::hangup());

    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(e) => {
                tracing::warn!("cannot listen for SIGTERM: {e}");
                std::future::pending::<()>().await;
            }
        }
    };

    tokio::select! {
        _ = ctrl_c() => {}
        _ = terminate => {}
    }
}

#[cfg(windows)]
async fn shutdown_signal() {
    use tokio::signal::windows;

    let ctrl_break = async {
        match windows::ctrl_break() {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(e) => {
                tracing::warn!("cannot listen for Ctrl+Break: {e}");
                std::future::pending::<()>().await;
            }
        }
    };
    let ctrl_close = async {
        match windows::ctrl_close() {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(e) => {
                tracing::warn!("cannot listen for console close: {e}");
                std::future::pending::<()>().await;
            }
        }
    };

    tokio::select! {
        _ = ctrl_c() => {}
        _ = ctrl_break => {}
        _ = ctrl_close => {}
    }
}
