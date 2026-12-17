//! Opening the dashboard in a terminal window on Linux and other Unix
//! desktops (N2): the user's own terminal if they named one, else the first
//! common one that is installed.

use std::ffi::OsString;
use std::path::Path;

/// Terminals tried in turn, each with what comes before the command it runs.
const TERMINALS: &[(&str, &[&str])] = &[
    ("x-terminal-emulator", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("foot", &[]),
    ("wezterm", &["start", "--"]),
    ("xterm", &["-e"]),
];

/// The program and arguments that run `rdm --endpoint <endpoint>` in a
/// terminal: `$TERMINAL` first (given `-e`), else the first of `TERMINALS`
/// that `installed` finds. `None` when there is none.
pub fn terminal_command(
    rdm: &Path,
    endpoint: &str,
    named: Option<&str>,
    installed: impl Fn(&str) -> bool,
) -> Option<(OsString, Vec<OsString>)> {
    let (program, before): (&str, &[&str]) = match named.map(str::trim).filter(|t| !t.is_empty()) {
        Some(name) => (name, &["-e"]),
        None => TERMINALS
            .iter()
            .copied()
            .find(|(name, _)| installed(name))?,
    };
    let args = before
        .iter()
        .map(OsString::from)
        .chain([
            rdm.as_os_str().to_owned(),
            "--endpoint".into(),
            endpoint.into(),
        ])
        .collect();
    Some((program.into(), args))
}

/// Whether `program` is on the PATH.
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Start the dashboard in a terminal, detached from this process.
#[cfg(unix)]
pub fn open_dashboard(rdm: &Path, endpoint: &str) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let named = std::env::var("TERMINAL").ok();
    let (program, args) =
        terminal_command(rdm, endpoint, named.as_deref(), on_path).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no terminal program found")
        })?;
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // Its own process group: it stays open when the caller (the browser
        // host, an AI app's rdm) is ended.
        .process_group(0)
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(named: Option<&str>, installed: &[&str]) -> Option<(String, Vec<String>)> {
        terminal_command(
            Path::new("/usr/bin/rdm"),
            "/run/user/1000/rustdm.sock",
            named,
            |p| installed.contains(&p),
        )
        .map(|(p, a)| {
            (
                p.to_string_lossy().into_owned(),
                a.iter().map(|s| s.to_string_lossy().into_owned()).collect(),
            )
        })
    }

    #[test]
    fn the_users_own_terminal_comes_first() {
        let (program, args) = run(Some("tilix"), &["gnome-terminal"]).unwrap();
        assert_eq!(program, "tilix");
        assert_eq!(
            args,
            [
                "-e",
                "/usr/bin/rdm",
                "--endpoint",
                "/run/user/1000/rustdm.sock"
            ]
        );
    }

    #[test]
    fn otherwise_the_first_installed_terminal_with_its_own_way_of_running_a_command() {
        let (program, args) = run(None, &["xterm", "gnome-terminal"]).unwrap();
        assert_eq!(program, "gnome-terminal");
        assert_eq!(args[0], "--");
        let (program, args) = run(Some("  "), &["kitty"]).unwrap();
        assert_eq!(program, "kitty");
        assert_eq!(args[0], "/usr/bin/rdm");
        let (_, args) = run(None, &["wezterm"]).unwrap();
        assert_eq!(&args[..2], ["start", "--"]);
    }

    #[test]
    fn no_terminal_means_none() {
        assert_eq!(run(None, &[]), None);
    }
}
