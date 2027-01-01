//! What the TUI asks for: a daemon call, or quitting.

use crate::mcp::install::AiApp;
use std::path::PathBuf;

use crate::ipc::protocol::{
    AddDownloadParams, ChooseQualityParams, QueuePosition, SetDefaultsParams, SetLimitsParams,
    ToolName,
};

/// Something the dashboard asks the daemon to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Add each of these downloads, one `download.add` per link.
    Add(Vec<AddDownloadParams>),
    /// List the files the page at this link links to; runs in the background.
    FindFiles(String),
    /// Get the pages for the browser that the page at this link gave ready
    /// to open as tabs from the extension (N1f B).
    OpenParts(String),
    /// Start a browser download that waits for its folder, there;
    /// `stop_asking` turns "Ask where to save" off for the next ones.
    Place {
        params: crate::ipc::protocol::PlaceParams,
        stop_asking: bool,
    },
    /// Open the system's folder picker, starting here; runs in the background.
    BrowseFolder(std::path::PathBuf),
    /// Pick the quality (and folder and name) of a video waiting for one.
    ChooseQuality(ChooseQualityParams),
    Pause(String),
    /// Start a download that waits for the user's OK.
    Allow(String),
    /// Start every one of these waiting downloads (one AI request's).
    AllowAll(Vec<String>),
    Resume(String),
    /// Stop a download for good; `delete_files` also removes its partial files.
    Cancel {
        id: String,
        delete_files: bool,
    },
    /// Cap one download's speed; 0 removes the cap.
    SetSpeed {
        id: String,
        max_bytes_per_sec: u64,
    },
    /// Change the daemon's limits; fields left out keep their value.
    SetLimits(SetLimitsParams),
    /// Change the defaults for new downloads; fields left out keep their value.
    SetDefaults(SetDefaultsParams),
    /// Check a helper tool for a newer version, installing it if it is missing.
    UpdateTool(ToolName),
    /// Go back to a helper tool's previous version.
    RollbackTool(ToolName),
    /// Show rustdm's download page, at this address, in the browser.
    OpenPage(String),
    /// Download and install this newer rustdm; runs in the background.
    InstallUpdate {
        kind: crate::update::install::Kind,
        version: String,
    },
    /// Stop the download of the update.
    StopUpdate,
    /// Stop rdmd, which pauses active downloads until it starts again.
    StopDaemon,
    Remove(String),
    /// Unpack this finished download into a new folder beside it.
    Unpack(String),
    /// Scan this finished download for viruses.
    Scan(String),
    /// Show this download's file, or the folder it goes in, in the file manager.
    OpenFolder(PathBuf),
    /// Move a download one place up or down the queue.
    Move(String, QueuePosition),
    /// Set Claude up to use this rdm, or remove it (done here, not by rdmd).
    Claude(AiApp, ClaudeOp),
    /// Set these AI apps up one after the other, from the welcome page.
    ConnectApps(Vec<AiApp>),
    /// Show the files that connect any AI app by hand.
    OpenConnectFiles,
    /// Open Windows Security where an app is allowed into blocked folders.
    OpenWindowsSecurity,
    /// Connecting a browser (done here, not by rdmd).
    Browser(BrowserRequest),
    Quit,
}

/// What the Connect your browser window asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserRequest {
    /// Tell this browser about rustdm and open the extension's store page in it.
    Connect(crate::browsers::Browser),
    /// Open the connect window on this browser, and connect it.
    Open(crate::browsers::Browser),
    /// The same as `Connect`, for the extension that comes with rustdm, added by hand.
    ByHand(crate::browsers::Browser),
    /// Check that this browser's extension can reach rustdm.
    Check(crate::browsers::Browser),
    /// Put `text` (the "address" or "folder", in `what`) on the clipboard.
    Copy { text: String, what: &'static str },
    /// Don't open the window by itself again.
    StopOffering,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeOp {
    /// Set up, or point an out-of-date setup at this rdm.
    SetUp,
    Remove,
}
