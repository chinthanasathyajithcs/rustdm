use clap::Parser;
use rustdm::daemon::log::open_log_file;
use rustdm::daemon::queue_store::{default_data_dir, DATA_DIR_ENV};
use rustdm::daemon::service::{run_daemon, DEFAULT_SETTLE_TIMEOUT};
use rustdm::ipc::transport::IpcEndpoint;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "rdmd",
    version = rustdm::VERSION,
    about = "rustdm background download daemon"
)]
struct Args {
    /// IPC endpoint: a socket path on Unix, a pipe name on Windows
    #[arg(long)]
    endpoint: Option<String>,
    /// Folder for the saved download queue (default: $RUSTDM_DATA_DIR, then
    /// %LOCALAPPDATA%\rustdm on Windows or ~/.local/state/rustdm elsewhere)
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> ExitCode {
    // Tests on Windows use a copy of this program as a pretend tool.
    #[cfg(feature = "testing")]
    if rustdm::testing::fake_releases::answer_version_if_fake() {
        return ExitCode::SUCCESS;
    }
    let args = Args::parse();
    let endpoint = args
        .endpoint
        .as_deref()
        .map(IpcEndpoint::from_arg)
        .unwrap_or_else(IpcEndpoint::default_endpoint);
    let data_dir = args
        .data_dir
        .or_else(|| std::env::var_os(DATA_DIR_ENV).map(PathBuf::from))
        .unwrap_or_else(default_data_dir);
    init_logging(&data_dir);
    rustdm::tray::start_beside_daemon(&endpoint);
    // The daily update check, for the usual daemon only (never a test's).
    if endpoint == IpcEndpoint::default_endpoint() {
        tokio::spawn(rustdm::update::keep_checking(
            data_dir.clone(),
            rustdm::update::Sources::github(),
        ));
    }

    match run_daemon(
        &endpoint,
        Some(&data_dir),
        shutdown_signal(),
        DEFAULT_SETTLE_TIMEOUT,
    )
    .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rdmd: {e}");
            ExitCode::FAILURE
        }
    }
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
