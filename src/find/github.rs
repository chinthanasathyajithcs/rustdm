//! GitHub projects (N1e): a link to a project or one of its releases gives the
//! release's files from GitHub's own list, with their sizes and the SHA-256
//! GitHub or the project publishes. A release page draws its files later in
//! the browser, so reading the page itself finds none.

use super::{names, parts, suggest, FileSet, FoundFile, FoundFiles, Skipped};
use crate::template::sanitize_component;
use crate::tools::checksum::{normalize_hash, parse_sums};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use url::Url;

/// A release list with its files is a few tens of KiB.
const RELEASE_CAP_BYTES: usize = 2 * 1024 * 1024;
/// A checksum file is tiny; anything bigger is not one.
const SUMS_CAP_BYTES: usize = 64 * 1024;
/// Most checksum files read for one release (some projects publish one per file).
const MAX_SUMS_FILES: usize = 40;
/// A tag in a path: everything but the characters a path may hold as they are.
const TAG_SAFE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');
/// The first parts of github.com paths that are not projects.
const NOT_OWNERS: &[&str] = &[
    "about",
    "apps",
    "collections",
    "customer-stories",
    "enterprise",
    "explore",
    "features",
    "login",
    "marketplace",
    "new",
    "notifications",
    "orgs",
    "pricing",
    "pulls",
    "search",
    "security",
    "settings",
    "signup",
    "site",
    "sponsors",
    "topics",
    "trending",
    "issues",
];

/// The release the files are from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// "owner/name".
    pub project: String,
    /// The tag, such as "v1.4.2".
    pub version: String,
    /// The release's title, when it has one other than the tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// "2026-12-01".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    /// Marked as a test version by the project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prerelease: bool,
    /// The newest release, rather than one the link named.
    pub latest: bool,
}

/// Which project, and which release: `None` means the newest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub owner: String,
    pub repo: String,
    pub tag: Option<String>,
}

/// The project a link on `site` (github.com) is about, if it is one.
pub fn target(link: &Url, site: &Url) -> Option<Target> {
    let host = link.host_str()?.trim_start_matches("www.");
    if host != site.host_str()?.trim_start_matches("www.") || link.port() != site.port() {
        return None;
    }
    let segments: Vec<&str> = link.path_segments()?.filter(|s| !s.is_empty()).collect();
    let (owner, repo) = match segments.as_slice() {
        [owner, repo, ..] => (*owner, repo.trim_end_matches(".git")),
        _ => return None,
    };
    if NOT_OWNERS.contains(&owner.to_ascii_lowercase().as_str()) || repo.is_empty() {
        return None;
    }
    let tag = match segments.get(2..) {
        Some(["releases", "tag", tag, ..]) => Some(decode(tag)),
        // A file link is a file: download it as it is.
        Some(["releases", "download", ..]) => return None,
        _ => None,
    };
    Some(Target {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag,
    })
}

fn decode(segment: &str) -> String {
    percent_encoding::percent_decode_str(segment)
        .decode_utf8_lossy()
        .into_owned()
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    /// "sha256:<hex>", on files uploaded since GitHub started recording it.
    #[serde(default)]
    digest: Option<String>,
}

/// Read up to `cap` bytes of `url`, as GitHub's API is read.
async fn get(client: &reqwest::Client, url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("couldn't reach GitHub: {e}"))?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err("not found".to_string());
    }
    let limited = response
        .headers()
        .get("x-ratelimit-remaining")
        .is_some_and(|v| v.as_bytes() == b"0");
    if status == 429 || (status == 403 && limited) {
        return Err("GitHub is limiting how often it is asked; try again in an hour, or open the release page in the browser".to_string());
    }
    if !(200..300).contains(&status) {
        return Err(format!("GitHub answered {status}"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > cap {
            return Err("GitHub's answer was larger than expected".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn release(client: &reqwest::Client, api: &Url, t: &Target) -> Result<ApiRelease, String> {
    let base = format!("{}repos/{}/{}/releases", with_slash(api), t.owner, t.repo);
    let read = |body: Vec<u8>| -> Result<ApiRelease, String> {
        serde_json::from_slice(&body)
            .map_err(|e| format!("GitHub's release list was unreadable: {e}"))
    };
    let tag_path = |tag: &str| percent_encoding::utf8_percent_encode(tag, TAG_SAFE).to_string();
    match &t.tag {
        Some(tag) => match get(
            client,
            &format!("{base}/tags/{}", tag_path(tag)),
            RELEASE_CAP_BYTES,
        )
        .await
        {
            Err(e) if e == "not found" => {
                Err(format!("{}/{} has no release {tag}", t.owner, t.repo))
            }
            other => read(other?),
        },
        None => match get(client, &format!("{base}/latest"), RELEASE_CAP_BYTES).await {
            // No full release yet: the newest test version, if any.
            Err(e) if e == "not found" => {
                let body = get(client, &format!("{base}?per_page=1"), RELEASE_CAP_BYTES)
                    .await
                    .map_err(|e| match e.as_str() {
                        "not found" => format!(
                            "{}/{} isn't a GitHub project rustdm can see",
                            t.owner, t.repo
                        ),
                        _ => e,
                    })?;
                let list: Vec<ApiRelease> = serde_json::from_slice(&body)
                    .map_err(|e| format!("GitHub's release list was unreadable: {e}"))?;
                list.into_iter()
                    .next()
                    .ok_or_else(|| format!("{}/{} has no releases on GitHub", t.owner, t.repo))
            }
            other => read(other?),
        },
    }
}

fn with_slash(url: &Url) -> String {
    let text = url.as_str();
    match text.ends_with('/') {
        true => text.to_string(),
        false => format!("{text}/"),
    }
}

/// A checksum file the project publishes beside its files.
fn is_sums_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".sha256")
        || lower.ends_with(".sha256sum")
        || lower.ends_with(".sha256.txt")
        || lower.contains("sha256sums")
        || lower.contains("sha2-256sums")
        || (lower.contains("checksums") && !lower.ends_with(".sig") && !lower.ends_with(".asc"))
}

/// The hashes a checksum file gives, by file name. A `<file>.sha256` that
/// holds only the hash is for `<file>`.
fn hashes_in(sums_name: &str, text: &str) -> Vec<(String, String)> {
    let lines = parse_sums(text);
    if !lines.is_empty() {
        return lines.into_iter().map(|l| (l.name, l.sha256)).collect();
    }
    let for_file = [".sha256", ".sha256sum", ".sha256.txt"]
        .iter()
        .find_map(|ext| sums_name.strip_suffix(ext));
    let hash = text.split_whitespace().next().and_then(normalize_hash);
    match (for_file, hash) {
        (Some(file), Some(hash)) => vec![(file.to_string(), hash)],
        _ => Vec::new(),
    }
}

/// Every published SHA-256 of the release: GitHub's own, then the project's files'.
async fn published_hashes(
    client: &reqwest::Client,
    assets: &[ApiAsset],
) -> HashMap<String, String> {
    let mut hashes = HashMap::new();
    let mut reads = tokio::task::JoinSet::new();
    let sums = assets
        .iter()
        .filter(|a| is_sums_file(&a.name) && a.size as usize <= SUMS_CAP_BYTES)
        .take(MAX_SUMS_FILES);
    for asset in sums {
        let (client, name, url) = (
            client.clone(),
            asset.name.clone(),
            asset.browser_download_url.clone(),
        );
        reads.spawn(async move { (get(&client, &url, SUMS_CAP_BYTES).await, name) });
    }
    while let Some(Ok((body, name))) = reads.join_next().await {
        match body {
            Ok(body) => hashes.extend(hashes_in(&name, &String::from_utf8_lossy(&body))),
            Err(e) => tracing::debug!("couldn't read {name}: {e}"),
        }
    }
    for asset in assets {
        let digest = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"));
        if let Some(hash) = digest.and_then(normalize_hash) {
            hashes.insert(asset.name.clone(), hash);
        }
    }
    hashes
}

/// The files of the release a GitHub link is about. `api` is GitHub's API
/// address; `page` the link as given.
pub async fn release_files(
    client: &reqwest::Client,
    api: &Url,
    page: &Url,
    t: &Target,
) -> Result<FoundFiles, String> {
    let found = release(client, api, t).await?;
    let hashes = published_hashes(client, &found.assets).await;
    let files: Vec<FoundFile> = found
        .assets
        .iter()
        .filter_map(|asset| {
            let url = Url::parse(&asset.browser_download_url).ok()?;
            Some(FoundFile {
                host: url.host_str().unwrap_or_default().to_string(),
                url: url.to_string(),
                name: sanitize_component(&asset.name),
                size_bytes: Some(asset.size),
                link_text: asset.name.clone(),
                mirrors: Vec::new(),
                suggested: false,
                why: None,
                sha256: hashes.get(&asset.name).cloned(),
                via: None,
            })
        })
        .collect();
    let grouped = parts::group(files, |file| file.name.as_str());
    let mut singles = grouped.singles;
    suggest::suggest(&mut singles, names::Computer::this());
    let project = format!("{}/{}", t.owner, t.repo);
    let name = found
        .name
        .filter(|n| !n.trim().is_empty() && *n != found.tag_name);
    Ok(FoundFiles {
        more_in_browser: false,
        page: page.to_string(),
        title: Some(format!("{project} {}", found.tag_name)),
        sets: grouped
            .sets
            .into_iter()
            .map(super::file_set)
            .collect::<Vec<FileSet>>(),
        files: singles,
        host_pages: Vec::new(),
        skipped: Skipped::default(),
        release: Some(Release {
            project,
            version: found.tag_name,
            name,
            published: found.published_at.map(|at| at.chars().take(10).collect()),
            prerelease: found.prerelease,
            latest: t.tag.is_none(),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Url {
        Url::parse("https://github.com/").unwrap()
    }

    fn at(link: &str) -> Option<Target> {
        target(&Url::parse(link).unwrap(), &site())
    }

    fn t(owner: &str, repo: &str, tag: Option<&str>) -> Option<Target> {
        Some(Target {
            owner: owner.into(),
            repo: repo.into(),
            tag: tag.map(str::to_string),
        })
    }

    #[test]
    fn project_and_release_links_name_the_release() {
        assert_eq!(
            at("https://github.com/BurntSushi/ripgrep"),
            t("BurntSushi", "ripgrep", None)
        );
        assert_eq!(
            at("https://www.github.com/BurntSushi/ripgrep/releases/latest"),
            t("BurntSushi", "ripgrep", None)
        );
        assert_eq!(
            at("https://github.com/BurntSushi/ripgrep/releases/tag/14.1.1"),
            t("BurntSushi", "ripgrep", Some("14.1.1"))
        );
        assert_eq!(
            at("https://github.com/a/b/releases/tag/v1.0%2Bbuild"),
            t("a", "b", Some("v1.0+build"))
        );
        assert_eq!(at("https://github.com/a/b.git"), t("a", "b", None));
    }

    #[test]
    fn other_links_are_not_projects() {
        assert_eq!(at("https://github.com/BurntSushi"), None);
        assert_eq!(at("https://github.com/settings/profile"), None);
        assert_eq!(
            at("https://github.com/a/b/releases/download/v1/x.zip"),
            None
        );
        assert_eq!(at("https://gitlab.com/a/b"), None);
    }

    #[test]
    fn checksum_files_give_hashes_by_name() {
        let hash = "a".repeat(64);
        let both = format!("{hash}  tool-linux.tar.gz\n{}  tool.exe\n", "b".repeat(64));
        assert_eq!(hashes_in("SHA256SUMS", &both).len(), 2);
        assert_eq!(
            hashes_in("tool.exe.sha256", &format!("{}\n", hash.to_uppercase())),
            vec![("tool.exe".to_string(), hash.clone())]
        );
        assert!(hashes_in("notes.txt", "hello").is_empty());
        assert!(is_sums_file("ripgrep-14.1.1-x86_64.tar.gz.sha256"));
        assert!(is_sums_file("checksums.txt"));
        assert!(!is_sums_file("checksums.txt.sig"));
        assert!(!is_sums_file("tool.exe"));
    }
}
