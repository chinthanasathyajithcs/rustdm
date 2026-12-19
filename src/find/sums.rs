//! SHA-256 files a page links to beside its downloads (`SHA256SUMS`,
//! `tool.zip.sha256`): the few that matter for the suggested files are read,
//! and each file gets its published hash, so rustdm checks it when it
//! finishes. A wrong hash would call a good download broken, so a file gets
//! one only when there is no doubt it is its own.

use super::links::PageLink;
use super::FoundFile;
use crate::tools::checksum::{normalize_hash, parse_sums};
use std::time::Duration;
use url::Url;

/// A checksum file is tiny; anything bigger is not one.
pub(super) const SUMS_CAP_BYTES: usize = 64 * 1024;
/// Most checksum files read for one page.
const MAX_LISTS: usize = 5;
/// The files are found without them, so they are not waited for long.
const LIST_TIMEOUT: Duration = Duration::from_secs(8);
/// Endings of a checksum file for one file or one version.
const HASH_ENDINGS: &[&str] = &[".sha256", ".sha256sum", ".sha256.txt"];
/// A signature of a checksum file holds no hashes.
const SIGNATURES: &[&str] = &[".gpg", ".asc", ".sig", ".minisig"];

/// A checksum file the project publishes beside its files.
pub(super) fn is_sums_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let is_signature = SIGNATURES.iter().any(|ending| lower.ends_with(ending));
    !is_signature
        && (HASH_ENDINGS.iter().any(|ending| lower.ends_with(ending)) || is_list_for_all(&lower))
}

/// `SHA256SUMS`, `checksums.txt`: one list for every file of a folder.
fn is_list_for_all(lower: &str) -> bool {
    ["sha256sums", "sha2-256sums", "checksums"]
        .iter()
        .any(|word| lower.contains(word))
}

/// The hashes a checksum file gives, by file name. A `<file>.sha256` that
/// holds only the hash is for `<file>`.
pub(super) fn hashes_in(sums_name: &str, text: &str) -> Vec<(String, String)> {
    let lines = parse_sums(text);
    if !lines.is_empty() {
        return lines.into_iter().map(|l| (l.name, l.sha256)).collect();
    }
    let for_file = HASH_ENDINGS
        .iter()
        .find_map(|ext| sums_name.strip_suffix(ext));
    let hash = text.split_whitespace().next().and_then(normalize_hash);
    match (for_file, hash) {
        (Some(file), Some(hash)) => vec![(file.to_string(), hash)],
        _ => Vec::new(),
    }
}

/// The checksum files among a page's links.
pub(super) fn lists_among(links: &[PageLink]) -> Vec<Url> {
    links
        .iter()
        .filter(|link| last_part(&link.url).is_some_and(|name| is_sums_file(&name)))
        .map(|link| link.url.clone())
        .collect()
}

/// Give the files of `page` the hashes its checksum files publish for them.
pub(super) async fn attach(
    client: &reqwest::Client,
    page: &Url,
    lists: Vec<Url>,
    files: &mut [FoundFile],
) {
    let mut reads = tokio::task::JoinSet::new();
    for list in worth_reading(page, lists, files) {
        let client = client.clone();
        reads.spawn(async move {
            let text = tokio::time::timeout(LIST_TIMEOUT, read(&client, &list)).await;
            (list, text.ok().flatten())
        });
    }
    let mut published: Vec<(Url, Vec<(String, String)>)> = Vec::new();
    while let Some(Ok((list, text))) = reads.join_next().await {
        let name = last_part(&list).unwrap_or_default();
        published.extend(text.map(|text| (list, hashes_in(&name, &text))));
    }
    let hashes: Vec<Option<String>> = (0..files.len())
        .map(|i| hash_for(files, i, &published))
        .collect();
    for (file, hash) in files.iter_mut().zip(hashes) {
        file.sha256 = file.sha256.take().or(hash);
    }
}

/// How a checksum file relates to the suggested files, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// Named after one of them.
    ItsOwn,
    /// Named after its version: `tool-4.2.23.sha256`.
    ItsVersion,
    /// A list for every file of a folder.
    ForAll,
}

/// The checksum files to read: on the site of the page or of a file, and
/// about a suggested file.
fn worth_reading(page: &Url, lists: Vec<Url>, files: &[FoundFile]) -> Vec<Url> {
    let suggested: Vec<String> = files
        .iter()
        .filter(|f| f.suggested)
        .map(|f| f.name.to_ascii_lowercase())
        .collect();
    let same_site = |list: &Url| {
        let host = list.host_str().unwrap_or_default();
        Some(host) == page.host_str() || files.iter().any(|f| f.host == host)
    };
    let mut fitting: Vec<(Fit, Url)> = lists
        .into_iter()
        .filter(same_site)
        .filter_map(|list| Some((fit_of(&last_part(&list)?, &suggested)?, list)))
        .collect();
    fitting.sort_by_key(|(fit, _)| *fit);
    fitting
        .into_iter()
        .take(MAX_LISTS)
        .map(|(_, list)| list)
        .collect()
}

fn fit_of(list: &str, suggested: &[String]) -> Option<Fit> {
    let lower = list.to_ascii_lowercase();
    let stem = HASH_ENDINGS.iter().find_map(|e| lower.strip_suffix(e));
    let named_after = |stem: &str, file: &String| {
        // `tool-4.2` is not the version of `tool-4.23.zip` or `tool-4.2.1.zip`.
        file.strip_prefix(stem).is_some_and(|rest| {
            let mut next = rest.chars();
            match next.next() {
                Some('.') => !next.next().is_some_and(|c| c.is_ascii_digit()),
                Some(c) => !c.is_ascii_alphanumeric(),
                None => true,
            }
        })
    };
    match stem {
        Some(stem) if suggested.iter().any(|file| file == stem) => Some(Fit::ItsOwn),
        Some(stem) if !stem.is_empty() && suggested.iter().any(|f| named_after(stem, f)) => {
            Some(Fit::ItsVersion)
        }
        _ => is_list_for_all(&lower).then_some(Fit::ForAll),
    }
}

/// The hash `published` gives file `i`: from a list in its own folder, or
/// from any list when no other file has its name. None when lists disagree.
fn hash_for(
    files: &[FoundFile],
    i: usize,
    published: &[(Url, Vec<(String, String)>)],
) -> Option<String> {
    let file = &files[i];
    let folder = folder_of(&Url::parse(&file.url).ok()?);
    let only_one = files.iter().filter(|f| f.name == file.name).count() == 1;
    let mut hashes: Vec<&String> = published
        .iter()
        .filter(|(list, _)| only_one || folder_of(list) == folder)
        .flat_map(|(_, lines)| lines)
        .filter(|(name, _)| *name == file.name)
        .map(|(_, hash)| hash)
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    match hashes.as_slice() {
        [hash] => Some((*hash).clone()),
        _ => None,
    }
}

/// The link without its last part.
fn folder_of(url: &Url) -> String {
    let path = url.path();
    let end = path.rfind('/').unwrap_or_default();
    format!("{}{}", url.authority(), &path[..end])
}

/// The last part of the link's path, decoded.
fn last_part(url: &Url) -> Option<String> {
    let part = url.path_segments()?.next_back()?;
    let name = percent_encoding::percent_decode_str(part).decode_utf8_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}

/// A checksum file's text; None when it can't be read or is too big.
async fn read(client: &reqwest::Client, list: &Url) -> Option<String> {
    let answer = client.get(list.clone()).send().await.ok()?;
    let mut answer = answer.error_for_status().ok()?;
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.ok()? {
        body.extend_from_slice(&chunk);
        if body.len() > SUMS_CAP_BYTES {
            return None;
        }
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!is_sums_file("SHA256SUMS.gpg"));
        assert!(!is_sums_file("tool.exe"));
    }

    #[test]
    fn a_list_fits_the_file_and_the_version_it_is_named_after() {
        let suggested = ["blender-4.2.23-windows-x64.msi".to_string()];
        let fit = |list: &str| fit_of(list, &suggested);
        assert_eq!(
            fit("blender-4.2.23-windows-x64.msi.sha256"),
            Some(Fit::ItsOwn)
        );
        assert_eq!(fit("Blender-4.2.23.sha256"), Some(Fit::ItsVersion));
        assert_eq!(fit("SHA256SUMS"), Some(Fit::ForAll));
        for other in ["blender-4.2.2.sha256", "blender-4.2.sha256", "krita.sha256"] {
            assert_eq!(fit(other), None, "{other}");
        }
    }
}
