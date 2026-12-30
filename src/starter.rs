//! `rustdm.exe`, what the Windows shortcuts open: a program without a window
//! that opens the dashboard and ends. It sits beside `rdm.exe`, the whole
//! rest of rustdm.
//!
//! `rdm.exe` is a console program, so Windows 11 would open it inside Windows
//! Terminal, with the terminal's icon on the taskbar. The starter runs it in
//! the classic console host instead, where the window is rustdm's own.

use std::path::{Path, PathBuf};

/// The starter's file name.
pub const STARTER_FILE: &str = "rustdm.exe";
const RDM_FILE: &str = "rdm.exe";

/// The `rdm.exe` beside this starter.
pub fn rdm_beside(starter: &Path) -> PathBuf {
    starter.with_file_name(RDM_FILE)
}

/// The starter beside this `rdm.exe`, when it is there: a copy of `rdm.exe`
/// alone works without it.
pub fn starter_beside(rdm: &Path) -> Option<PathBuf> {
    let starter = rdm.with_file_name(STARTER_FILE);
    starter.is_file().then_some(starter)
}

/// Bring the open dashboard forward, or open one.
#[cfg(windows)]
pub fn open() -> Result<(), String> {
    // Asked first: this program was just clicked, so Windows lets it hand
    // the focus on, and no second window appears for a moment.
    if crate::tui::window::raise_open_dashboard() {
        return Ok(());
    }
    let starter = std::env::current_exe().map_err(|e| e.to_string())?;
    let rdm = rdm_beside(&starter);
    if !rdm.is_file() {
        return Err(format!(
            "{} is missing. Please install rustdm again.",
            rdm.display()
        ));
    }
    let folder = starter.parent().unwrap_or(Path::new("."));
    drop_std_handles();
    std::process::Command::new(crate::console::this_host_exe())
        .arg(&rdm)
        .current_dir(folder)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("rustdm could not be opened: {e}"))
}

/// Pass no input or output on. The console host given any, even the null
/// device, serves that instead of opening a window.
#[cfg(windows)]
fn drop_std_handles() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetStdHandle(which: u32, handle: *mut std::ffi::c_void) -> i32;
    }
    const STD_INPUT: u32 = -10i32 as u32;
    const STD_OUTPUT: u32 = -11i32 as u32;
    const STD_ERROR: u32 = -12i32 as u32;
    crate::console::keep_std_handles_to_self();
    for which in [STD_INPUT, STD_OUTPUT, STD_ERROR] {
        // SAFETY: only changes which handle this process keeps for `which`.
        unsafe { SetStdHandle(which, std::ptr::null_mut()) };
    }
}

/// Say what went wrong in a small window: there is no console to print to.
#[cfg(windows)]
pub fn show_error(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            owner: *mut std::ffi::c_void,
            text: *const u16,
            title: *const u16,
            kind: u32,
        ) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let (text, title) = (wide(text), wide("rustdm"));
    // SAFETY: both strings end in a zero and outlive the call; no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_and_rdm_find_each_other_in_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        let rdm = dir.path().join("rdm.exe");
        assert_eq!(starter_beside(&rdm), None, "rdm.exe alone");
        let starter = dir.path().join(STARTER_FILE);
        std::fs::write(&starter, b"").unwrap();
        assert_eq!(starter_beside(&rdm), Some(starter.clone()));
        assert_eq!(rdm_beside(&starter), rdm);
    }
}
