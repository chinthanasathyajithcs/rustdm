//! Keeping rustdm up to date. rdmd asks GitHub once a day for a newer release
//! and writes the answer to `update.json` in the data folder; the tray shows a
//! notification and the dashboard a button. Nothing is downloaded or installed
//! before the user says so in the dashboard (see `install`).
//!
//! A release is told about once it has been out for `TELL_AFTER_SECS`, so one
//! taken back soon after is never offered. GitHub's pre-releases never are.

pub mod install;
pub mod signature;

use crate::tools::version;
use install::Kind;
use serde::{Deserialize, Serialize};
use signature::{PublicKey, SIGNATURE_FILE, SUMS_FILE};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// rustdm's GitHub repository.
pub const REPO: &str = "chinthanasathyajithcs/rustdm";
/// How often rdmd asks.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
/// How long a release has to be out before anyone is told.
pub const TELL_AFTER_SECS: u64 = 16 * 60 * 60;
/// rdmd waits this long after starting before its first look.
pub const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);
/// rdmd looks at least this often whether a check is due.
const LONGEST_WAIT_SECS: u64 = 60 * 60;
const STATE_FILE: &str = "update.json";
/// How long after a notification the tray shows it again, for someone who
/// never opens the dashboard and so never sees its message.
pub const REMIND_AFTER_SECS: u64 = 7 * 24 * 60 * 60;
/// The version the tray last showed a notification for, and when ("0.2.0
/// 1798524241"). A file of its own: rdmd writes `update.json`, the tray this.
const NOTIFIED_FILE: &str = "update-notified";
/// A release record is a few tens of KiB.
const RELEASE_CAP_BYTES: usize = 1024 * 1024;
/// "What's new" is cut to this many characters.
const NOTES_CHARS: usize = 2000;

/// Where to ask: GitHub, or a stand-in server in tests.
#[derive(Debug, Clone)]
pub struct Sources {
    pub api_base: String,
    /// Where the releases' files are.
    pub files_base: String,
    pub repo: String,
    /// The keys a release may be signed with.
    pub keys: Vec<PublicKey>,
}

impl Sources {
    pub fn github() -> Self {
        #[cfg(feature = "testing")]
        if let Some(stand_in) = Self::stand_in() {
            return stand_in;
        }
        Self {
            api_base: crate::tools::pins::GITHUB_API.to_string(),
            files_base: "https://github.com".to_string(),
            repo: REPO.to_string(),
            keys: signature::release_keys(),
        }
    }

    /// Test builds only: a server and a key from the environment, to try a
    /// whole update without a release.
    #[cfg(feature = "testing")]
    fn stand_in() -> Option<Self> {
        let server = std::env::var("RUSTDM_UPDATE_FROM").ok()?;
        let key = std::env::var("RUSTDM_UPDATE_KEY").ok()?;
        Some(Self {
            api_base: server.clone(),
            files_base: server,
            repo: REPO.to_string(),
            keys: signature::parse_key(&key).into_iter().collect(),
        })
    }
}

/// A newer release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// What's new, as the release says it (cut short).
    pub notes: String,
}

impl Release {
    /// The page with its files.
    pub fn page(&self) -> String {
        format!("https://github.com/{REPO}/releases/tag/v{}", self.version)
    }
}

/// The page with the newest release's files.
pub fn newest_page() -> String {
    format!("https://github.com/{REPO}/releases/latest")
}

/// What GitHub's newest release means for the rustdm that asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Latest {
    NothingNewer,
    /// There is a newer one, to tell about from this time on.
    NotYet {
        until: u64,
    },
    Newer(Release),
}

/// What rdmd last found, kept in `update.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    #[serde(default)]
    pub checked_unix: u64,
    /// A release newer than the rustdm that looked, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<Release>,
    /// When a release that was too young has been out long enough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_again_unix: Option<u64>,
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

    /// The last look is a day old, or a young release has come of age.
    pub fn is_due(&self, now: u64) -> bool {
        now.saturating_sub(self.checked_unix) >= CHECK_EVERY_SECS
            || self.look_again_unix.is_some_and(|at| now >= at)
    }

    /// How long rdmd may sleep before it asks `is_due` again.
    fn wait_from(&self, now: u64) -> Duration {
        let wait = self
            .look_again_unix
            .and_then(|at| at.checked_sub(now))
            .filter(|&secs| secs > 0)
            .unwrap_or(LONGEST_WAIT_SECS);
        Duration::from_secs(wait.min(LONGEST_WAIT_SECS))
    }
}

/// The newer release to show a notification for: when it is new, then once a
/// week until it is installed. It is noted down as shown. Not returned when
/// that fails, or it would come again at every look.
pub fn to_notify(data_dir: &Path, current: &str, now: u64) -> Option<Release> {
    let newer = UpdateState::load(data_dir).newer_than(current)?.clone();
    let file = data_dir.join(NOTIFIED_FILE);
    let noted = std::fs::read_to_string(&file).unwrap_or_default();
    if let Some((version, at)) = parse_notified(&noted) {
        if version == newer.version && now.saturating_sub(at) < REMIND_AFTER_SECS {
            return None;
        }
    }
    match std::fs::write(&file, format!("{} {now}", newer.version)) {
        Ok(()) => Some(newer),
        Err(e) => {
            tracing::warn!("couldn't note the update notification: {e}");
            None
        }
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

/// The version and the time in `NOTIFIED_FILE`.
fn parse_notified(text: &str) -> Option<(&str, u64)> {
    let (version, at) = text.trim().split_once(' ')?;
    Some((version, at.parse().ok()?))
}

/// Whether a release has a file for this system, and the signed list to check
/// it against.
fn is_complete(assets: &[ApiAsset], version: &str) -> bool {
    let has = |name: &str| assets.iter().any(|file| file.name == name);
    let kinds: &[Kind] = if cfg!(windows) {
        &[Kind::Setup]
    } else {
        &[Kind::Deb, Kind::Rpm]
    };
    has(SUMS_FILE) && has(SIGNATURE_FILE) && kinds.iter().any(|kind| has(&kind.file_name(version)))
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    published_at: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
}

/// GitHub's record of the newest release; `None` before there is one.
async fn newest(client: &reqwest::Client, sources: &Sources) -> Result<Option<ApiRelease>, String> {
    let url = format!(
        "{}/repos/{}/releases/latest",
        sources.api_base.trim_end_matches('/'),
        sources.repo
    );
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
        if body.len() > RELEASE_CAP_BYTES {
            return Err("GitHub's answer is far too big".to_string());
        }
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|_| "GitHub's release record is unreadable".to_string())
}

/// Ask GitHub for its newest release and compare it with `current`.
pub async fn latest(
    client: &reqwest::Client,
    sources: &Sources,
    current: &str,
    now: u64,
) -> Result<Latest, String> {
    let Some(found) = newest(client, sources).await? else {
        return Ok(Latest::NothingNewer);
    };
    let version = found.tag_name.trim_start_matches('v').to_string();
    if !is_newer(&version, current) || !is_complete(&found.assets, &version) {
        return Ok(Latest::NothingNewer);
    }
    let out_since = found
        .published_at
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|at| u64::try_from(at.as_second()).ok())
        .ok_or("GitHub's release record has an unreadable date")?;
    let until = out_since.saturating_add(TELL_AFTER_SECS);
    if now < until {
        return Ok(Latest::NotYet { until });
    }
    let notes = found.body.unwrap_or_default();
    Ok(Latest::Newer(Release {
        version,
        notes: notes.trim().chars().take(NOTES_CHARS).collect(),
    }))
}

/// rdmd's look: when a check is due, ask GitHub and save the answer. Errors
/// are only logged; the next look tries again.
pub async fn check_if_due(data_dir: &Path, sources: &Sources, now: u64) {
    if !UpdateState::load(data_dir).is_due(now) {
        return;
    }
    let client = crate::engine::build_client();
    let (newer, look_again_unix) = match latest(&client, sources, crate::VERSION, now).await {
        Ok(Latest::NothingNewer) => (None, None),
        Ok(Latest::NotYet { until }) => (None, Some(until)),
        Ok(Latest::Newer(release)) => {
            tracing::info!("rustdm {} is out", release.version);
            (Some(release), None)
        }
        Err(e) => {
            tracing::warn!("update check failed: {e}");
            return;
        }
    };
    let state = UpdateState {
        checked_unix: now,
        newer,
        look_again_unix,
    };
    if let Err(e) = state.save(data_dir) {
        tracing::warn!("couldn't save the update check: {e}");
    }
}

/// Look every hour whether a check is due, and right when a young release has
/// been out long enough, for as long as rdmd runs.
pub async fn keep_checking(data_dir: PathBuf, sources: Sources) {
    use crate::tools::release::now_unix;
    tokio::time::sleep(FIRST_CHECK_AFTER).await;
    install::remove_installed(&data_dir, crate::VERSION);
    loop {
        check_if_due(&data_dir, &sources, now_unix()).await;
        let wait = UpdateState::load(&data_dir).wait_from(now_unix());
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(version: &str) -> UpdateState {
        UpdateState {
            checked_unix: 1_000,
            newer: Some(Release {
                version: version.into(),
                notes: "Faster".into(),
            }),
            look_again_unix: None,
        }
    }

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
    fn the_state_survives_a_save_and_says_when_a_check_is_due() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(UpdateState::load(dir.path()), UpdateState::default());
        let state = found("0.2.0");
        state.save(dir.path()).unwrap();
        let again = UpdateState::load(dir.path());
        assert_eq!(again, state);
        assert!(!again.is_due(1_000 + CHECK_EVERY_SECS - 1));
        assert!(again.is_due(1_000 + CHECK_EVERY_SECS));
        assert!(again.newer_than("0.1.0").is_some());
        assert!(again.newer_than("0.2.0").is_none(), "already that version");
    }

    #[test]
    fn a_state_of_a_version_that_installed_updates_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let old = r#"{"checked_unix": 5, "previous_setup": "C:\\s.exe",
            "newer": {"version": "0.2.0", "notes": "", "setup_url": "u", "sum_url": "s"}}"#;
        std::fs::write(dir.path().join(STATE_FILE), old).unwrap();
        let state = UpdateState::load(dir.path());
        assert_eq!(state.checked_unix, 5);
        assert_eq!(state.newer.unwrap().version, "0.2.0");
    }

    #[test]
    fn rdmd_sleeps_an_hour_or_until_a_young_release_is_ready() {
        let waiting = |at| UpdateState {
            look_again_unix: Some(at),
            ..UpdateState::default()
        };
        let hour = Duration::from_secs(LONGEST_WAIT_SECS);
        assert_eq!(UpdateState::default().wait_from(1_000), hour);
        assert_eq!(waiting(1_600).wait_from(1_000), Duration::from_secs(600));
        assert_eq!(waiting(90_000).wait_from(1_000), hour);
        // Already past, as after a failed check: not again at once.
        assert_eq!(waiting(1_000).wait_from(1_000), hour);
        assert_eq!(waiting(900).wait_from(1_000), hour);
    }

    #[test]
    fn a_version_is_notified_about_when_it_is_new_and_then_once_a_week() {
        let dir = tempfile::tempdir().unwrap();
        let start = 1_000_000;
        let version = |current: &str, now: u64| {
            to_notify(dir.path(), current, now).map(|release| release.version)
        };
        assert_eq!(version("0.1.0", start), None, "nothing found yet");
        found("0.2.0").save(dir.path()).unwrap();
        assert_eq!(version("0.2.0", start), None, "already that version");
        assert_eq!(version("0.1.0", start).as_deref(), Some("0.2.0"));
        assert_eq!(version("0.1.0", start + REMIND_AFTER_SECS - 1), None);

        let week_later = start + REMIND_AFTER_SECS;
        assert_eq!(version("0.1.0", week_later).as_deref(), Some("0.2.0"));
        assert_eq!(version("0.1.0", week_later + 60), None, "reminded just now");
        let updated = week_later + REMIND_AFTER_SECS;
        assert_eq!(version("0.2.0", updated), None, "installed meanwhile");

        found("0.3.0").save(dir.path()).unwrap();
        let next = version("0.1.0", week_later + 120);
        assert_eq!(next.as_deref(), Some("0.3.0"), "a new one at once");
    }

    #[test]
    fn the_file_of_the_installed_version_is_removed_and_a_newer_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let updates = dir.path().join("updates");
        std::fs::create_dir(&updates).unwrap();
        for version in ["0.2.0", "0.3.0"] {
            std::fs::write(updates.join(Kind::Setup.file_name(version)), b"").unwrap();
        }
        install::remove_installed(dir.path(), "0.2.0");
        assert!(!updates.join("rustdm-setup-0.2.0.exe").exists());
        assert!(updates.join("rustdm-setup-0.3.0.exe").exists());
    }
}
