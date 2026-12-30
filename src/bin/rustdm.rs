//! `rustdm.exe`: opens the rustdm dashboard in a window of its own. The
//! Windows shortcuts point here; see `rustdm::starter`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    if let Err(why) = rustdm::starter::open() {
        rustdm::starter::show_error(&why);
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("rustdm.exe is for Windows. Here, run `rdm` to open the dashboard.");
    std::process::exit(1);
}
