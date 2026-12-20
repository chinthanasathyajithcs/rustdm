//! Which browser started this program as the extension's host. Chrome and Edge
//! can run the same extension, so its ID does not say; the program that
//! started us does.

use super::Browser;

/// How far up to look: a browser may start the host through a shell.
const MAX_STEPS: usize = 4;

/// One running program: its ID, the ID of the one that started it, its name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Program {
    id: u32,
    parent: u32,
    name: String,
}

/// The browser among the programs that led to `id`, nearest first.
fn browser_above(programs: &[Program], id: u32) -> Option<Browser> {
    let starter_of = |id: u32| {
        let parent = programs.iter().find(|p| p.id == id)?.parent;
        programs.iter().find(|p| p.id == parent)
    };
    std::iter::successors(starter_of(id), |p| starter_of(p.id))
        .take(MAX_STEPS)
        .find_map(|p| Browser::of_program(&p.name))
}

/// This program and those above it.
#[cfg(target_os = "linux")]
fn running() -> Vec<Program> {
    /// A name in parentheses can hold spaces, so the fields are counted
    /// after the last one: the state, then the parent.
    fn parent_of(id: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
        let (_, after) = stat.rsplit_once(')')?;
        after.split_whitespace().nth(1)?.parse().ok()
    }
    let parents = std::iter::successors(Some(std::process::id()), |id| parent_of(*id));
    parents
        .take(MAX_STEPS + 1)
        .take_while(|id| *id != 0)
        .map(|id| Program {
            id,
            parent: parent_of(id).unwrap_or(0),
            name: std::fs::read_link(format!("/proc/{id}/exe"))
                .map(|exe| exe.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
        .collect()
}

/// Every program running now.
#[cfg(windows)]
fn running() -> Vec<Program> {
    windows::running()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn running() -> Vec<Program> {
    Vec::new()
}

/// A snapshot of the running programs, by raw calls into kernel32.
#[cfg(windows)]
mod windows {
    use super::Program;
    use std::ffi::c_void;

    const TH32CS_SNAPPROCESS: u32 = 2;
    const MAX_PATH: usize = 260;

    /// `PROCESSENTRY32W`.
    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        id: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        file: [u16; MAX_PATH],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut Entry) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn program(entry: &Entry) -> Program {
        let end = entry.file.iter().position(|&u| u == 0);
        Program {
            id: entry.id,
            parent: entry.parent,
            name: String::from_utf16_lossy(&entry.file[..end.unwrap_or(MAX_PATH)]),
        }
    }

    pub(super) fn running() -> Vec<Program> {
        let mut found = Vec::new();
        let mut entry = Entry {
            size: std::mem::size_of::<Entry>() as u32,
            usage: 0,
            id: 0,
            heap: 0,
            module: 0,
            threads: 0,
            parent: 0,
            priority: 0,
            flags: 0,
            file: [0; MAX_PATH],
        };
        // SAFETY: `entry` has the layout and the size field the calls expect
        // and outlives them; the snapshot is closed once, after its last use.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            // INVALID_HANDLE_VALUE is -1.
            if snapshot as isize == -1 {
                return found;
            }
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                found.push(program(&entry));
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        found
    }
}

/// The browser that started this program, if one did.
pub fn started_by() -> Option<Browser> {
    browser_above(&running(), std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(id: u32, parent: u32, name: &str) -> Program {
        Program {
            id,
            parent,
            name: name.to_string(),
        }
    }

    #[test]
    fn the_browser_is_found_directly_or_behind_a_shell() {
        let programs = [
            program(1, 0, "explorer.exe"),
            program(2, 1, "msedge.exe"),
            program(3, 2, "cmd.exe"),
            program(4, 3, "rdm.exe"),
            program(5, 2, "rdm.exe"),
            program(6, 1, "chrome.exe"),
        ];
        assert_eq!(browser_above(&programs, 4), Some(Browser::Edge));
        assert_eq!(browser_above(&programs, 5), Some(Browser::Edge));
    }

    #[test]
    fn a_program_no_browser_started_has_none() {
        let programs = [
            program(1, 0, "explorer.exe"),
            program(2, 1, "chrome.exe"),
            program(3, 1, "cmd.exe"),
            program(4, 3, "rdm.exe"),
        ];
        assert_eq!(browser_above(&programs, 4), None);
        assert_eq!(
            browser_above(&programs, 2),
            None,
            "itself is not its starter"
        );
        assert_eq!(browser_above(&programs, 99), None);
    }

    #[test]
    fn a_loop_of_reused_ids_ends() {
        let programs = [program(1, 2, "a.exe"), program(2, 1, "b.exe")];
        assert_eq!(browser_above(&programs, 1), None);
    }

    #[test]
    fn this_test_was_started_by_a_known_program_that_is_no_browser() {
        let programs = running();
        let own = std::process::id();
        let parent = programs.iter().find(|p| p.id == own).map(|p| p.parent);
        assert!(programs.iter().any(|p| Some(p.id) == parent), "{parent:?}");
        assert_eq!(started_by(), None);
    }
}
