//! Whether `rdm` owns its console window, which is the case when it was opened
//! by double-clicking it or a shortcut rather than typed into a terminal. Then
//! the window closes the moment rdm exits, so a startup error would vanish
//! before it can be read; `main` waits for Enter instead.

use std::io::{self, BufRead, IsTerminal, Write};

/// Only the program that created a console is attached to it when it was
/// double-clicked; a shell that ran rdm is attached too. Zero means no console.
pub fn owns_window(processes_on_console: u32) -> bool {
    processes_on_console == 1
}

/// True when rdm was started on its own console window (Windows only). A
/// program that runs rdm may give it a console too, one without a window or
/// with a hidden one, as the Windows setup does: nobody can press Enter there.
pub fn started_on_its_own_window() -> bool {
    owns_window(processes_on_console())
        && !started_hidden()
        && io::stdin().is_terminal()
        && io::stderr().is_terminal()
}

#[cfg(windows)]
fn processes_on_console() -> u32 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut ids = [0u32; 4];
    // SAFETY: `ids` holds `ids.len()` entries; the call writes at most that many
    // and returns the total count (0 when there is no console).
    unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) }
}

/// Whether the program that started rdm asked Windows to hide its window.
#[cfg(windows)]
fn started_hidden() -> bool {
    /// Windows' `STARTUPINFOW`.
    #[repr(C)]
    struct StartupInfo {
        size: u32,
        names: [*mut u16; 3],
        place_and_size: [u32; 7],
        flags: u32,
        show_window: u16,
        reserved_size: u16,
        reserved: *mut u8,
        handles: [*mut std::ffi::c_void; 3],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStartupInfoW(info: *mut StartupInfo);
    }
    const STARTF_USESHOWWINDOW: u32 = 1;
    const SW_HIDE: u16 = 0;
    // SAFETY: every field may be zero, and the call only fills the struct,
    // which has the layout and size of Windows' own.
    let info = unsafe {
        let mut info: StartupInfo = std::mem::zeroed();
        info.size = std::mem::size_of::<StartupInfo>() as u32;
        GetStartupInfoW(&mut info);
        info
    };
    info.flags & STARTF_USESHOWWINDOW != 0 && info.show_window == SW_HIDE
}

#[cfg(not(windows))]
fn started_hidden() -> bool {
    false
}

/// Stop this program's stdin, stdout and stderr from passing to programs it
/// starts. Windows hands every inheritable handle to a child, so a dashboard
/// opened by the browser host or by `rdm mcp` would otherwise keep the
/// browser's or the AI app's pipe open for as long as it runs.
#[cfg(windows)]
pub fn keep_std_handles_to_self() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    const STD_INPUT: u32 = -10i32 as u32;
    const STD_OUTPUT: u32 = -11i32 as u32;
    const STD_ERROR: u32 = -12i32 as u32;
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for which in [STD_INPUT, STD_OUTPUT, STD_ERROR] {
        // SAFETY: GetStdHandle takes a constant and returns a handle or null /
        // INVALID_HANDLE_VALUE; SetHandleInformation fails harmlessly on those.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn keep_std_handles_to_self() {}

#[cfg(not(windows))]
fn processes_on_console() -> u32 {
    0
}

/// Windows' classic console host. The dashboard opens through it so its window
/// is rdm's own, with rustdm's icon on the taskbar; inside Windows Terminal the
/// taskbar shows the terminal's icon instead. `system_root` is `%SystemRoot%`.
pub fn host_exe(system_root: Option<&std::ffi::OsStr>) -> std::path::PathBuf {
    std::path::Path::new(system_root.unwrap_or(std::ffi::OsStr::new(r"C:\Windows")))
        .join("System32")
        .join("conhost.exe")
}

/// `host_exe` for this machine.
pub fn this_host_exe() -> std::path::PathBuf {
    host_exe(std::env::var_os("SystemRoot").as_deref())
}

/// Ask for Enter and wait for it (or for the input to end).
pub fn wait_for_enter(input: &mut impl BufRead, output: &mut impl Write) {
    let _ = write!(output, "Press Enter to close this window.");
    let _ = output.flush();
    let _ = input.read_line(&mut String::new());
}

/// `wait_for_enter` on the real console.
pub fn pause_before_closing() {
    wait_for_enter(&mut io::stdin().lock(), &mut io::stderr());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_console_host_lives_in_system32() {
        let root = std::ffi::OsStr::new(r"D:\Win");
        assert_eq!(
            host_exe(Some(root)),
            std::path::Path::new(r"D:\Win")
                .join("System32")
                .join("conhost.exe")
        );
        assert_eq!(
            host_exe(None),
            std::path::Path::new(r"C:\Windows")
                .join("System32")
                .join("conhost.exe")
        );
    }

    #[test]
    fn only_a_console_rdm_has_to_itself_is_its_own_window() {
        assert!(owns_window(1));
        assert!(!owns_window(2), "a terminal shell shares the console");
        assert!(!owns_window(0), "no console at all");
    }

    #[test]
    fn waiting_asks_for_enter_and_returns_when_it_is_pressed() {
        let mut input = io::Cursor::new(b"\n".to_vec());
        let mut output = Vec::new();
        wait_for_enter(&mut input, &mut output);
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Press Enter to close this window."
        );
        assert_eq!(input.position(), 1);
    }

    #[test]
    fn waiting_ends_when_the_input_is_closed() {
        let mut output = Vec::new();
        wait_for_enter(&mut io::Cursor::new(Vec::new()), &mut output);
        assert!(!output.is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn other_systems_never_wait() {
        assert!(!started_on_its_own_window());
    }
}
