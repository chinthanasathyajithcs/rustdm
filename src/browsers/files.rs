//! A fingerprint of the extension's files, so the extension that comes with
//! rustdm notices an update: the browser keeps running the old files until the
//! extension reloads.

use crate::tools::checksum::sha256_hex;
use std::io;
use std::path::{Path, PathBuf};

/// Characters of the hash that are sent; only equality matters.
const FINGERPRINT_CHARS: usize = 16;

/// Every file under `folder`, as paths from it, in a fixed order.
fn files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Changes when a file under `folder` is added, removed, renamed or changed.
pub fn fingerprint(folder: &Path) -> io::Result<String> {
    let mut lines = String::new();
    for file in files_in(folder)? {
        let name = file.strip_prefix(folder).unwrap_or(&file);
        let hash = sha256_hex(&std::fs::read(&file)?);
        lines.push_str(&format!("{} {hash}\n", name.display()));
    }
    let mut whole = sha256_hex(lines.as_bytes());
    whole.truncate(FINGERPRINT_CHARS);
    Ok(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_change_to_the_files_changes_the_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        std::fs::create_dir(dir.path().join("lib")).unwrap();
        write("manifest.json", "{}");
        write("lib/a.js", "1");
        let first = fingerprint(dir.path()).unwrap();
        assert_eq!(first.len(), FINGERPRINT_CHARS);
        assert_eq!(fingerprint(dir.path()).unwrap(), first, "it is steady");

        write("lib/a.js", "2");
        let changed = fingerprint(dir.path()).unwrap();
        assert_ne!(changed, first);
        std::fs::rename(dir.path().join("lib/a.js"), dir.path().join("lib/b.js")).unwrap();
        let renamed = fingerprint(dir.path()).unwrap();
        assert_ne!(renamed, changed);
        write("new.js", "");
        assert_ne!(fingerprint(dir.path()).unwrap(), renamed);
    }

    #[test]
    fn a_folder_that_is_gone_has_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(fingerprint(&dir.path().join("gone")).is_err());
    }
}
