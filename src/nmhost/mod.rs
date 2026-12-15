//! Native messaging host: relays the browser extension's messages to `rdmd`.

pub mod entry;
pub mod frame;
pub mod install;
pub mod message;
pub mod origin;
#[cfg(windows)]
mod registry;
pub mod relay;
