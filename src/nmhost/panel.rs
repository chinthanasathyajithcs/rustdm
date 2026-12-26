//! What the extension's panel asks for (N6): the browser's own downloads that
//! are not done, pausing or resuming them all, opening the dashboard, and
//! finding the files on the page in the current tab. Like the rest of the
//! host, it never sees or touches a download it did not add.

use super::message::{HostErrorKind, HostReply};
use super::relay::{failure_for, trimmed_status, RDM_EXE, SPAWN_TIMEOUT};
use crate::browsers::Browser;
use crate::find::links::SeenPage;
use crate::ipc::client::{connect_or_spawn, DaemonClient};
use crate::ipc::protocol::{
    AddedBy, DownloadStatus, DownloadSummary, FindFilesParams, NextPartsParams, PartsSummary,
};
use crate::ipc::transport::IpcEndpoint;
use serde_json::{json, Value};
use std::io;
use std::process::Child;

/// The most downloads the panel lists.
pub const MAX_LISTED: usize = 20;

/// Not done yet: running, waiting in line, paused or waiting for the user.
fn not_done(status: DownloadStatus) -> bool {
    !matches!(
        status,
        DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
    )
}

/// Whether `d` came from the browser asking. One whose browser rustdm could
/// not tell is shown only to a browser it can't tell either.
fn is_from(d: &DownloadSummary, from: Option<Browser>) -> bool {
    d.added_by == Some(AddedBy::Browser) && d.from_browser == from
}

/// The browser's downloads that are not done, newest first, as the panel shows them.
fn panel_rows(all: &[DownloadSummary], from: Option<Browser>) -> Vec<Value> {
    all.iter()
        .rev()
        .filter(|d| is_from(d, from) && not_done(d.status))
        .take(MAX_LISTED)
        .map(|d| {
            let mut row = trimmed_status(d);
            row["speed_bps"] = json!(d.speed_bps);
            row
        })
        .collect()
}

fn listed(
    id: u64,
    from: Option<Browser>,
    all: &[DownloadSummary],
    lists: &[PartsSummary],
) -> HostReply {
    HostReply::success(
        id,
        json!({ "downloads": panel_rows(all, from), "parts": parts_rows(lists) }),
    )
}

/// The parts lists for the panel: name and counts, never the folder.
fn parts_rows(lists: &[PartsSummary]) -> Vec<Value> {
    lists
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "name": l.name,
                "total": l.total,
                "caught": l.caught,
                "open": l.open,
            })
        })
        .collect()
}

/// `list`. Never starts the daemon: a closed rustdm has no downloads running.
pub async fn list(id: u64, from: Option<Browser>, endpoint: &IpcEndpoint) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    let all = match client.list().await {
        Ok(all) => all,
        Err(e) => return failure_for(id, e),
    };
    listed(id, from, &all, &parts_lists(&mut client).await)
}

/// rdmd's parts lists; none from an older rdmd that has no such lists.
async fn parts_lists(client: &mut DaemonClient) -> Vec<PartsSummary> {
    client
        .call::<Value>("parts.list", None)
        .await
        .ok()
        .and_then(|v| serde_json::from_value::<Vec<PartsSummary>>(v["lists"].clone()).ok())
        .unwrap_or_default()
}

/// `parts_next`: the next pages of a parts list to open as tabs.
pub async fn parts_next(id: u64, list: &str, want: usize, endpoint: &IpcEndpoint) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    let params = NextPartsParams {
        id: list.to_string(),
        want,
    };
    match client
        .call::<Value>("parts.next", Some(json!(params)))
        .await
    {
        Ok(v) => HostReply::success(id, json!({ "pages": v["pages"] })),
        Err(e) => failure_for(id, e),
    }
}

/// `pause_all` (`pause`) or `resume_all`: every browser download that can.
pub async fn pause_all(
    id: u64,
    from: Option<Browser>,
    endpoint: &IpcEndpoint,
    pause: bool,
) -> HostReply {
    let mut client = match DaemonClient::connect(endpoint).await {
        Ok(client) => client,
        Err(e) => return failure_for(id, e),
    };
    let all = match client.list().await {
        Ok(all) => all,
        Err(e) => return failure_for(id, e),
    };
    for d in all.iter().filter(|d| is_from(d, from)) {
        let running = matches!(
            d.status,
            DownloadStatus::Active | DownloadStatus::Queued | DownloadStatus::Retrying
        );
        let result = match (pause, running, d.status) {
            (true, true, _) => client.pause(&d.id).await.map(|_| ()),
            (false, _, DownloadStatus::Paused) => client.resume(&d.id).await.map(|_| ()),
            _ => Ok(()),
        };
        if let Err(e) = result {
            tracing::warn!("panel could not change {}: {e}", d.id);
        }
    }
    match client.list().await {
        Ok(all) => listed(id, from, &all, &parts_lists(&mut client).await),
        Err(e) => failure_for(id, e),
    }
}

/// Start the dashboard. On Windows one already open comes to the front
/// instead (it keeps itself to one window); elsewhere a terminal is only
/// opened when no dashboard is open, as each terminal may run its own.
async fn start_dashboard(endpoint: &IpcEndpoint) -> io::Result<()> {
    // Tests check the request, not a real window.
    #[cfg(feature = "testing")]
    if std::env::var_os("RUSTDM_NO_DASHBOARD").is_some() {
        return Ok(());
    }
    // Raised from here, as the browser that was just clicked started us.
    if crate::tui::window::raise_open_dashboard() {
        return Ok(());
    }
    if !cfg!(windows) {
        if let Ok(mut client) = DaemonClient::connect(endpoint).await {
            if client.ping().await.is_ok_and(|p| p.dashboards > 0) {
                return Ok(());
            }
        }
    }
    let rdm = std::env::current_exe()?.with_file_name(RDM_EXE);
    crate::mcp::open_dashboard(&rdm, endpoint)
}

/// The dashboard didn't start; the error never names a path.
fn dashboard_failed(id: u64, e: io::Error) -> HostReply {
    tracing::warn!("could not open the dashboard: {e}");
    HostReply::failure(
        Some(id),
        HostErrorKind::SpawnFailed,
        None,
        "rustdm's dashboard did not open",
    )
}

/// `open`.
pub async fn open(id: u64, endpoint: &IpcEndpoint) -> HostReply {
    match start_dashboard(endpoint).await {
        Ok(()) => HostReply::success(id, json!({})),
        Err(e) => dashboard_failed(id, e),
    }
}

/// `find_files`: rdmd keeps the page for the dashboard, which then lists its
/// files. Starts rdmd if needed: the user asked for it.
pub async fn find_files<S: Fn() -> io::Result<Option<Child>>>(
    id: u64,
    url: &str,
    seen: Option<SeenPage>,
    endpoint: &IpcEndpoint,
    spawn: &S,
) -> HostReply {
    let asked = async {
        let mut client = connect_or_spawn(endpoint, spawn, SPAWN_TIMEOUT).await?;
        let params = FindFilesParams {
            url: url.to_string(),
            ai: false,
            seen,
        };
        client
            .call::<Value>("ui.find_page", Some(json!(params)))
            .await
    }
    .await;
    if let Err(e) = asked {
        return failure_for(id, e);
    }
    match start_dashboard(endpoint).await {
        Ok(()) => HostReply::success(id, json!({})),
        Err(e) => dashboard_failed(id, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn d(id: &str, by: Option<AddedBy>, status: DownloadStatus) -> DownloadSummary {
        DownloadSummary {
            id: id.into(),
            url: format!("https://secret.example/{id}?token=abc"),
            destination: PathBuf::from("/home/me/private"),
            filename: format!("{id}.bin"),
            status,
            total_bytes: Some(100),
            downloaded_bytes: 25,
            speed_bps: 7,
            added_by: by,
            ..Default::default()
        }
    }

    #[test]
    fn the_panel_sees_parts_lists_without_their_folder() {
        let lists = [PartsSummary {
            id: "parts_1".into(),
            name: "G.part*.rar".into(),
            folder: PathBuf::from("/home/me/private/G"),
            total: 76,
            caught: 23,
            open: 3,
            downloads: vec!["dl_1".into()],
            for_ai: true,
        }];
        let rows = parts_rows(&lists);
        assert_eq!(
            rows,
            [json!({"id": "parts_1", "name": "G.part*.rar", "total": 76, "caught": 23, "open": 3})]
        );
    }

    #[test]
    fn the_panel_lists_only_the_browsers_downloads_that_are_not_done() {
        let all = [
            d("dl_1", Some(AddedBy::Browser), DownloadStatus::Active),
            d("dl_2", None, DownloadStatus::Active),
            d("dl_3", Some(AddedBy::Ai), DownloadStatus::Paused),
            d("dl_4", Some(AddedBy::Browser), DownloadStatus::Completed),
            d("dl_5", Some(AddedBy::Browser), DownloadStatus::Paused),
        ];
        let rows = panel_rows(&all, None);
        let ids: Vec<&str> = rows
            .iter()
            .map(|r| r["download_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["dl_5", "dl_1"]);
        assert_eq!(rows[1]["progress"], json!(0.25));
        assert_eq!(rows[1]["speed_bps"], json!(7));
        // No link, folder or path reaches the browser.
        let text = serde_json::to_string(&rows).unwrap();
        assert!(
            !text.contains("secret") && !text.contains("private"),
            "{text}"
        );
    }

    #[test]
    fn a_browser_sees_only_its_own_downloads() {
        let from = |id: &str, browser| DownloadSummary {
            from_browser: browser,
            ..d(id, Some(AddedBy::Browser), DownloadStatus::Active)
        };
        let all = [
            from("dl_1", Some(Browser::Chrome)),
            from("dl_2", Some(Browser::Brave)),
            from("dl_3", None),
        ];
        let seen_by = |browser| -> Vec<String> {
            let rows = panel_rows(&all, browser);
            rows.iter()
                .map(|r| r["download_id"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(seen_by(Some(Browser::Chrome)), ["dl_1"]);
        assert_eq!(seen_by(Some(Browser::Brave)), ["dl_2"]);
        assert!(seen_by(Some(Browser::Edge)).is_empty());
        assert_eq!(seen_by(None), ["dl_3"]);
    }

    #[test]
    fn the_list_is_capped() {
        let all: Vec<_> = (0..30)
            .map(|i| {
                d(
                    &format!("dl_{i}"),
                    Some(AddedBy::Browser),
                    DownloadStatus::Queued,
                )
            })
            .collect();
        assert_eq!(panel_rows(&all, None).len(), MAX_LISTED);
    }
}
