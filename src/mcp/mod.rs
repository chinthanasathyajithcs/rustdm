//! `rdm mcp`: the MCP server Claude Desktop and Claude Code start, speaking
//! MCP over stdin and stdout and passing each request to rdmd (spec MCP1).
//! Nothing but MCP messages goes to stdout; logs go to stderr.

mod after;
pub mod answers;
pub mod apps;
pub mod batch;
pub mod connect;
mod control;
mod download;
pub mod extension;
pub mod fence;
pub mod find_cli;
pub mod folder;
pub mod icon;
pub mod install;
pub mod link;
mod page;
mod parts;
mod prompts;
mod refresh;
mod timing;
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
/// which belong to Claude; the console host makes that window rdm's own, with
/// rustdm's icon on the taskbar. Elsewhere there is no window to open.
fn dashboard_opener(endpoint: IpcEndpoint) -> tools::Opener {
    Arc::new(move || open_dashboard(&install::this_rdm()?, &endpoint))
}

/// Open `rdm`'s dashboard in a window of its own: a console on Windows, the
/// user's terminal elsewhere. Also used by the browser host.
pub fn open_dashboard(rdm: &std::path::Path, endpoint: &IpcEndpoint) -> std::io::Result<()> {
    // Tests and test builds open no windows unless asked to: one left open
    // would be brought forward in place of a new one.
    if cfg!(feature = "testing") && std::env::var_os("RUSTDM_OPEN_DASHBOARD").is_none() {
        return Ok(());
    }
    #[cfg(unix)]
    return crate::terminal::open_dashboard(rdm, &endpoint.to_string());
    #[cfg(windows)]
    return open_console_dashboard(rdm, endpoint);
}

#[cfg(windows)]
fn open_console_dashboard(rdm: &std::path::Path, endpoint: &IpcEndpoint) -> std::io::Result<()> {
    crate::console::keep_std_handles_to_self();
    let host = crate::console::this_host_exe();
    std::process::Command::new("cmd")
        .args(dashboard_args(&host, rdm, &endpoint.to_string()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// `cmd`'s arguments that start the dashboard: `rdm` inside the console
/// `host`, started in `rdm`'s folder.
#[cfg_attr(not(windows), allow(dead_code))]
fn dashboard_args(
    host: &std::path::Path,
    rdm: &std::path::Path,
    endpoint: &str,
) -> Vec<std::ffi::OsString> {
    let folder = rdm.parent().unwrap_or(rdm);
    // `start` takes its first quoted argument as the window title.
    ["/C", "start", "", "/D"]
        .iter()
        .map(std::ffi::OsString::from)
        .chain([
            folder.as_os_str().to_owned(),
            host.as_os_str().to_owned(),
            rdm.as_os_str().to_owned(),
            "--endpoint".into(),
            endpoint.into(),
        ])
        .collect()
}

#[cfg(test)]
mod opener_tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::Path;

    #[test]
    fn the_dashboard_opens_through_the_console_host_in_rdms_folder() {
        let args = dashboard_args(
            Path::new(r"C:\Windows\System32\conhost.exe"),
            Path::new("/opt/rustdm/rdm.exe"),
            "pipe-name",
        );
        let want: Vec<OsString> = [
            "/C",
            "start",
            "",
            "/D",
            "/opt/rustdm",
            r"C:\Windows\System32\conhost.exe",
            "/opt/rustdm/rdm.exe",
            "--endpoint",
            "pipe-name",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(args, want);
    }
}
