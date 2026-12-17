//! The tray icon on Linux desktops: a StatusNotifierItem (ksni, over D-Bus),
//! which KDE, Xfce, Cinnamon, MATE and others show, and GNOME with its
//! AppIndicator extension. The same menu and tooltip as on Windows; a
//! download that finishes or fails shows a notification through the
//! desktop's `notify-send`, when it has one. Without a tray on the desktop
//! there is simply no icon: rdmd runs on.

use super::{apply, tooltip, Command, Note, Watcher, GONE_AFTER, POLL_EVERY};
use crate::ipc::client::DaemonClient;
use crate::ipc::transport::IpcEndpoint;
use ksni::TrayMethods;
use std::time::Instant;
use tokio::sync::mpsc;

/// The menu, top to bottom; a left click opens rustdm.
pub const MENU: [(&str, Command); 4] = [
    ("Open rustdm", Command::Open),
    ("Pause all", Command::PauseAll),
    ("Resume all", Command::ResumeAll),
    ("Quit rustdm", Command::Quit),
];

struct RustdmTray {
    tip: String,
    commands: mpsc::UnboundedSender<Command>,
}

impl ksni::Tray for RustdmTray {
    fn id(&self) -> String {
        "rustdm".to_string()
    }

    fn title(&self) -> String {
        "rustdm".to_string()
    }

    /// The packages install it in the hicolor icon theme.
    fn icon_name(&self) -> String {
        "rustdm".to_string()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.tip.clone(),
            ..ksni::ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.commands.send(Command::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        MENU.iter()
            .map(|&(label, command)| {
                ksni::menu::StandardItem {
                    label: label.to_string(),
                    activate: Box::new(move |tray: &mut Self| {
                        let _ = tray.commands.send(command);
                    }),
                    ..ksni::menu::StandardItem::default()
                }
                .into()
            })
            .collect()
    }
}

/// Run the tray until rdmd stops or the user quits.
pub fn run(endpoint: IpcEndpoint) -> Result<(), String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve(endpoint))
}

async fn serve(endpoint: IpcEndpoint) -> Result<(), String> {
    let (commands, mut asked) = mpsc::unbounded_channel();
    let tray = RustdmTray {
        tip: "rustdm".to_string(),
        commands,
    };
    let handle = tray
        .spawn()
        .await
        .map_err(|e| format!("no tray icon on this desktop: {e}"))?;
    let mut watcher = Watcher::default();
    let mut gone_since: Option<Instant> = None;
    let mut every = tokio::time::interval(POLL_EVERY);
    loop {
        tokio::select! {
            Some(command) = asked.recv() => match command {
                Command::Open => open_dashboard(&endpoint),
                Command::Quit => {
                    if let Ok(mut client) = DaemonClient::connect(&endpoint).await {
                        let _ = client.shutdown().await;
                    }
                    handle.shutdown().await;
                    return Ok(());
                }
                other => {
                    if let Ok(mut client) = DaemonClient::connect(&endpoint).await {
                        apply(&mut client, other).await;
                    }
                }
            },
            _ = every.tick() => {
                let list = async { DaemonClient::connect(&endpoint).await.ok()?.list().await.ok() }.await;
                match list {
                    Some(list) => {
                        gone_since = None;
                        for note in watcher.look(&list) {
                            notify(&note);
                        }
                        let tip = tooltip(&list);
                        handle.update(move |tray: &mut RustdmTray| tray.tip = tip).await;
                    }
                    None => {
                        let since = *gone_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= GONE_AFTER {
                            handle.shutdown().await;
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}

/// Open the dashboard in a terminal (one already open stays as it is).
fn open_dashboard(endpoint: &IpcEndpoint) {
    let rdm = crate::mcp::install::this_rdm();
    if let Err(e) = rdm.and_then(|rdm| crate::mcp::open_dashboard(&rdm, endpoint)) {
        tracing::warn!("tray could not open the dashboard: {e}");
    }
}

/// Show `note` with the desktop's `notify-send`, if it has one.
fn notify(note: &Note) {
    let mut command = std::process::Command::new("notify-send");
    command.args(notify_args(note));
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Err(e) = command.spawn() {
        tracing::debug!("no notification: {e}");
    }
}

/// `notify-send`'s arguments for `note`.
pub fn notify_args(note: &Note) -> Vec<String> {
    let mut args = vec!["--app-name=rustdm".to_string(), "--icon=rustdm".to_string()];
    if note.failed {
        args.push("--urgency=critical".to_string());
    }
    // "--" so a title starting with "-" is not read as an option.
    args.extend(["--".to_string(), note.title.clone(), note.text.clone()]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_matches_windows() {
        let labels: Vec<&str> = MENU.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            ["Open rustdm", "Pause all", "Resume all", "Quit rustdm"]
        );
    }

    #[test]
    fn a_failure_is_urgent_and_a_title_never_reads_as_an_option() {
        let note = Note {
            title: "-rf.zip failed".to_string(),
            text: "link expired".to_string(),
            failed: true,
        };
        assert_eq!(
            notify_args(&note),
            [
                "--app-name=rustdm",
                "--icon=rustdm",
                "--urgency=critical",
                "--",
                "-rf.zip failed",
                "link expired"
            ]
        );
        let done = Note {
            failed: false,
            ..note
        };
        assert!(!notify_args(&done).contains(&"--urgency=critical".to_string()));
    }
}
