//! rustdm's icon in the Windows notification area, started by rdmd. It has
//! no console window of its own. `--endpoint NAME` follows a daemon on
//! another pipe (for testing).
#![cfg_attr(windows, windows_subsystem = "windows")]

use rustdm::ipc::transport::IpcEndpoint;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let endpoint = match args.as_slice() {
        [] => IpcEndpoint::default_endpoint(),
        [flag, name] if flag == "--endpoint" => IpcEndpoint::from_arg(name),
        _ => {
            eprintln!("usage: rdm-tray [--endpoint NAME]");
            return ExitCode::FAILURE;
        }
    };
    match rustdm::tray::run(endpoint) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rdm-tray: {e}");
            ExitCode::FAILURE
        }
    }
}
