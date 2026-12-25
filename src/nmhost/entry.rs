//! rdm as the browser extension's native messaging host. Chrome and Edge
//! start the program named in the host manifest (rdm itself) with the
//! extension's address as the first argument, and talk to it over stdin and
//! stdout; stdout carries frames only.

use crate::browsers::Browser;
use crate::ipc::transport::IpcEndpoint;
use crate::nmhost::origin::{check_caller, BUNDLED_EXTENSION_ID};
use crate::nmhost::relay::{run_host, Caller};
use std::time::Duration;

/// How a browser names the extension that starts its native host.
const EXTENSION_ADDRESS: &str = "chrome-extension://";

/// True when the browser started this program as the extension's host: its
/// first argument is an extension address. A person never types one.
pub fn is_browser_call(args: &[String]) -> bool {
    args.first()
        .is_some_and(|first| first.starts_with(EXTENSION_ADDRESS))
}

/// Overrides the daemon endpoint. Read only by builds with the `testing`
/// feature; a release build always uses the per-user default.
#[cfg(feature = "testing")]
const ENDPOINT_ENV: &str = "RUSTDM_ENDPOINT";
/// How long to wait for a blocked stdin read before exiting anyway.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(200);

#[cfg(feature = "testing")]
fn daemon_endpoint() -> Result<IpcEndpoint, String> {
    match std::env::var(ENDPOINT_ENV) {
        Ok(raw) if !raw.is_empty() => crate::nmhost::relay::endpoint_from_override(&raw),
        _ => Ok(IpcEndpoint::default_endpoint()),
    }
}

#[cfg(not(feature = "testing"))]
fn daemon_endpoint() -> Result<IpcEndpoint, String> {
    Ok(IpcEndpoint::default_endpoint())
}

/// Why the host stopped early, and the exit code that tells the browser.
#[derive(Debug)]
pub struct HostFailure {
    /// 2 for a refused caller or setup, 1 for anything else.
    pub code: u8,
    pub message: String,
}

impl HostFailure {
    fn new(code: u8, message: impl std::fmt::Display) -> Self {
        Self {
            code,
            message: message.to_string(),
        }
    }
}

/// Leave a note of which browser the extension called from, for the dashboard.
/// The extension is served whether or not that works.
fn note_browser(browser: Browser, extension: &str) {
    let data_dir = crate::daemon::queue_store::default_data_dir();
    let now = crate::tools::release::now_unix();
    if let Err(e) = crate::browsers::seen::mark(&data_dir, browser, extension, now) {
        tracing::warn!("couldn't note that {} is connected: {e}", browser.name());
    }
}

/// Serve the browser extension over stdin and stdout. `args` are the
/// program's arguments; the first is the extension's address.
pub fn run(args: &[String]) -> Result<(), HostFailure> {
    let extension = check_caller(args).map_err(|e| HostFailure::new(2, e))?;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();

    let browser = crate::browsers::caller::started_by();
    if let Some(browser) = browser {
        note_browser(browser, extension);
    }
    let endpoint = daemon_endpoint().map_err(|e| HostFailure::new(2, e))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| HostFailure::new(1, format!("cannot start: {e}")))?;
    // The browser updates the store's extension; only rustdm's own needs to be
    // told that its files changed.
    let caller = Caller {
        browser,
        bundled: (extension == BUNDLED_EXTENSION_ID)
            .then(crate::browsers::extension_folder)
            .flatten(),
    };
    let result = runtime.block_on(run_host(
        &mut tokio::io::stdin(),
        &mut tokio::io::stdout(),
        &endpoint,
        &caller,
    ));
    // A stdin read can still be pending in a helper thread; do not wait for it.
    runtime.shutdown_timeout(SHUTDOWN_GRACE);

    result.map_err(|e| HostFailure::new(1, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_browser_is_recognised_by_the_extension_address() {
        assert!(is_browser_call(&args(&[
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/",
            "--parent-window=0"
        ])));
        assert!(is_browser_call(&args(&["chrome-extension://unknown/"])));
    }

    #[test]
    fn ordinary_commands_are_not_the_browser() {
        assert!(!is_browser_call(&args(&[])));
        assert!(!is_browser_call(&args(&["list"])));
        assert!(!is_browser_call(&args(&["add", "chrome-extension://x/"])));
        assert!(!is_browser_call(&args(&["https://example.com/file.zip"])));
    }
}
