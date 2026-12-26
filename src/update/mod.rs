//! Keeping rustdm itself up to date (phase 4b). rdmd asks GitHub once a day
//! whether a newer release is out and writes the answer to `update.json` in
//! the data folder, where the dashboard reads it. `rdm update` downloads that
//! release's setup file, checks its SHA-256, keeps this version's setup file
//! for `rdm update --undo`, and runs the setup.
//!
//! A release carries `rustdm-setup-<version>.exe` and, beside it,
//! `rustdm-setup-<version>.exe.sha256` (the hex hash, optionally followed by
//! the file name).

pub mod cli;

use crate::tools::version;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// rustdm's GitHub repository.
pub const REPO: &str = "chinthanasathyajithcs/rustdm";
/// How often rdmd asks.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
/// rdmd waits this long after starting before its first look.
pub const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);
const STATE_FILE: &str = "update.json";
const UPDATES_FOLDER: &str = "updates";
/// A release record is a few tens of KiB; a setup file some tens of MiB.
const RELEASE_CAP_BYTES: usize = 1024 * 1024;
const SETUP_CAP_BYTES: u64 = 256 * 1024 * 1024;
const SUM_CAP_BYTES: usize = 4 * 1024;
/// "What's new" is cut to this many characters.
const NOTES_CHARS: usize = 2000;

/// Where to ask: GitHub, or a stand-in server in tests.
#[derive(Debug, Clone)]
pub struct Sources {
    pub api_base: String,
    /// Setup files must come from under here.
    pub download_base: String,
    pub repo: String,
}

impl Sources {
    pub fn github() -> Self {
        Self {
            api_base: crate::tools::pins::GITHUB_API.to_string(),
            download_base: crate::tools::pins::GITHUB_DOWNLOADS.to_string(),
            repo: REPO.to_string(),
        }
    }
}

/// A newer release, and where its setup file is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// What's new, as the release says it (cut short).
    pub notes: String,
    pub setup_url: String,
    pub sum_url: String,
}

/// What rdmd last found, kept in `update.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    #[serde(default)]
    pub checked_unix: u64,
    /// A release newer than the rustdm that looked, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<Release>,
    /// The setup file of the version before the last update, for undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_setup: Option<PathBuf>,
}

impl UpdateState {
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(data_dir.join(STATE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let fresh = data_dir.join(format!("{STATE_FILE}.new"));
        std::fs::write(&fresh, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(fresh, data_dir.join(STATE_FILE))
    }

    /// The newer release, if it is still newer than `current`.
    pub fn newer_than(&self, current: &str) -> Option<&Release> {
        self.newer
            .as_ref()
            .filter(|r| is_newer(&r.version, current))
    }

    pub fn is_stale(&self, now: u64) -> bool {
        now.saturating_sub(self.checked_unix) >= CHECK_EVERY_SECS
    }
}

/// Where a version stands among the betas of its number: `beta.3` is 3, and
/// the release itself comes after them all.
const AFTER_EVERY_BETA: u64 = u64::MAX;

/// `v0.2.0`, or a test build's `v0.2.0-beta.1`, as its numbers and its place
/// among the betas. Any other ending is not a version of ours.
fn parse_version(text: &str) -> Option<(Vec<u64>, u64)> {
    let text = text.trim_start_matches('v');
    let Some((numbers, ending)) = text.split_once('-') else {
        return Some((version::parse(text)?, AFTER_EVERY_BETA));
    };
    let beta = ending.strip_prefix("beta.")?.parse().ok()?;
    Some((version::parse(numbers)?, beta))
}

/// `v0.2.0` or `0.2.0` newer than `current`. A beta is older than its release.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some((a, a_beta)), Some((b, b_beta))) => {
            version::compare(&a, &b).then(a_beta.cmp(&b_beta)).is_gt()
        }
        _ => false,
    }
}

pub fn setup_name(version: &str) -> String {
    format!("rustdm-setup-{}.exe", version.trim_start_matches('v'))
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
}

/// GET `url`, reading at most `cap` bytes; `None` when GitHub has no such
/// thing (404), as before rustdm's first release.
async fn get_capped(
    client: &reqwest::Client,
    url: &str,
    cap: usize,
) -> Result<Option<Vec<u8>>, String> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("couldn't reach GitHub: {e}"))?;
    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(format!("GitHub answered {}", response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > cap {
            return Err("GitHub's answer is far too big".to_string());
        }
    }
    Ok(Some(body))
}

/// The release tagged `tag`, or the latest one.
async fn release(
    client: &reqwest::Client,
    sources: &Sources,
    tag: Option<&str>,
) -> Result<Option<Release>, String> {
    let which = match tag {
        Some(tag) => format!("tags/{tag}"),
        None => "latest".to_string(),
    };
    let url = format!(
        "{}/repos/{}/releases/{which}",
        sources.api_base.trim_end_matches('/'),
        sources.repo
    );
    // No release yet (or none with that tag): nothing to install.
    let Some(body) = get_capped(client, &url, RELEASE_CAP_BYTES).await? else {
        return Ok(None);
    };
    let found: ApiRelease =
        serde_json::from_slice(&body).map_err(|_| "GitHub's release record is unreadable")?;
    let allowed = format!(
        "{}/{}/releases/download/",
        sources.download_base.trim_end_matches('/'),
        sources.repo
    );
    let asset = |name: &str| {
        found
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
            .filter(|url| url.starts_with(&allowed))
    };
    let setup = setup_name(&found.tag_name);
    let (Some(setup_url), Some(sum_url)) = (asset(&setup), asset(&format!("{setup}.sha256")))
    else {
        // A release without a Windows setup (or its hash) is none to install.
        return Ok(None);
    };
    Ok(Some(Release {
        version: found.tag_name.trim_start_matches('v').to_string(),
        notes: found
            .body
            .unwrap_or_default()
            .trim()
            .chars()
            .take(NOTES_CHARS)
            .collect(),
        setup_url,
        sum_url,
    }))
}

/// The latest release when it is newer than `current`.
pub async fn latest_newer(
    client: &reqwest::Client,
    sources: &Sources,
    current: &str,
) -> Result<Option<Release>, String> {
    Ok(release(client, sources, None)
        .await?
        .filter(|r| is_newer(&r.version, current)))
}

/// The release of `version` itself (for undo), if it has a setup file.
pub async fn release_of(
    client: &reqwest::Client,
    sources: &Sources,
    version: &str,
) -> Result<Option<Release>, String> {
    release(client, sources, Some(&format!("v{version}"))).await
}

/// The hash in a `.sha256` file: its first word, 64 hex characters.
fn parse_sum(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.to_ascii_lowercase();
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())).then_some(word)
}

/// Download `release`'s setup file into `folder`, checking it against its
/// published SHA-256. A file that doesn't match is deleted.
pub async fn fetch_setup(
    client: &reqwest::Client,
    release: &Release,
    folder: &Path,
) -> Result<PathBuf, String> {
    let sum_text = get_capped(client, &release.sum_url, SUM_CAP_BYTES)
        .await?
        .ok_or("the release's SHA-256 file is missing")?;
    let want = parse_sum(&String::from_utf8_lossy(&sum_text))
        .ok_or("the release's SHA-256 file isn't a SHA-256")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let path = folder.join(setup_name(&release.version));
    let mut response = client
        .get(&release.setup_url)
        .send()
        .await
        .map_err(|e| format!("couldn't download the setup file: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "the setup file answered {}",
            response.status().as_u16()
        ));
    }
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut size = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        size += chunk.len() as u64;
        if size > SETUP_CAP_BYTES {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err("the setup file is far too big".to_string());
        }
        hash.update(&chunk);
        std::io::Write::write_all(&mut file, &chunk).map_err(|e| e.to_string())?;
    }
    drop(file);
    let got: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != want {
        let _ = std::fs::remove_file(&path);
        return Err("the setup file doesn't match its SHA-256; it was deleted".to_string());
    }
    Ok(path)
}

pub fn updates_folder(data_dir: &Path) -> PathBuf {
    data_dir.join(UPDATES_FOLDER)
}

/// Start a setup file without questions; it closes rustdm, installs, and
/// starts rdmd again. Not waited for. Windows only.
pub fn run_setup(setup: &Path) -> std::io::Result<()> {
    if !cfg!(windows) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "updates install on Windows only",
        ));
    }
    std::process::Command::new(setup)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Show the newest release in the user's browser, for systems where its
/// package is installed by hand.
pub fn open_release_page() -> std::io::Result<()> {
    crate::tui::open_folder::spawn_detached("xdg-open".into(), vec![release_page().into()])
}

/// The page with the newest release's files.
pub fn release_page() -> String {
    format!("https://github.com/{REPO}/releases/latest")
}

/// Run `rdm update` (or `rdm update --undo`) in a console window of its
/// own, which waits for Enter at the end. Windows only.
pub fn open_window(undo: bool) -> std::io::Result<()> {
    if !cfg!(windows) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "updates install on Windows only",
        ));
    }
    let rdm = crate::mcp::install::this_rdm()?;
    let folder = rdm.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut command = std::process::Command::new("cmd");
    command
        .args(["/C", "start", "", "/D"])
        .arg(folder)
        .arg(crate::console::this_host_exe())
        .arg(&rdm)
        .arg("update");
    if undo {
        command.arg("--undo");
    }
    crate::console::keep_std_handles_to_self();
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// rdmd's daily look: when the last one is a day old, ask GitHub and save
/// the answer. Errors are only logged; the next look tries again.
pub async fn check_if_due(data_dir: &Path, sources: &Sources) {
    let now = crate::tools::release::now_unix();
    let mut state = UpdateState::load(data_dir);
    if !state.is_stale(now) {
        return;
    }
    let client = crate::engine::build_client();
    match latest_newer(&client, sources, crate::VERSION).await {
        Ok(newer) => {
            if let Some(r) = &newer {
                tracing::info!("rustdm {} is out", r.version);
            }
            state.newer = newer;
            state.checked_unix = now;
            if let Err(e) = state.save(data_dir) {
                tracing::warn!("couldn't save the update check: {e}");
            }
        }
        Err(e) => tracing::warn!("update check failed: {e}"),
    }
}

/// Look every hour whether the daily check is due, for as long as rdmd runs.
pub async fn keep_checking(data_dir: PathBuf, sources: Sources) {
    tokio::time::sleep(FIRST_CHECK_AFTER).await;
    loop {
        check_if_due(&data_dir, &sources).await;
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
    }

    #[test]
    fn a_beta_comes_before_its_release_and_after_the_one_before() {
        assert!(is_newer("v0.1.0", "0.1.0-beta.1"));
        assert!(is_newer("0.1.0-beta.10", "0.1.0-beta.9"));
        assert!(is_newer("0.2.0-beta.1", "0.1.0"));
        assert!(!is_newer("0.1.0-beta.1", "0.1.0"));
        assert!(!is_newer("0.1.0-beta.1", "0.1.0-beta.1"));
        assert!(!is_newer("0.0.9", "0.1.0-beta.1"));
        for odd in ["0.2.0-beta", "0.2.0-beta.x", "0.2.0-rc.1", "0.2.0-"] {
            assert!(!is_newer(odd, "0.1.0"), "{odd}");
        }
    }

    #[test]
    fn a_sum_file_gives_its_first_word_as_the_hash() {
        let hash = "A".repeat(64);
        assert_eq!(
            parse_sum(&format!("{hash}  rustdm-setup-0.2.0.exe\n")),
            Some("a".repeat(64))
        );
        assert_eq!(parse_sum("not a hash"), None);
        assert_eq!(parse_sum(""), None);
    }

    #[test]
    fn the_state_survives_a_save_and_says_when_a_check_is_due() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(UpdateState::load(dir.path()), UpdateState::default());
        let state = UpdateState {
            checked_unix: 1_000,
            newer: Some(Release {
                version: "0.2.0".into(),
                notes: "Faster".into(),
                setup_url: "u".into(),
                sum_url: "s".into(),
            }),
            previous_setup: None,
        };
        state.save(dir.path()).unwrap();
        let again = UpdateState::load(dir.path());
        assert_eq!(again, state);
        assert!(!again.is_stale(1_000 + CHECK_EVERY_SECS - 1));
        assert!(again.is_stale(1_000 + CHECK_EVERY_SECS));
        assert!(again.newer_than("0.1.0").is_some());
        assert!(again.newer_than("0.2.0").is_none(), "already that version");
    }

    #[test]
    fn the_setup_file_is_named_by_version() {
        assert_eq!(setup_name("v0.2.0"), "rustdm-setup-0.2.0.exe");
    }
}
