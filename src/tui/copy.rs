//! Putting text on the clipboard, for a paste in the browser.

use std::io;

#[cfg(windows)]
pub fn copy_text(text: &str) -> io::Result<()> {
    windows::copy_text(text)
}

/// Through the desktop's own tool when there is one, else by asking the
/// terminal (OSC 52), which many but not all terminals do.
#[cfg(not(windows))]
pub fn copy_text(text: &str) -> io::Result<()> {
    use std::io::Write;
    const TOOLS: [(&str, &[&str]); 3] = [
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    if TOOLS.iter().any(|(tool, args)| give_to(tool, args, text)) {
        return Ok(());
    }
    let mut out = io::stdout();
    out.write_all(osc52(text).as_bytes())?;
    out.flush()
}

/// Run `tool` with `text` as its input; false when it is missing or failed.
#[cfg(not(windows))]
fn give_to(tool: &str, args: &[&str], text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let written = child
        .stdin
        .take()
        .is_some_and(|mut input| input.write_all(text.as_bytes()).is_ok());
    let ended_well = child.wait().is_ok_and(|status| status.success());
    written && ended_well
}

/// The terminal's "put this on the clipboard".
#[cfg(not(windows))]
fn osc52(text: &str) -> String {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(text);
    format!("\x1b]52;c;{data}\x07")
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::io;
    use std::time::Duration;

    /// Text as UTF-16, ending in a zero.
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 2;
    /// Another program can hold the clipboard for a moment.
    const OPEN_ATTEMPTS: u32 = 10;
    const OPEN_RETRY_DELAY: Duration = Duration::from_millis(20);

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, memory: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(memory: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(memory: *mut c_void) -> i32;
        fn GlobalFree(memory: *mut c_void) -> *mut c_void;
    }

    pub fn copy_text(text: &str) -> io::Result<()> {
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let opened = (0..OPEN_ATTEMPTS).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
            // SAFETY: a null owner ties the clipboard to this thread until it
            // is closed below.
            unsafe { OpenClipboard(std::ptr::null_mut()) != 0 }
        });
        if !opened {
            return Err(io::Error::last_os_error());
        }
        let result = put_while_open(&units);
        // SAFETY: this thread opened the clipboard above.
        unsafe { CloseClipboard() };
        result
    }

    /// Only called while this thread has the clipboard open.
    fn put_while_open(units: &[u16]) -> io::Result<()> {
        // SAFETY: the block is as large as `units` and only written while it
        // is locked. Windows owns it once SetClipboardData took it; until
        // then it is freed here.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(units));
            if memory.is_null() {
                return Err(io::Error::last_os_error());
            }
            let to = GlobalLock(memory) as *mut u16;
            if to.is_null() {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), to, units.len());
            GlobalUnlock(memory);
            if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, memory).is_null() {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_is_asked_with_the_text_in_base64() {
        assert_eq!(
            osc52("chrome://extensions"),
            "\x1b]52;c;Y2hyb21lOi8vZXh0ZW5zaW9ucw==\x07"
        );
    }

    #[test]
    fn a_tool_gets_the_text_and_a_missing_one_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("copied");
        let save = format!("cat > '{}'", out.display());
        assert!(give_to("sh", &["-c", &save], "a folder"));
        assert_eq!(std::fs::read_to_string(out).unwrap(), "a folder");
        assert!(!give_to("no-such-copy-tool", &[], "x"));
        assert!(!give_to("false", &[], "x"));
    }
}
