//! Opening the folder that holds a download, in the system's file manager.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The program and arguments that show `path` in the file manager: selecting
/// the file where the platform can and it exists, else opening its folder.
pub fn open_command(path: &Path, file_exists: bool) -> (OsString, Vec<OsString>) {
    let folder = path.parent().unwrap_or(path).as_os_str().to_os_string();
    if cfg!(windows) {
        if file_exists {
            // Explorer takes the path after "/select," as the next argument too.
            ("explorer".into(), vec!["/select,".into(), path.into()])
        } else {
            ("explorer".into(), vec![folder])
        }
    } else if cfg!(target_os = "macos") {
        if file_exists {
            ("open".into(), vec!["-R".into(), path.into()])
        } else {
            ("open".into(), vec![folder])
        }
    } else {
        ("xdg-open".into(), vec![folder])
    }
}

/// Show `path` in the file manager without waiting for it.
pub fn open_folder(path: &Path) -> io::Result<()> {
    let shown = path_to_show(path);
    let (command, args) = open_command(&shown, shown.is_file());
    spawn_detached(command, args)
}

/// Show a web page in the user's browser without waiting for it.
pub fn open_web_page(page: &str) -> io::Result<()> {
    spawn_detached(page_opener().into(), vec![page.into()])
}

/// The program that hands a web address to the user's browser.
fn page_opener() -> &'static str {
    if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// `path` if its folder exists. Otherwise the first folder on the way to it
/// that is missing, so the one above that (which exists) is opened: a queued
/// download's folder is only made when it starts, and Explorer opens Documents
/// for a folder that doesn't exist.
fn path_to_show(path: &Path) -> PathBuf {
    let mut shown = path;
    while let Some(parent) = shown.parent() {
        if parent.as_os_str().is_empty() || parent.is_dir() {
            break;
        }
        shown = parent;
    }
    shown.to_path_buf()
}

/// Start `command` with no terminal input or output. A thread reaps it when it
/// exits, so it never lingers as a zombie. Errors name the command.
pub(crate) fn spawn_detached(command: OsString, args: Vec<OsString>) -> io::Result<()> {
    let mut program = Command::new(&command);
    program
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A group of its own: closing the dashboard's terminal must not close a
    // browser or file manager it opened.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut program, 0);
    let mut child = program.spawn().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("{} failed: {e}", command.to_string_lossy()),
        )
    })?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    #[cfg(windows)]
    fn open_command_selects_an_existing_file() {
        let path = Path::new(r"C:\Downloads\a file.iso");
        let (command, args) = open_command(path, true);
        assert_eq!(command, "explorer");
        assert_eq!(strings(&args), vec!["/select,", r"C:\Downloads\a file.iso"]);
    }

    #[test]
    #[cfg(windows)]
    fn open_command_opens_the_folder_when_the_file_is_gone() {
        let (command, args) = open_command(Path::new(r"C:\Downloads\a.iso"), false);
        assert_eq!(command, "explorer");
        assert_eq!(strings(&args), vec![r"C:\Downloads"]);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn open_command_selects_an_existing_file() {
        let (command, args) = open_command(Path::new("/Users/me/a.iso"), true);
        assert_eq!(command, "open");
        assert_eq!(strings(&args), vec!["-R", "/Users/me/a.iso"]);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn open_command_opens_the_folder_when_the_file_is_gone() {
        let (command, args) = open_command(Path::new("/Users/me/a.iso"), false);
        assert_eq!(command, "open");
        assert_eq!(strings(&args), vec!["/Users/me"]);
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn open_command_selects_an_existing_file() {
        // xdg-open cannot select a file, so it opens the folder holding it.
        let (command, args) = open_command(Path::new("/home/me/Downloads/a.iso"), true);
        assert_eq!(command, "xdg-open");
        assert_eq!(strings(&args), vec!["/home/me/Downloads"]);
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn open_command_opens_the_folder_when_the_file_is_gone() {
        let (command, args) = open_command(Path::new("/home/me/Downloads/a.iso"), false);
        assert_eq!(command, "xdg-open");
        assert_eq!(strings(&args), vec!["/home/me/Downloads"]);
    }

    #[test]
    fn the_path_shown_is_the_nearest_folder_that_exists() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.iso");
        assert_eq!(path_to_show(&file), file, "its folder exists");

        let deep = dir.path().join("new").join("deeper").join("a.iso");
        assert_eq!(
            path_to_show(&deep),
            dir.path().join("new"),
            "the first missing folder, so its parent (which exists) is opened"
        );
    }

    #[test]
    fn a_command_that_cannot_start_names_itself_in_the_error() {
        let err = spawn_detached("rustdm-no-such-program".into(), Vec::new()).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("rustdm-no-such-program failed: "),
            "{err}"
        );
    }
}
