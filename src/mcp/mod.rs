//! `rdm mcp`: the MCP server Claude Desktop and Claude Code start, speaking
//! MCP over stdin and stdout and passing each request to rdmd (spec MCP1).
//! Nothing but MCP messages goes to stdout; logs go to stderr.

pub mod answers;
pub mod batch;
mod control;
mod download;
pub mod fence;
pub mod folder;
pub mod icon;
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
    let opener = dashboard_opener(endpoint.clone());
    let server = RustdmServer::new(DaemonLink::new(endpoint, spawn)).with_opener(opener);
    let running = server.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}

/// Opens `rdm`'s dashboard in a window of its own. On Windows `start` gives
/// it a new console, so it never shares this process's stdin and stdout,
/// which belong to Claude. Elsewhere there is no window to open.
fn dashboard_opener(endpoint: IpcEndpoint) -> tools::Opener {
    Arc::new(move || {
        if !cfg!(windows) {
            return Ok(());
        }
        let rdm = install::this_rdm()?;
        std::process::Command::new("cmd")
            // `start` takes its first quoted argument as the window title.
            .args(["/C", "start", "", "/D"])
            .arg(rdm.parent().unwrap_or(&rdm))
            .arg(&rdm)
            .arg("--endpoint")
            .arg(endpoint.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    })
}
