//! `rdm mcp`'s line to rdmd: connects on first use (starting rdmd when it is
//! not running), checks rdmd is the same version, and reconnects once after
//! rdmd restarts.

use crate::ipc::client::{connect_or_spawn, ClientError, DaemonClient};
use crate::ipc::protocol::{
    Found, CODE_ALREADY_DOWNLOADED, CODE_DOWNLOAD_NOT_FOUND, CODE_DUPLICATE_DOWNLOAD,
};
use crate::ipc::transport::IpcEndpoint;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io;
use std::sync::Arc;
use std::time::Duration;

/// How long to wait for an rdmd this program started to begin listening.
const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Starts rdmd; in tests, whatever the test needs.
pub type Spawn = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

/// Why a request to rdmd did not get an answer Claude can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpFailure {
    /// rdmd runs another version of rustdm.
    Updated,
    /// rdmd was not running and could not be started.
    NotStarted(String),
    /// No such download (or one Claude may not see).
    NotFound,
    /// rdmd refused, with its reason.
    Refused(String),
    /// The user already has the file (spec MCP2a, 6).
    AlreadyHave(Found),
    /// The link is being downloaded now, as this download.
    AlreadyDownloading { id: String },
}

pub struct DaemonLink {
    endpoint: IpcEndpoint,
    spawn: Spawn,
    version: String,
    client: tokio::sync::Mutex<Option<DaemonClient>>,
}

impl DaemonLink {
    pub fn new(endpoint: IpcEndpoint, spawn: Spawn) -> Self {
        Self {
            endpoint,
            spawn,
            version: crate::VERSION.to_string(),
            client: tokio::sync::Mutex::new(None),
        }
    }

    /// Expect rdmd to report `version` instead of this build's. For tests.
    pub fn expecting_version(mut self, version: &str) -> Self {
        self.version = version.to_string();
        self
    }

    /// The same rdmd on a connection of its own, for requests side by side.
    pub fn another(&self) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            spawn: Arc::clone(&self.spawn),
            version: self.version.clone(),
            client: tokio::sync::Mutex::new(None),
        }
    }

    /// Send one request; after a lost connection, connect again and send it once more.
    pub async fn call<R: DeserializeOwned>(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<R, McpFailure> {
        let mut slot = self.client.lock().await;
        for attempt in 0..2 {
            if slot.is_none() {
                *slot = Some(self.connect().await?);
            }
            let client = slot.as_mut().expect("connected above");
            match client.call(method, params.clone()).await {
                Ok(answer) => return Ok(answer),
                Err(ClientError::ConnectionClosed | ClientError::Transport(_)) if attempt == 0 => {
                    *slot = None;
                }
                Err(e) => return Err(failure(e)),
            }
        }
        Err(McpFailure::Refused(
            "rdmd closed the connection".to_string(),
        ))
    }

    async fn connect(&self) -> Result<DaemonClient, McpFailure> {
        let spawn = Arc::clone(&self.spawn);
        let mut client = connect_or_spawn(&self.endpoint, move || spawn(), SPAWN_TIMEOUT)
            .await
            .map_err(|e| McpFailure::NotStarted(e.to_string()))?;
        let ping = client.ping().await.map_err(failure)?;
        if ping.version != self.version {
            return Err(McpFailure::Updated);
        }
        Ok(client)
    }
}

fn failure(e: ClientError) -> McpFailure {
    match e {
        ClientError::Rpc(err) if err.code == CODE_DOWNLOAD_NOT_FOUND => McpFailure::NotFound,
        ClientError::Rpc(err) if err.code == CODE_ALREADY_DOWNLOADED => err
            .data
            .and_then(|data| serde_json::from_value(data).ok())
            .map(McpFailure::AlreadyHave)
            .unwrap_or(McpFailure::Refused(err.message)),
        ClientError::Rpc(err) if err.code == CODE_DUPLICATE_DOWNLOAD => {
            let id = err.data.as_ref().and_then(|d| d["existing_id"].as_str());
            match id {
                Some(id) => McpFailure::AlreadyDownloading { id: id.to_string() },
                None => McpFailure::Refused("This link is already being downloaded.".to_string()),
            }
        }
        ClientError::Rpc(err) => McpFailure::Refused(err.message),
        other => McpFailure::Refused(other.to_string()),
    }
}
