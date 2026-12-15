//! One dashboard at a time. A dashboard holds a named lock for as long as it
//! runs; one started while another holds it brings that one forward instead.
//! The lock is per user session and per daemon endpoint, so a test daemon on
//! its own endpoint can have its own dashboard. Off Windows each terminal is
//! free to run its own dashboard.

use crate::ipc::transport::IpcEndpoint;

/// Longest endpoint part kept in the lock's name (Windows allows 260 chars).
const MAX_NAME_PART: usize = 200;

/// The lock's name for the daemon at `endpoint`: letters, digits, `-`, `_`
/// and `.` are kept, anything else (such as a pipe path's backslashes, which
/// a lock name may not hold) becomes `_`.
pub fn lock_name(endpoint: &str) -> String {
    let part: String = endpoint
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_NAME_PART)
        .collect();
    format!("Local\\rustdm-dashboard-{part}")
}

/// What starting a dashboard found.
pub enum Claim {
    /// No other dashboard: keep the guard while this one runs.
    First(Guard),
    /// Another dashboard for the same daemon is open.
    AlreadyOpen,
}

/// Take the lock for the daemon at `endpoint`.
pub fn claim(endpoint: &IpcEndpoint) -> Claim {
    platform::claim(&lock_name(&endpoint.to_string()))
}

pub use platform::Guard;

#[cfg(windows)]
mod platform {
    use super::Claim;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attributes: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;

    /// Holds the lock until dropped (or the process ends). The handle is kept
    /// as a number so the dashboard's future stays `Send`.
    pub struct Guard(isize);

    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: the handle came from CreateMutexW and is closed once.
                unsafe { CloseHandle(self.0 as *mut c_void) };
            }
        }
    }

    pub fn claim(name: &str) -> Claim {
        let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: the name ends in a zero; no security attributes.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        // SAFETY: plain call, right after CreateMutexW.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if existed {
            if !handle.is_null() {
                // SAFETY: a handle to the other dashboard's lock, not kept.
                unsafe { CloseHandle(handle) };
            }
            return Claim::AlreadyOpen;
        }
        // A failed call (null) never stops a dashboard from opening.
        Claim::First(Guard(handle as isize))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::Claim;

    /// Nothing to hold off Windows.
    pub struct Guard;

    pub fn claim(_name: &str) -> Claim {
        Claim::First(Guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_name_keeps_only_safe_characters() {
        assert_eq!(
            lock_name(r"\\.\pipe\rustdm-user.1"),
            r"Local\rustdm-dashboard-__._pipe_rustdm-user.1"
        );
        assert_eq!(
            lock_name("/run/user/1000/rustdm.sock"),
            r"Local\rustdm-dashboard-_run_user_1000_rustdm.sock"
        );
    }

    #[test]
    fn a_long_endpoint_gives_a_name_windows_accepts() {
        let name = lock_name(&"x".repeat(1000));
        assert!(name.len() <= 260, "{} characters", name.len());
    }

    #[test]
    fn different_endpoints_get_different_locks() {
        assert_ne!(lock_name("pipe-a"), lock_name("pipe-b"));
    }

    #[cfg(windows)]
    fn endpoint(tag: &str) -> IpcEndpoint {
        IpcEndpoint::NamedPipe(format!(
            r"\\.\pipe\rustdm-single-test-{tag}-{}",
            std::process::id()
        ))
    }

    #[test]
    #[cfg(windows)]
    fn a_second_dashboard_finds_the_first_until_it_closes() {
        let here = endpoint("second");
        let first = claim(&here);
        assert!(matches!(first, Claim::First(_)));
        assert!(matches!(claim(&here), Claim::AlreadyOpen));
        assert!(
            matches!(claim(&endpoint("other")), Claim::First(_)),
            "another endpoint has its own lock"
        );
        drop(first);
        assert!(matches!(claim(&here), Claim::First(_)), "free once closed");
    }

    #[test]
    #[cfg(not(windows))]
    fn off_windows_every_dashboard_may_open() {
        let here = IpcEndpoint::UnixSocket("/tmp/rustdm-single-test.sock".into());
        let _first = claim(&here);
        assert!(matches!(claim(&here), Claim::First(_)));
    }
}
