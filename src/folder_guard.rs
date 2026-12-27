//! Windows' "Controlled folder access". When it is on, Windows Security lets
//! only the programs it knows write in Pictures, Documents, Videos, Music and
//! the folders the user added, and turns every other program away. rustdm
//! never goes around it: it says what happened, and the user allows rustdm.

use std::io;
use std::path::Path;

/// Win32 error for a file that is not there. A folder that is not there gives
/// "path not found" (3) instead.
const ERROR_FILE_NOT_FOUND: i32 = 2;

/// Opens Windows Security on the page that allows an app.
pub const SECURITY_PAGE: &str = "windowsdefender://ransomwareprotection";

/// Whether `err`, from making a file or folder inside a folder that exists,
/// is Windows Security turning rustdm away. Windows answers "file not found"
/// then, which nothing else gives for a new file.
pub fn is_block(err: &io::Error) -> bool {
    cfg!(windows) && is_block_code(err.raw_os_error())
}

fn is_block_code(code: Option<i32>) -> bool {
    code == Some(ERROR_FILE_NOT_FOUND)
}

/// What the user is told about a blocked folder.
pub fn blocked_message(folder: &Path) -> String {
    format!(
        "Windows Security blocks rustdm from saving in {}. To allow it, open Windows Security, \
         Virus & threat protection, Ransomware protection, \"Allow an app through Controlled \
         folder access\", and add rdm.exe",
        folder.display()
    )
}

/// What the user is told when rustdm is allowed, but still runs from before
/// that: Windows lets a program in only after it is started again.
pub fn restart_message(folder: &Path) -> String {
    format!(
        "Windows Security now lets rustdm save in {}, but rustdm has to start again first: run \
         `rdm daemon stop`, and it starts by itself with the next download",
        folder.display()
    )
}

/// The hidden rdm command that `a_new_rustdm_may_write` runs.
pub const CHECK_COMMAND: &str = "can-write";

/// Whether an rdm started now may write in `folder`: true once the user has
/// allowed it, while this process, started before that, is still kept out.
pub fn a_new_rustdm_may_write(folder: &Path) -> bool {
    let Ok(rdm) = std::env::current_exe() else {
        return false;
    };
    let mut command = std::process::Command::new(rdm);
    command
        .arg(CHECK_COMMAND)
        .arg(folder)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.status() {
        Ok(status) => status.success(),
        Err(e) => {
            tracing::warn!("couldn't check the folder with a new rdm: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_answer_for_a_new_file_that_is_turned_away_is_a_block() {
        assert!(is_block_code(Some(2)));
        assert!(!is_block_code(Some(3)), "the folder is really missing");
        assert!(!is_block_code(Some(5)), "no permission: something else");
        assert!(!is_block_code(None));
    }

    #[cfg(not(windows))]
    #[test]
    fn other_systems_have_no_such_block() {
        assert!(!is_block(&io::Error::from_raw_os_error(2)));
    }

    #[test]
    fn the_message_names_the_folder_and_the_way_to_allow_rustdm() {
        let text = blocked_message(Path::new("Pictures"));
        assert!(text.contains("saving in Pictures."), "{text}");
        assert!(text.contains("Ransomware protection"), "{text}");
        assert!(text.contains("rdm.exe"), "{text}");
    }
}
