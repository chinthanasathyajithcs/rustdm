//! `.7z`, `.rar` and numbered parts, unpacked by the 7-Zip on the user's
//! computer, started hidden. rustdm never installs 7-Zip itself.

use super::{count_files, UnpackError};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};

/// Where a user who has no 7-Zip gets it.
pub const SEVEN_ZIP_FROM: &str = if cfg!(windows) {
    "https://www.7-zip.org/"
} else {
    "their system's 7zip package"
};

/// Given when no password was: 7-Zip would otherwise stop and ask for one
/// on a console no one sees. An archive without a password ignores it.
const NO_PASSWORD: &str = "rustdm-no-password";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The 7-Zip program: where its installer puts it on Windows, then `7z`,
/// `7zz` or `7za` on the PATH.
pub fn find() -> Option<PathBuf> {
    let installed = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join("7-Zip").join("7z.exe"));
    let names: &[&str] = if cfg!(windows) {
        &["7z.exe", "7zz.exe", "7za.exe"]
    } else {
        &["7z", "7zz", "7za"]
    };
    let on_path = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)));
    installed.chain(on_path).find(|p| p.is_file())
}

/// Unpack `archive` into `folder` with the 7-Zip at `exe`; returns how many
/// files are in the folder afterwards.
pub fn unpack(
    exe: &Path,
    archive: &Path,
    folder: &Path,
    password: Option<&str>,
    percent: &AtomicU8,
) -> Result<u64, UnpackError> {
    let mut command = Command::new(exe);
    command
        .arg("x")
        .arg("-y")
        .arg("-bso0") // no file list
        .arg("-bsp1") // progress on stdout
        .arg("-bse1") // errors on stdout too, read in one place
        .arg(format!("-p{}", password.unwrap_or(NO_PASSWORD)))
        .arg(format!("-o{}", folder.display()))
        .arg("--")
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|e| UnpackError::Failed(format!("couldn't start 7-Zip: {e}")))?;
    let mut said = String::new();
    if let Some(mut out) = child.stdout.take() {
        let mut buf = [0u8; 4096];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            let chunk = String::from_utf8_lossy(&buf[..n]);
            if let Some(p) = last_percent(&chunk) {
                percent.store(p, Ordering::Relaxed);
            }
            said.push_str(&chunk);
        }
    }
    let status = child
        .wait()
        .map_err(|e| UnpackError::Failed(format!("7-Zip stopped: {e}")))?;
    if status.success() {
        return Ok(count_files(folder));
    }
    Err(reason(&said))
}

/// The last "NN%" in 7-Zip's progress output.
fn last_percent(text: &str) -> Option<u8> {
    text.split(|c: char| c.is_whitespace() || c == '\u{8}')
        .filter_map(|word| word.strip_suffix('%'))
        .filter_map(|n| n.parse::<u8>().ok())
        .rfind(|n| *n <= 100)
}

/// Why 7-Zip failed, from what it said.
fn reason(said: &str) -> UnpackError {
    let lower = said.to_ascii_lowercase();
    if lower.contains("wrong password") || lower.contains("can not open encrypted archive") {
        return UnpackError::NeedsPassword;
    }
    if lower.contains("missing volume") || lower.contains("unexpected end of archive") {
        return UnpackError::MissingPart(
            "a part of the set is missing or unfinished: download every part, and rustdm unpacks it"
                .to_string(),
        );
    }
    if lower.contains("there is not enough space") || lower.contains("disk full") {
        return UnpackError::Failed("not enough free space on the disk".to_string());
    }
    let line = said
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{8}'))
        .rfind(|l| l.starts_with("ERROR") || l.contains("Error") || l.starts_with("Can not"))
        .unwrap_or("7-Zip couldn't unpack it");
    UnpackError::Failed(format!("7-Zip: {line}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_read_from_7zips_output() {
        assert_eq!(
            last_percent("  5% 3 - a.bin\u{8}\u{8}\u{8}  42% 9 - b.bin"),
            Some(42)
        );
        assert_eq!(last_percent("Extracting archive: a.7z"), None);
        assert_eq!(last_percent("100%"), Some(100));
    }

    #[test]
    fn a_password_and_missing_parts_are_told_apart() {
        assert_eq!(
            reason("ERROR: Wrong password : secret.txt"),
            UnpackError::NeedsPassword
        );
        assert_eq!(
            reason("Can not open encrypted archive. Wrong password?"),
            UnpackError::NeedsPassword
        );
        assert!(matches!(
            reason("ERROR: Missing volume : game.part3.rar"),
            UnpackError::MissingPart(t) if t.contains("part of the set is missing")
        ));
        assert!(matches!(
            reason("Open ERROR: Can not open the file as [7z] archive\nERRORS:\nIs not archive"),
            UnpackError::Failed(t) if t.starts_with("7-Zip: ")
        ));
    }

    /// Runs only where 7-Zip is installed.
    #[test]
    fn a_real_7z_round_trip_when_7zip_is_here() {
        let Some(exe) = find() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        let archive = dir.path().join("a.7z");
        let made = Command::new(&exe)
            .arg("a")
            .arg("-bso0")
            .arg("-psecret")
            .arg(&archive)
            .arg(dir.path().join("a.txt"))
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(made.success());
        let out = dir.path().join("out");
        let percent = AtomicU8::new(255);
        assert_eq!(
            unpack(&exe, &archive, &out, None, &percent),
            Err(UnpackError::NeedsPassword)
        );
        let out2 = dir.path().join("out2");
        assert_eq!(
            unpack(&exe, &archive, &out2, Some("secret"), &percent),
            Ok(1)
        );
        assert_eq!(std::fs::read(out2.join("a.txt")).unwrap(), b"hello");
    }
}
