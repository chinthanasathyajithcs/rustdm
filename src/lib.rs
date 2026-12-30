#![deny(clippy::print_stdout, clippy::print_stderr)]

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod browsers;
pub mod cancel;
pub mod cloud;
pub mod console;
pub mod daemon;
pub mod dirs;
pub mod disk;
pub mod engine;
pub mod error;
pub mod file_type;
pub mod find;
pub mod folder_guard;
pub mod home_network;
pub mod ipc;
pub mod limiter;
pub mod mcp;
pub mod nmhost;
pub mod pieces;
pub mod probe;
pub mod ranges;
pub mod reconnect;
pub mod request_context;
pub mod retry;
pub mod scan;
pub mod scheduler;
pub mod shortcut;
pub mod starter;
pub mod state;
pub mod template;
pub mod terminal;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tools;
pub mod tray;
pub mod tui;
pub mod units;
pub mod unpack;
pub mod update;
pub mod video;
pub mod when;
pub mod worker;
pub mod writer;
pub mod zone_mark;
