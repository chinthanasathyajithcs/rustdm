//! Stopping the background daemon and starting it again as a new process: for
//! `rdm daemon stop`, a daemon of an older version, and one that Windows
//! Security lets into a folder only once it is started again.

use super::launch::{daemon_exe_path, spawn_detached};
use super::service::{daemon_holds_lock, DEFAULT_SETTLE_TIMEOUT};
use crate::ipc::client::{connect_or_spawn, ClientError, DaemonClient, START_WAIT};
use crate::ipc::transport::IpcEndpoint;
use std::time::{Duration, Instant};

/// How often a stopping daemon is looked at again.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Time allowed on top of the daemon's own settle timeout.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long a stopping daemon may take in all.
pub const STOP_TIMEOUT: Duration = DEFAULT_SETTLE_TIMEOUT.saturating_add(STOP_GRACE);

/// The daemon holds its lock until downloads have saved state and it exits.
/// False when it still does after `STOP_TIMEOUT`.
pub async fn wait_until_stopped(endpoint: &IpcEndpoint) -> bool {
    let deadline = Instant::now() + STOP_TIMEOUT;
    while daemon_holds_lock(endpoint) {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(STOP_POLL_INTERVAL).await;
    }
    true
}

/// Connect to the daemon, starting it if nothing is listening yet.
pub async fn connect_or_start(endpoint: &IpcEndpoint) -> Result<DaemonClient, ClientError> {
    connect_or_spawn(
        endpoint,
        || spawn_detached(&daemon_exe_path()?, endpoint),
        START_WAIT,
    )
    .await
}

/// Stop the daemon behind `client` and start it again. Its downloads pause and
/// go on by themselves.
pub async fn restart(
    client: &mut DaemonClient,
    endpoint: &IpcEndpoint,
) -> Result<DaemonClient, ClientError> {
    client.shutdown().await?;
    wait_until_stopped(endpoint).await;
    connect_or_start(endpoint).await
}
