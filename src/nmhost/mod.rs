//! Native messaging host: relays the browser extension's messages to `rdmd`.

pub mod entry;
pub mod frame;
pub mod install;
pub mod message;
pub mod origin;
mod panel;
#[cfg(windows)]
pub(crate) mod registry;
pub mod relay;
