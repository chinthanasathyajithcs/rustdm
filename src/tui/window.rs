//! The dashboard's own window: its size, place and maximized state, kept in
//! `dashboard.json` and put back on the next start. Only a window of the
//! classic console host (how the shortcuts open rdm) is touched; a terminal
//! such as Windows Terminal keeps its own sizes, so nothing is done there.

use serde::{Deserialize, Serialize};

/// Smaller than this is no place worth keeping (a window caught mid-drag).
const MIN_WIDTH: i32 = 200;
const MIN_HEIGHT: i32 = 120;

/// Where the window sits when not maximized, in screen pixels, and whether it
/// is maximized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub maximized: bool,
}

impl WindowPlace {
    /// Big enough to be a real window size.
    pub fn usable(&self) -> bool {
        self.width >= MIN_WIDTH && self.height >= MIN_HEIGHT
    }
}

/// Watches the window between looks: a place is saved once a move or resize
/// has settled (two looks in a row agree) and differs from the saved one.
#[derive(Debug, Default)]
pub struct Watch {
    saved: Option<WindowPlace>,
    last_seen: Option<WindowPlace>,
}

impl Watch {
    pub fn new(saved: Option<WindowPlace>) -> Self {
        Self {
            saved,
            last_seen: None,
        }
    }

    /// One look at the window (`None`: it could not be read). Returns the
    /// place to save, if any.
    pub fn look(&mut self, now: Option<WindowPlace>) -> Option<WindowPlace> {
        let previous = std::mem::replace(&mut self.last_seen, now);
        let now = now?;
        if previous != Some(now) || self.saved == Some(now) || !now.usable() {
            return None;
        }
        self.saved = Some(now);
        Some(now)
    }
}

/// The dashboard's own console window, when it has one.
pub use platform::{
    bring_to_front, let_others_forward, own_window, raise_open_dashboard, OwnWindow,
};

#[cfg(windows)]
mod platform {
    use super::WindowPlace;
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct WindowPlacement {
        length: u32,
        flags: u32,
        show_cmd: u32,
        min_position: Point,
        max_position: Point,
        normal_position: Rect,
    }

    const SW_SHOWNORMAL: u32 = 1;
    const SW_SHOWMINIMIZED: u32 = 2;
    const SW_SHOWMAXIMIZED: u32 = 3;
    const WPF_RESTORETOMAXIMIZED: u32 = 2;
    const MONITOR_DEFAULTTONULL: u32 = 0;
    /// The class of a classic console host window (not Windows Terminal's
    /// hidden stand-in, which is "PseudoConsoleWindow").
    const CONSOLE_CLASS: &str = "ConsoleWindowClass";

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> Hwnd;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetClassNameW(window: Hwnd, name: *mut u16, max: i32) -> i32;
        fn IsWindowVisible(window: Hwnd) -> i32;
        fn GetWindowPlacement(window: Hwnd, placement: *mut WindowPlacement) -> i32;
        fn SetWindowPlacement(window: Hwnd, placement: *const WindowPlacement) -> i32;
        fn MonitorFromRect(rect: *const Rect, flags: u32) -> *mut c_void;
        fn IsIconic(window: Hwnd) -> i32;
        fn ShowWindow(window: Hwnd, command: i32) -> i32;
        fn SetForegroundWindow(window: Hwnd) -> i32;
        fn AllowSetForegroundWindow(process: u32) -> i32;
        fn SetWindowPos(
            window: Hwnd,
            after: isize,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
        fn FlashWindowEx(info: *const FlashInfo) -> i32;
        fn FindWindowW(class: *const u16, title: *const u16) -> Hwnd;
    }

    const SW_RESTORE: i32 = 9;
    const HWND_TOPMOST: isize = -1;
    const HWND_NOTOPMOST: isize = -2;
    /// SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE: only the order changes.
    const ORDER_ONLY: u32 = 0x1 | 0x2 | 0x10;
    const ASFW_ANY: u32 = u32::MAX;
    /// FLASHW_ALL | FLASHW_TIMERNOFG: caption and taskbar, until it comes forward.
    const FLASH_UNTIL_FRONT: u32 = 3 | 12;

    /// FLASHWINFO.
    #[repr(C)]
    struct FlashInfo {
        size: u32,
        window: Hwnd,
        flags: u32,
        count: u32,
        timeout: u32,
    }

    /// Let another program bring its window forward, when this one may: the
    /// program the browser just started may, the dashboard behind it may not.
    pub fn let_others_forward() {
        // SAFETY: takes a plain number. A refusal changes nothing.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }

    /// Bring rdm's console window forward (restored if minimized).
    pub fn bring_to_front() {
        // SAFETY: no arguments; returns null when there is no console window.
        let window = unsafe { GetConsoleWindow() };
        if !window.is_null() {
            raise(window);
        }
    }

    /// Bring an open dashboard's window forward, found by its title in a
    /// classic console window. False when there is none.
    pub fn raise_open_dashboard() -> bool {
        let class = wide(CONSOLE_CLASS);
        let title = wide(crate::tui::WINDOW_TITLE);
        // SAFETY: both strings end in a zero.
        let window = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
        if window.is_null() {
            return false;
        }
        raise(window);
        true
    }

    /// Restore `window` if minimized and make it the foreground window.
    /// Windows refuses that to a program in the background; the window then
    /// goes above the others without taking the keyboard, and its taskbar
    /// button flashes.
    fn raise(window: Hwnd) {
        // SAFETY: `window` is a live window handle for each call, and `info`
        // is a complete FLASHWINFO with its size set.
        unsafe {
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            if SetForegroundWindow(window) == 0 {
                for after in [HWND_TOPMOST, HWND_NOTOPMOST] {
                    SetWindowPos(window, after, 0, 0, 0, 0, ORDER_ONLY);
                }
                let info = FlashInfo {
                    size: std::mem::size_of::<FlashInfo>() as u32,
                    window,
                    flags: FLASH_UNTIL_FRONT,
                    count: 0,
                    timeout: 0,
                };
                FlashWindowEx(&info);
            }
        }
    }

    /// `text` as a zero-ended UTF-16 string.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A classic console window rdm is drawn in. The handle is kept as a
    /// number so the dashboard's future stays `Send`.
    pub struct OwnWindow(isize);

    /// rdm's console window, if it is a visible classic console host window.
    pub fn own_window() -> Option<OwnWindow> {
        // SAFETY: no arguments; returns null when there is no console window.
        let window = unsafe { GetConsoleWindow() };
        if window.is_null() {
            return None;
        }
        let mut name = [0u16; 64];
        // SAFETY: `window` is a live window handle and `name` holds `name.len()`
        // wide characters; the call writes at most that many.
        let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
        let class = String::from_utf16_lossy(&name[..length.max(0) as usize]);
        // SAFETY: `window` is a live window handle.
        let visible = unsafe { IsWindowVisible(window) } != 0;
        (class == CONSOLE_CLASS && visible).then_some(OwnWindow(window as isize))
    }

    impl OwnWindow {
        fn handle(&self) -> Hwnd {
            self.0 as Hwnd
        }

        fn placement(&self) -> Option<WindowPlacement> {
            let mut placement = WindowPlacement {
                length: std::mem::size_of::<WindowPlacement>() as u32,
                ..WindowPlacement::default()
            };
            // SAFETY: `self.handle()` is a live window handle and `placement` is a
            // WINDOWPLACEMENT with its length set, as the call requires.
            let ok = unsafe { GetWindowPlacement(self.handle(), &mut placement) } != 0;
            ok.then_some(placement)
        }

        /// The window's place now.
        pub fn place(&self) -> Option<WindowPlace> {
            let placement = self.placement()?;
            let rect = placement.normal_position;
            let maximized = placement.show_cmd == SW_SHOWMAXIMIZED
                || (placement.show_cmd == SW_SHOWMINIMIZED
                    && placement.flags & WPF_RESTORETOMAXIMIZED != 0);
            Some(WindowPlace {
                left: rect.left,
                top: rect.top,
                width: rect.right - rect.left,
                height: rect.bottom - rect.top,
                maximized,
            })
        }

        /// Put the window at `place`; false when that place is on no screen
        /// now (a monitor was unplugged) or Windows refused.
        pub fn put(&self, place: WindowPlace) -> bool {
            let Some(mut placement) = self.placement() else {
                return false;
            };
            let rect = Rect {
                left: place.left,
                top: place.top,
                right: place.left + place.width,
                bottom: place.top + place.height,
            };
            // SAFETY: `rect` is a valid RECT; the call only reads it.
            if unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_null() {
                return false;
            }
            placement.normal_position = rect;
            placement.flags = 0;
            placement.show_cmd = if place.maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            };
            // SAFETY: `self.handle()` is a live window handle and `placement` a
            // complete WINDOWPLACEMENT read from it a moment ago.
            unsafe { SetWindowPlacement(self.handle(), &placement) != 0 }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::WindowPlace;

    /// No console windows to manage off Windows.
    pub struct OwnWindow;

    pub fn own_window() -> Option<OwnWindow> {
        None
    }

    /// No window to bring forward off Windows.
    pub fn bring_to_front() {}

    /// Nothing to allow off Windows.
    pub fn let_others_forward() {}

    /// No dashboard windows to find off Windows.
    pub fn raise_open_dashboard() -> bool {
        false
    }

    impl OwnWindow {
        pub fn place(&self) -> Option<WindowPlace> {
            None
        }

        pub fn put(&self, _place: WindowPlace) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(left: i32, width: i32) -> WindowPlace {
        WindowPlace {
            left,
            top: 40,
            width,
            height: 700,
            maximized: false,
        }
    }

    #[test]
    fn a_place_is_saved_once_it_settles() {
        let mut watch = Watch::new(None);
        assert_eq!(
            watch.look(Some(at(10, 1200))),
            None,
            "the first look only notes it"
        );
        assert_eq!(watch.look(Some(at(10, 1200))), Some(at(10, 1200)));
        assert_eq!(watch.look(Some(at(10, 1200))), None, "saved once");
    }

    #[test]
    fn a_window_still_moving_is_not_saved() {
        let mut watch = Watch::new(None);
        for left in [10, 30, 60, 90] {
            assert_eq!(watch.look(Some(at(left, 1200))), None);
        }
        assert_eq!(watch.look(Some(at(90, 1200))), Some(at(90, 1200)));
    }

    #[test]
    fn the_saved_place_is_not_saved_again() {
        let mut watch = Watch::new(Some(at(10, 1200)));
        assert_eq!(watch.look(Some(at(10, 1200))), None);
        assert_eq!(watch.look(Some(at(10, 1200))), None);
    }

    #[test]
    fn maximizing_counts_as_a_change() {
        let maximized = WindowPlace {
            maximized: true,
            ..at(10, 1200)
        };
        let mut watch = Watch::new(Some(at(10, 1200)));
        watch.look(Some(maximized));
        assert_eq!(watch.look(Some(maximized)), Some(maximized));
    }

    #[test]
    fn a_tiny_or_unreadable_window_is_never_saved() {
        let mut watch = Watch::new(None);
        watch.look(Some(at(10, 40)));
        assert_eq!(watch.look(Some(at(10, 40))), None);
        watch.look(None);
        assert_eq!(watch.look(None), None);
        assert_eq!(
            watch.look(Some(at(10, 1200))),
            None,
            "an unreadable look breaks the run"
        );
    }

    #[test]
    fn off_windows_there_is_no_own_window() {
        if cfg!(not(windows)) {
            assert!(own_window().is_none());
        }
    }
}
