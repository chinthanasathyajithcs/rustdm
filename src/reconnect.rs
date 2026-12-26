//! `rdm reconnect`, which the Windows setup runs: rustdm may have moved to
//! another folder, so what was connected to it is pointed at this copy.
//! Nothing is connected that wasn't; that is for the user to choose in rustdm.

use crate::mcp::apps;
use crate::mcp::install::{self, AiApp, ClaudeCli, PlaceState, Places};
use crate::nmhost::install as browser_host;
use std::path::Path;

pub fn reconnect(places: &Places, cli: &dyn ClaudeCli, exe: &Path) -> Vec<String> {
    let mut lines = vec![reconnect_browsers(exe)];
    let reports = install::status(places, exe);
    for app in AiApp::ALL {
        let moved =
            |r: &install::PlaceReport| r.app == app && matches!(r.state, PlaceState::Stale { .. });
        if !reports.iter().any(moved) {
            continue;
        }
        lines.extend(match app {
            // Its extension is replaced in Claude Desktop, with the user
            // there: the dashboard says so when it opens.
            AiApp::Desktop => vec!["Claude Desktop: update rustdm in Settings.".to_string()],
            AiApp::Code => install::install_code(places, cli, exe),
            _ => apps::install(places, app, exe),
        });
    }
    lines
}

fn reconnect_browsers(exe: &Path) -> String {
    let connected = match browser_host::status() {
        Ok(entries) => entries.iter().any(|e| e.registered),
        Err(e) => return format!("Browsers: could not be read ({e})."),
    };
    if !connected {
        return "Browsers: none connected.".to_string();
    }
    match browser_host::install(exe) {
        Ok(_) => "Browsers: connected to this rdm.".to_string(),
        Err(e) => format!("Browsers: could not be connected ({e})."),
    }
}
