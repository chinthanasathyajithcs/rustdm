//! A virus scan of a finished download (N1c) with the scanner the computer
//! already has: Microsoft Defender on Windows, ClamAV elsewhere. rustdm
//! only reads the verdict; it never moves or deletes a file.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The scanner's verdict on everything it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    /// The threats' names, as the scanner gave them.
    Threats(Vec<String>),
    /// The scan didn't run or didn't finish, in words.
    Failed(String),
    /// No scanner here, and what to do about it.
    NoScanner(String),
}

/// A scanner on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scanner {
    pub name: &'static str,
    exe: PathBuf,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Defender,
    ClamAv,
}

pub const NO_DEFENDER: &str = "Microsoft Defender isn't on this computer or is turned off; scan the file with the antivirus that is in charge.";
pub const NO_CLAMAV: &str =
    "No virus scanner found: install ClamAV (the clamscan command) to scan downloads.";

/// The scanner to use, or why there is none.
pub fn find() -> Result<Scanner, String> {
    if cfg!(windows) {
        let exe = std::env::var_os("ProgramFiles")
            .map(|dir| {
                PathBuf::from(dir)
                    .join("Windows Defender")
                    .join("MpCmdRun.exe")
            })
            .filter(|p| p.is_file())
            .ok_or(NO_DEFENDER)?;
        return Ok(Scanner {
            name: "Microsoft Defender",
            exe,
            kind: Kind::Defender,
        });
    }
    let exe = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|dir| dir.join("clamscan"))
        .find(|p| p.is_file())
        .ok_or(NO_CLAMAV)?;
    Ok(Scanner {
        name: "ClamAV",
        exe,
        kind: Kind::ClamAv,
    })
}

impl Scanner {
    /// Scan each of `paths` (files or folders); threats from all of them.
    pub fn scan(&self, paths: &[&Path]) -> Verdict {
        let mut threats = Vec::new();
        for path in paths {
            match self.scan_one(path) {
                Verdict::Clean => {}
                Verdict::Threats(names) => threats.extend(names),
                other => return other,
            }
        }
        if threats.is_empty() {
            Verdict::Clean
        } else {
            Verdict::Threats(threats)
        }
    }

    fn scan_one(&self, path: &Path) -> Verdict {
        let mut command = Command::new(&self.exe);
        match self.kind {
            // -DisableRemediation: report only; the user decides what happens.
            Kind::Defender => command
                .args(["-Scan", "-ScanType", "3", "-File"])
                .arg(path)
                .arg("-DisableRemediation"),
            Kind::ClamAv => command.args(["--no-summary", "--infected", "-r"]).arg(path),
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = match command.output() {
            Ok(output) => output,
            Err(e) => return Verdict::Failed(format!("couldn't start {}: {e}", self.name)),
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        match (self.kind, output.status.code()) {
            (_, Some(0)) => Verdict::Clean,
            (Kind::Defender, Some(2)) => Verdict::Threats(defender_threats(&text)),
            (Kind::ClamAv, Some(1)) => Verdict::Threats(clamav_threats(&text)),
            (Kind::Defender, _) if defender_is_off(&text) => {
                Verdict::NoScanner(NO_DEFENDER.to_string())
            }
            (_, code) => Verdict::Failed(format!(
                "{} couldn't scan it ({}): {}",
                self.name,
                code.map_or("stopped".to_string(), |c| format!("code {c}")),
                last_line(&text)
            )),
        }
    }
}

/// "Threat                  : Virus:DOS/EICAR_Test_File" lines.
fn defender_threats(text: &str) -> Vec<String> {
    let names: Vec<String> = text
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == "Threat").then(|| value.trim().to_string())
        })
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        vec!["a threat (Defender gave no name)".to_string()]
    } else {
        names
    }
}

/// "/path/file: Eicar-Signature FOUND" lines.
fn clamav_threats(text: &str) -> Vec<String> {
    let names: Vec<String> = text
        .lines()
        .filter_map(|line| line.strip_suffix(" FOUND"))
        .filter_map(|line| {
            line.rsplit_once(": ")
                .map(|(_, name)| name.trim().to_string())
        })
        .collect();
    if names.is_empty() {
        vec!["a threat (ClamAV gave no name)".to_string()]
    } else {
        names
    }
}

/// Defender's "service not running" answers when another antivirus is in charge.
fn defender_is_off(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "0x800106ba",
        "0x80070422",
        "service is not running",
        "has been disabled",
    ]
    .iter()
    .any(|sign| lower.contains(sign))
}

fn last_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("no message")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defender_threat_names_are_read() {
        let text = "Scan starting...\nScan finished.\nScanning C:\\dl\\x.zip found 1 threats.\n\
            ----------------------------- Threat information ------------------------------\n\
            Threat                  : Virus:DOS/EICAR_Test_File\n\
            Resources               : 1 total\n    file                : C:\\dl\\x.zip";
        assert_eq!(defender_threats(text), ["Virus:DOS/EICAR_Test_File"]);
        assert_eq!(
            defender_threats("found 1 threats."),
            ["a threat (Defender gave no name)"]
        );
    }

    #[test]
    fn clamav_threat_names_are_read() {
        let text =
            "/dl/a/eicar.com: Win.Test.EICAR_HDB-1 FOUND\n/dl/a/b.zip: Eicar-Signature FOUND\n";
        assert_eq!(
            clamav_threats(text),
            ["Win.Test.EICAR_HDB-1", "Eicar-Signature"]
        );
    }

    #[test]
    fn defender_turned_off_is_told_apart_from_a_failure() {
        assert!(defender_is_off(
            "CmdTool: Failed with hr = 0x800106BA. Check C:\\..."
        ));
        assert!(!defender_is_off("CmdTool: Failed with hr = 0x80508023."));
    }
}
