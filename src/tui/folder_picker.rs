//! The system's own "pick a folder" window, for the Browse button (N5). On
//! Windows it is the Explorer-style folder picker, over the dashboard's
//! window; elsewhere zenity or kdialog, when one is installed. It blocks
//! until the user picks or cancels, so the caller runs it on its own thread.

use std::path::{Path, PathBuf};

/// What the Browse button shows when no picker can be opened.
pub const NO_PICKER: &str = "No folder picker is installed (zenity or kdialog); type the folder";

/// Let the user pick a folder, starting in `start` (or the nearest folder
/// above it that exists). `None` when they cancel.
pub fn pick_folder(start: &Path, title: &str) -> Result<Option<PathBuf>, String> {
    platform::pick(&nearest_existing(start), title)
}

/// `start`, or the first folder above it that exists: a download's folder is
/// only made when it starts.
fn nearest_existing(start: &Path) -> PathBuf {
    start
        .ancestors()
        .find(|p| p.is_dir())
        .unwrap_or(start)
        .to_path_buf()
}

#[cfg(windows)]
mod platform {
    //! IFileOpenDialog with FOS_PICKFOLDERS, through COM by hand: rustdm
    //! calls Windows directly rather than through a bindings crate.

    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    type HResult = i32;
    type Raw = *mut c_void;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    const CLSID_FILE_OPEN_DIALOG: Guid = Guid(
        0xDC1C_5A9C,
        0xE88A,
        0x4DDE,
        [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
    );
    const IID_FILE_OPEN_DIALOG: Guid = Guid(
        0xD57C_7288,
        0xD4AD,
        0x4768,
        [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
    );
    const IID_SHELL_ITEM: Guid = Guid(
        0x4382_6D1E,
        0xE718,
        0x42EE,
        [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
    );
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const FOS_PICKFOLDERS: u32 = 0x20;
    const FOS_FORCEFILESYSTEM: u32 = 0x40;
    const FOS_PATHMUSTEXIST: u32 = 0x800;
    const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
    /// HRESULT_FROM_WIN32(ERROR_CANCELLED): the user closed the picker.
    const CANCELLED: HResult = 0x8007_04C7_u32 as i32;
    /// CoInitializeEx: this thread already has COM in another mode.
    const CHANGED_MODE: HResult = 0x8001_0106_u32 as i32;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: Raw, coinit: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            clsid: *const Guid,
            outer: Raw,
            context: u32,
            iid: *const Guid,
            out: *mut Raw,
        ) -> HResult;
        fn CoTaskMemFree(memory: Raw);
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHCreateItemFromParsingName(
            path: *const u16,
            bind: Raw,
            iid: *const Guid,
            out: *mut Raw,
        ) -> HResult;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> Raw;
    }

    /// IFileOpenDialog's methods in vtable order, up to the last one used;
    /// the ones not called are kept as plain slots.
    #[repr(C)]
    struct DialogVtbl {
        _query_interface: usize,
        _add_ref: usize,
        _release: usize,
        show: unsafe extern "system" fn(Raw, Raw) -> HResult,
        _set_file_types: usize,
        _set_file_type_index: usize,
        _get_file_type_index: usize,
        _advise: usize,
        _unadvise: usize,
        set_options: unsafe extern "system" fn(Raw, u32) -> HResult,
        get_options: unsafe extern "system" fn(Raw, *mut u32) -> HResult,
        _set_default_folder: usize,
        set_folder: unsafe extern "system" fn(Raw, Raw) -> HResult,
        _get_folder: usize,
        _get_current_selection: usize,
        _set_file_name: usize,
        _get_file_name: usize,
        set_title: unsafe extern "system" fn(Raw, *const u16) -> HResult,
        _set_ok_button_label: usize,
        _set_file_name_label: usize,
        get_result: unsafe extern "system" fn(Raw, *mut Raw) -> HResult,
    }

    /// IShellItem's methods in vtable order, up to GetDisplayName.
    #[repr(C)]
    struct ItemVtbl {
        _query_interface: usize,
        _add_ref: usize,
        _release: usize,
        _bind_to_handler: usize,
        _get_parent: usize,
        get_display_name: unsafe extern "system" fn(Raw, u32, *mut *mut u16) -> HResult,
    }

    /// A COM object with vtable `V`, released when dropped.
    struct Com<V> {
        raw: Raw,
        _vtbl: std::marker::PhantomData<V>,
    }

    impl<V> Com<V> {
        fn new(raw: Raw) -> Option<Self> {
            (!raw.is_null()).then_some(Self {
                raw,
                _vtbl: std::marker::PhantomData,
            })
        }

        /// The object's vtable: its first field points to it.
        fn vtbl(&self) -> &V {
            // SAFETY: `raw` is a live COM object whose interface is `V`.
            unsafe { &**(self.raw as *const *const V) }
        }
    }

    impl<V> Drop for Com<V> {
        fn drop(&mut self) {
            // SAFETY: every COM vtable starts with IUnknown, Release third.
            unsafe {
                let unknown = &**(self.raw as *const *const [usize; 3]);
                let release: unsafe extern "system" fn(Raw) -> u32 =
                    std::mem::transmute(unknown[2]);
                release(self.raw);
            }
        }
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn check(what: &str, result: HResult) -> Result<(), String> {
        match result {
            0.. => Ok(()),
            failed => Err(format!("{what} failed (0x{:08X})", failed as u32)),
        }
    }

    pub fn pick(start: &Path, title: &str) -> Result<Option<PathBuf>, String> {
        // SAFETY: COM is set up and torn down on this thread around the calls.
        let started = unsafe {
            CoInitializeEx(
                std::ptr::null_mut(),
                COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
            )
        };
        if started < 0 && started != CHANGED_MODE {
            return Err(format!("COM did not start (0x{:08X})", started as u32));
        }
        let picked = show(start, title);
        if started >= 0 {
            // SAFETY: matches the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
        picked
    }

    fn show(start: &Path, title: &str) -> Result<Option<PathBuf>, String> {
        let mut raw: Raw = std::ptr::null_mut();
        // SAFETY: standard COM creation; `raw` receives an IFileOpenDialog.
        check("Opening the folder picker", unsafe {
            CoCreateInstance(
                &CLSID_FILE_OPEN_DIALOG,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_FILE_OPEN_DIALOG,
                &mut raw,
            )
        })?;
        let dialog: Com<DialogVtbl> = Com::new(raw).ok_or("the folder picker did not open")?;
        let v = dialog.vtbl();
        let mut options = 0;
        // SAFETY: calls on the live dialog with valid pointers.
        unsafe {
            check(
                "Reading the picker's options",
                (v.get_options)(dialog.raw, &mut options),
            )?;
            let wanted = options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            check(
                "Setting the picker's options",
                (v.set_options)(dialog.raw, wanted),
            )?;
            let title = wide(std::ffi::OsStr::new(title));
            (v.set_title)(dialog.raw, title.as_ptr());
            let start = wide(start.as_os_str());
            let mut folder: Raw = std::ptr::null_mut();
            let found = SHCreateItemFromParsingName(
                start.as_ptr(),
                std::ptr::null_mut(),
                &IID_SHELL_ITEM,
                &mut folder,
            );
            if found >= 0 {
                if let Some(folder) = Com::<ItemVtbl>::new(folder) {
                    (v.set_folder)(dialog.raw, folder.raw);
                }
            }
        }
        // SAFETY: the dashboard's console window owns the picker, so it
        // stays in front of it; a null owner is allowed too.
        let shown = unsafe { (v.show)(dialog.raw, GetConsoleWindow()) };
        if shown == CANCELLED {
            return Ok(None);
        }
        check("The folder picker", shown)?;
        let mut item: Raw = std::ptr::null_mut();
        // SAFETY: the dialog was confirmed, so it holds a result.
        check("Reading the picked folder", unsafe {
            (v.get_result)(dialog.raw, &mut item)
        })?;
        let item: Com<ItemVtbl> = Com::new(item).ok_or("no folder was picked")?;
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: GetDisplayName gives a CoTaskMem string we free below.
        check("Reading the picked folder", unsafe {
            (item.vtbl().get_display_name)(item.raw, SIGDN_FILESYSPATH, &mut text)
        })?;
        if text.is_null() {
            return Ok(None);
        }
        // SAFETY: `text` is a NUL-terminated wide string from the shell.
        let path = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let path = OsString::from_wide(std::slice::from_raw_parts(text, len));
            CoTaskMemFree(text.cast());
            path
        };
        Ok(Some(PathBuf::from(path)))
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// zenity, then kdialog: each prints the folder and exits 0, or exits 1
    /// when the user cancels.
    pub fn pick(start: &Path, title: &str) -> Result<Option<PathBuf>, String> {
        let start_in = format!("{}/", start.display());
        let tries: [(&str, Vec<String>); 2] = [
            (
                "zenity",
                vec![
                    "--file-selection".into(),
                    "--directory".into(),
                    format!("--title={title}"),
                    format!("--filename={start_in}"),
                ],
            ),
            (
                "kdialog",
                vec![
                    "--title".into(),
                    title.into(),
                    "--getexistingdirectory".into(),
                    start_in.clone(),
                ],
            ),
        ];
        for (program, args) in tries {
            match Command::new(program).args(&args).output() {
                Ok(out) if out.status.success() => {
                    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
                }
                Ok(out) if out.status.code() == Some(1) => return Ok(None),
                Ok(out) => {
                    return Err(format!(
                        "{program} failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                }
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{program} didn't start: {e}")),
            }
        }
        Err(super::NO_PICKER.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_not_made_yet_starts_from_the_one_above() {
        let dir = tempfile::tempdir().unwrap();
        let later = dir.path().join("Software/new");
        assert_eq!(nearest_existing(&later), dir.path());
        assert_eq!(nearest_existing(dir.path()), dir.path());
    }
}
