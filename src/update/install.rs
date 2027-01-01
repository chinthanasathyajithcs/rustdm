//! Installing a newer rustdm from the dashboard: get this system's file from
//! the release, check it against the signed list (see `signature`), and hand it
//! to the setup on Windows or to the package manager on Linux. Both ask for
//! permission where the system needs it.

use super::signature::{signed_hash, SIGNATURE_FILE, SUMS_FILE};
use super::Sources;
use crate::tools::checksum::sha256_file;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tokio::sync::{mpsc, oneshot};

/// Where a downloaded update is kept until it is installed.
const FOLDER: &str = "updates";
/// A setup file or package is some tens of MiB.
const FILE_CAP_BYTES: u64 = 256 * 1024 * 1024;
/// The checksum list and its signature are a few hundred bytes.
const LIST_CAP_BYTES: u64 = 64 * 1024;
/// Where the Linux packages put rustdm.
pub const PACKAGED_RDM: &str = "/usr/bin/rdm";
const DPKG_RECORD: &str = "/var/lib/dpkg/info/rustdm.list";
/// `pkexec` ends with this when its password window was closed.
const PKEXEC_DISMISSED: i32 = 126;
/// ... and with this when it could not ask, or wasn't given the right one.
const PKEXEC_REFUSED: i32 = 127;

/// How this copy of rustdm was installed, and so how it is updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The Windows setup.
    Setup,
    Deb,
    Rpm,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Setup, Kind::Deb, Kind::Rpm];

    /// How the running copy was installed. `None` for one that was built or
    /// copied by hand: the user gets its new version the same way.
    pub fn of_this_copy() -> Option<Self> {
        let rdm = std::env::current_exe().ok()?;
        if cfg!(windows) {
            return was_set_up(&rdm).then_some(Self::Setup);
        }
        // Linux adds " (deleted)" once the package was replaced meanwhile.
        if !rdm.to_string_lossy().starts_with(PACKAGED_RDM) {
            return None;
        }
        if Path::new(DPKG_RECORD).exists() {
            return Some(Self::Deb);
        }
        let asked = Command::new("rpm")
            .args(["--quiet", "-q", "rustdm"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        asked.is_ok_and(|s| s.success()).then_some(Self::Rpm)
    }

    /// The name of its file in the release of `version`, as
    /// `packaging/release/sign.mjs` gives it.
    pub fn file_name(self, version: &str) -> String {
        match self {
            Self::Setup => format!("rustdm-setup-{version}.exe"),
            Self::Deb => format!("rustdm_{version}_amd64.deb"),
            Self::Rpm => format!("rustdm-{version}.x86_64.rpm"),
        }
    }

    /// The program that installs `file`.
    fn installer(self, file: &Path) -> Command {
        match self {
            Self::Setup => {
                let mut setup = Command::new(file);
                setup.args([
                    "/VERYSILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    // Read by rustdm.iss: open the dashboard when it is done.
                    "/OPENRUSTDM=1",
                ]);
                setup
            }
            Self::Deb => {
                let mut apt = ask_for_password();
                // A file under /etc that the user changed stays as it is;
                // without this, dpkg would ask and nobody could answer.
                apt.args(["apt-get", "install", "-y", "-o"])
                    .args(["Dpkg::Options::=--force-confold"])
                    .arg(file);
                apt
            }
            Self::Rpm => {
                let mut dnf = ask_for_password();
                dnf.args(["dnf", "install", "-y"]).arg(file);
                dnf
            }
        }
    }

    /// What the user can do when nothing here can ask for the password.
    fn by_hand(self, file: &Path, home: Option<&Path>) -> String {
        let manager = if self == Self::Rpm { "dnf" } else { "apt" };
        let in_home = home.and_then(|home| file.strip_prefix(home).ok());
        let file = match in_home {
            Some(rest) => format!("~/{}", rest.display()),
            None => file.display().to_string(),
        };
        format!(
            "no permission was given, so nothing was changed. In a terminal, run: \
             sudo {manager} install {file}"
        )
    }
}

/// `pkexec` with the desktop's password window. Without one it would ask in
/// the terminal, in the middle of the dashboard.
fn ask_for_password() -> Command {
    let mut pkexec = Command::new("pkexec");
    pkexec.arg("--disable-internal-agent");
    pkexec
}

/// The setup leaves its uninstaller in a folder beside `rdm.exe`.
fn was_set_up(rdm: &Path) -> bool {
    rdm.parent()
        .is_some_and(|folder| folder.join("uninstall").join("unins000.exe").is_file())
}

/// Where an update stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Downloading { done: u64, total: Option<u64> },
    Installing,
    Installed,
    Failed(String),
}

/// An update under way. It can be stopped until it is being installed.
#[derive(Debug)]
pub struct Job {
    stop: oneshot::Sender<()>,
}

impl Job {
    /// False when it is being installed already.
    pub fn stop(self) -> bool {
        self.stop.send(()).is_ok()
    }
}

/// Download, check and install `version` in the background, telling `steps`
/// how it goes.
pub fn start(
    kind: Kind,
    version: String,
    sources: Sources,
    data_dir: &Path,
    steps: mpsc::Sender<Step>,
) -> Job {
    let (stop, mut stopped) = oneshot::channel();
    let folder = folder_in(data_dir);
    tokio::spawn(async move {
        let client = crate::engine::build_client();
        let file = kind.file_name(&version);
        let fetched = tokio::select! {
            fetched = fetch(&client, &sources, &version, &file, &folder, &steps) => fetched,
            _ = &mut stopped => return,
        };
        // From here on `Job::stop` says that it is too late.
        stopped.close();
        if stopped.try_recv().is_ok() {
            return;
        }
        let end = match fetched {
            Ok(checked) => {
                let _ = steps.send(Step::Installing).await;
                let installed = tokio::task::spawn_blocking(move || install(kind, checked)).await;
                installed.unwrap_or_else(|e| Err(e.to_string()))
            }
            Err(why) => Err(why),
        };
        let end = end.map_or_else(Step::Failed, |()| Step::Installed);
        let _ = steps.send(end).await;
    });
    Job { stop }
}

/// A downloaded file that matches the signed list. While this exists, Windows
/// lets no other program change or replace the file.
#[derive(Debug)]
pub struct Checked {
    path: PathBuf,
    _held: std::fs::File,
}

impl Checked {
    fn new(path: PathBuf, want: &str) -> Result<Self, String> {
        let held = hold(&path).map_err(|e| format!("couldn't open the update: {e}"))?;
        let got = sha256_file(&path).map_err(|e| format!("couldn't read the update: {e}"))?;
        if got != want {
            drop(held);
            let _ = std::fs::remove_file(&path);
            return Err("the downloaded update is damaged, so it was deleted".to_string());
        }
        Ok(Self { path, _held: held })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Open `path` so that nobody else can write, rename or delete it (Windows;
/// elsewhere the system has no such lock).
fn hold(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

fn folder_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

/// Delete the files of `version`, which is installed by now.
pub fn remove_installed(data_dir: &Path, version: &str) {
    for kind in Kind::ALL {
        let _ = std::fs::remove_file(folder_in(data_dir).join(kind.file_name(version)));
    }
}

/// Download `file` of the release of `version` into `folder`, which holds
/// nothing else afterwards, and check it.
pub async fn fetch(
    client: &reqwest::Client,
    sources: &Sources,
    version: &str,
    file: &str,
    folder: &Path,
    steps: &mpsc::Sender<Step>,
) -> Result<Checked, String> {
    let link = |name: &str| {
        let files = sources.files_base.trim_end_matches('/');
        format!(
            "{files}/{}/releases/download/v{version}/{name}",
            sources.repo
        )
    };
    let (sums, signature) = tokio::try_join!(
        small_file(client, link(SUMS_FILE)),
        small_file(client, link(SIGNATURE_FILE))
    )?;
    let want = signed_hash(&sums, &signature, &sources.keys, file)?;

    let on_disk = |e: std::io::Error| format!("couldn't save the update: {e}");
    if folder.exists() {
        std::fs::remove_dir_all(folder).map_err(on_disk)?;
    }
    std::fs::create_dir_all(folder).map_err(on_disk)?;
    let path = folder.join(file);
    if let Err(why) = save(client, link(file), &path, steps).await {
        let _ = std::fs::remove_file(&path);
        return Err(why);
    }
    tokio::task::spawn_blocking(move || Checked::new(path, &want))
        .await
        .map_err(|e| e.to_string())?
}

async fn get(client: &reqwest::Client, url: String) -> Result<reqwest::Response, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("couldn't reach GitHub: {}", e.without_url()))?;
    match response.status() {
        status if status.is_success() => Ok(response),
        reqwest::StatusCode::NOT_FOUND => Err("this version is no longer on GitHub".to_string()),
        status => Err(format!("GitHub answered {}", status.as_u16())),
    }
}

fn lost(e: reqwest::Error) -> String {
    format!("the download stopped: {}", e.without_url())
}

async fn small_file(client: &reqwest::Client, url: String) -> Result<Vec<u8>, String> {
    let mut response = get(client, url).await?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(lost)? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > LIST_CAP_BYTES {
            return Err("the release's checksum list is far too big".to_string());
        }
    }
    Ok(body)
}

async fn save(
    client: &reqwest::Client,
    url: String,
    path: &Path,
    steps: &mpsc::Sender<Step>,
) -> Result<(), String> {
    let on_disk = |e: std::io::Error| format!("couldn't save the update: {e}");
    let mut response = get(client, url).await?;
    let total = response.content_length();
    let mut out = std::fs::File::create(path).map_err(on_disk)?;
    let mut done = 0;
    while let Some(chunk) = response.chunk().await.map_err(lost)? {
        done += chunk.len() as u64;
        if done > FILE_CAP_BYTES {
            return Err("the update is far too big".to_string());
        }
        out.write_all(&chunk).map_err(on_disk)?;
        // Only for the progress bar: one is left out while the last waits.
        let _ = steps.try_send(Step::Downloading { done, total });
    }
    out.sync_all().map_err(on_disk)
}

/// Run the installer and wait for it. On Windows the setup closes this very
/// program once it starts to install, so only a failure comes back.
fn install(kind: Kind, checked: Checked) -> Result<(), String> {
    let mut installer = kind.installer(checked.path());
    installer.stdin(Stdio::null()).stdout(Stdio::null());
    if kind == Kind::Setup {
        let ended = installer
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("couldn't start the setup: {e}"))?;
        return match ended.success() {
            true => Ok(()),
            false => Err(setup_failure(ended.code())),
        };
    }
    let by_hand = || {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        kind.by_hand(checked.path(), home.as_deref())
    };
    match installer.output() {
        Ok(ended) if ended.status.success() => Ok(()),
        Ok(ended) if ended.status.code() == Some(PKEXEC_REFUSED) => Err(by_hand()),
        Ok(ended) => Err(package_failure(ended.status.code(), &ended.stderr)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(by_hand()),
        Err(e) => Err(format!("couldn't start the package manager: {e}")),
    }
}

fn setup_failure(code: Option<i32>) -> String {
    let code = code.map_or_else(|| "none".to_string(), |code| code.to_string());
    format!("the setup stopped (code {code}). If Windows asks for permission, choose Yes")
}

/// Why `pkexec` or the package manager under it failed: its last words.
fn package_failure(code: Option<i32>, printed: &[u8]) -> String {
    if code == Some(PKEXEC_DISMISSED) {
        return "without your password nothing was changed".to_string();
    }
    let printed = String::from_utf8_lossy(printed);
    let last = printed.lines().map(str::trim).rfind(|l| !l.is_empty());
    match last {
        Some(line) => format!("the package was not installed: {line}"),
        None => "the package was not installed".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(kind: Kind) -> (String, Vec<String>) {
        let command = kind.installer(Path::new("/u/file"));
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        (
            text(command.get_program()),
            command.get_args().map(text).collect(),
        )
    }

    #[test]
    fn the_setup_asks_nothing_and_opens_rustdm_again() {
        let (program, args) = arguments(Kind::Setup);
        assert_eq!(program, "/u/file");
        for needed in ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"] {
            assert!(args.contains(&needed.to_string()), "{args:?}");
        }
        let script = include_str!("../../installer/rustdm.iss");
        assert!(args.contains(&"/OPENRUSTDM=1".to_string()));
        assert!(
            script.contains("{param:OPENRUSTDM|0}"),
            "the setup reads it"
        );
    }

    #[test]
    fn a_package_is_installed_with_the_users_password() {
        for (kind, manager) in [(Kind::Deb, "apt-get"), (Kind::Rpm, "dnf")] {
            let (program, args) = arguments(kind);
            assert_eq!(program, "pkexec");
            assert_eq!(args[..3], ["--disable-internal-agent", manager, "install"]);
            assert_eq!(args.last().unwrap(), "/u/file");
        }
        let file = Path::new("/home/me/updates/a.deb");
        let by_hand = |home| Kind::Deb.by_hand(file, home);
        let home = by_hand(Some(Path::new("/home/me")));
        assert!(
            home.ends_with(": sudo apt install ~/updates/a.deb"),
            "{home}"
        );
        for other in [None, Some(Path::new("/home/you"))] {
            assert!(by_hand(other).ends_with("install /home/me/updates/a.deb"));
        }
    }

    #[test]
    fn the_release_script_gives_the_files_these_names() {
        let script = include_str!("../../packaging/release/sign.mjs");
        for kind in Kind::ALL {
            let name = kind.file_name("${version}");
            assert!(script.contains(&format!("`{name}`")), "{name}");
        }
    }

    #[test]
    fn a_failure_says_why() {
        assert!(setup_failure(Some(5)).contains("code 5"));
        assert!(setup_failure(None).contains("code none"));
        assert!(package_failure(Some(126), b"Request dismissed").contains("without your password"));
        let busy = b"Reading package lists...\nE: Could not get lock\n\n";
        assert!(package_failure(Some(100), busy).ends_with(": E: Could not get lock"));
        assert_eq!(package_failure(None, b""), "the package was not installed");
    }

    #[test]
    fn only_a_copy_with_the_setups_uninstaller_updates_itself() {
        let dir = tempfile::tempdir().unwrap();
        let rdm = dir.path().join("rdm.exe");
        assert!(!was_set_up(&rdm));
        std::fs::create_dir(dir.path().join("uninstall")).unwrap();
        std::fs::write(dir.path().join("uninstall/unins000.exe"), b"").unwrap();
        assert!(was_set_up(&rdm));
        // The test program itself was built by hand.
        assert_eq!(Kind::of_this_copy(), None);
    }

    #[test]
    fn a_file_that_does_not_match_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"another program").unwrap();
        let err = Checked::new(path.clone(), &"11".repeat(32)).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn nobody_changes_a_checked_file_before_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"rustdm").unwrap();
        let want = crate::tools::checksum::sha256_hex(b"rustdm");
        let checked = Checked::new(path.clone(), &want).unwrap();
        assert!(std::fs::write(&path, b"another program").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(std::fs::rename(&path, dir.path().join("other.exe")).is_err());
        drop(checked);
        assert!(std::fs::remove_file(&path).is_ok());
    }
}
