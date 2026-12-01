//! `rdm mcp`: the MCP server Claude Desktop and Claude Code start, speaking
//! MCP over stdin and stdout and passing each request to rdmd (spec MCP1).
//! Nothing but MCP messages goes to stdout; logs go to stderr.

pub mod answers;
pub mod batch;
mod control;
mod download;
pub mod fence;
pub mod install;
pub mod link;
pub mod tools;

use crate::daemon::launch::{daemon_exe_path, spawn_detached};
use crate::ipc::transport::IpcEndpoint;
use link::DaemonLink;
use rmcp::ServiceExt;
use std::sync::Arc;
use tools::RustdmServer;

/// Serve Claude on stdin and stdout until it closes them.
pub async fn serve_stdio(endpoint: IpcEndpoint) -> Result<(), Box<dyn std::error::Error>> {
    let spawn_at = endpoint.clone();
    let spawn = Arc::new(move || spawn_detached(&daemon_exe_path()?, &spawn_at));
    let server = RustdmServer::new(DaemonLink::new(endpoint, spawn));
    let running = server.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
