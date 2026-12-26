//! The "from the internet" mark (Mark of the Web) on finished downloads: the
//! `Zone.Identifier` stream Windows reads to warn before an unknown program
//! runs, as it does for files a browser saved.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The text of the mark for a file downloaded from `url`. The link is kept
/// without its user name, password, query and fragment: links often carry tokens.
pub fn zone_text(url: &str) -> String {
    let mut text = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
    if let Ok(mut link) = url::Url::parse(url) {
        let _ = link.set_username("");
        let _ = link.set_password(None);
        link.set_query(None);
        link.set_fragment(None);
        text.push_str(&format!("HostUrl={link}\r\n"));
    }
    text
}

/// Mark `path` as downloaded from `url`. Writes nothing off Windows. Fails on a
/// drive that has no streams (FAT32, exFAT, some network shares).
pub fn mark_from_internet(path: &Path, url: &str) -> std::io::Result<()> {
    if cfg!(windows) {
        std::fs::write(stream_of(path), zone_text(url))
    } else {
        Ok(())
    }
}

/// Give every file in `folder`, just unpacked from `archive`, the mark that
/// `archive` has, as Windows does when it unpacks one itself. Without a mark
/// (the user took it off) there is nothing to do.
pub fn pass_on(archive: &Path, folder: &Path) -> std::io::Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    match std::fs::read(stream_of(archive)) {
        Ok(mark) => mark_all(folder, &mark),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The path of the mark of `file`, built from the path itself, so a name that
/// is not valid Unicode is kept.
fn stream_of(file: &Path) -> PathBuf {
    let mut stream = file.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    stream.into()
}

/// Mark the files in `folder` and in the folders inside it; links are left
/// alone. One that can't be marked doesn't stop the rest: the first error is
/// returned at the end.
fn mark_all(folder: &Path, mark: &[u8]) -> std::io::Result<()> {
    let mut result = Ok(());
    for entry in std::fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()? {
        let kind = entry.file_type()?;
        let marked = if kind.is_dir() {
            mark_all(&entry.path(), mark)
        } else if kind.is_file() {
            mark_one(&entry.path(), mark)
        } else {
            Ok(())
        };
        result = result.and(marked);
    }
    result
}

/// Mark one file, keeping its date, also when it is read-only.
fn mark_one(file: &Path, mark: &[u8]) -> std::io::Result<()> {
    let about = std::fs::metadata(file)?;
    let rights = about.permissions();
    if rights.readonly() {
        let mut open = rights.clone();
        // Only until the mark is written; the file is the user's own.
        #[allow(clippy::permissions_set_readonly_false)]
        open.set_readonly(false);
        std::fs::set_permissions(file, open)?;
    }
    let written = std::fs::write(stream_of(file), mark).and_then(|()| {
        let opened = std::fs::File::options().write(true).open(file)?;
        opened.set_modified(about.modified()?)
    });
    if rights.readonly() {
        std::fs::set_permissions(file, rights)?;
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_names_zone_3_and_the_link_without_secrets() {
        assert_eq!(
            zone_text("https://user:pw@example.com/a/file.zip?token=x#y"),
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a/file.zip\r\n"
        );
    }

    #[test]
    fn a_link_that_cannot_be_read_still_gets_zone_3() {
        assert_eq!(zone_text("not a url"), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    /// Off Windows the mark is a file of its own, which is enough to see that
    /// every unpacked file gets one.
    #[test]
    fn every_unpacked_file_is_marked_and_keeps_its_date_and_rights() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("bin");
        std::fs::create_dir(&inner).unwrap();
        let (setup, notes) = (dir.path().join("setup.exe"), inner.join("notes.txt"));
        std::fs::write(&setup, b"MZ").unwrap();
        std::fs::write(&notes, b"hello").unwrap();
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let opened = std::fs::File::options().write(true).open(&notes).unwrap();
        opened.set_modified(long_ago).unwrap();
        drop(opened);
        let mut rights = std::fs::metadata(&notes).unwrap().permissions();
        rights.set_readonly(true);
        std::fs::set_permissions(&notes, rights).unwrap();

        mark_all(dir.path(), b"ZoneId=3").unwrap();

        for file in [&setup, &notes] {
            assert_eq!(std::fs::read(stream_of(file)).unwrap(), b"ZoneId=3");
        }
        let about = std::fs::metadata(&notes).unwrap();
        assert_eq!(about.modified().unwrap(), long_ago);
        assert!(about.permissions().readonly());
        assert_eq!(std::fs::read(&notes).unwrap(), b"hello");
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            // Windows doesn't delete a read-only file.
            let mut rights = about.permissions();
            rights.set_readonly(false);
            std::fs::set_permissions(&notes, rights).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn unpacked_files_get_the_mark_of_their_archive_if_it_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("tool.zip");
        std::fs::write(&archive, b"PK").unwrap();
        let folder = dir.path().join("tool");
        std::fs::create_dir(&folder).unwrap();
        let program = folder.join("tool.exe");
        std::fs::write(&program, b"MZ").unwrap();

        pass_on(&archive, &folder).unwrap();
        assert!(std::fs::read(stream_of(&program)).is_err(), "no mark yet");

        mark_from_internet(&archive, "https://example.com/tool.zip").unwrap();
        pass_on(&archive, &folder).unwrap();
        let mark = std::fs::read_to_string(stream_of(&program)).unwrap();
        assert_eq!(mark, zone_text("https://example.com/tool.zip"));
    }

    #[cfg(not(windows))]
    #[test]
    fn off_windows_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.bin");
        std::fs::write(&file, b"x").unwrap();
        mark_from_internet(&file, "https://example.com/a.bin").unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn a_marked_file_has_the_stream() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.bin");
        std::fs::write(&file, b"x").unwrap();
        mark_from_internet(&file, "https://example.com/a.bin").unwrap();
        let stream = format!("{}:Zone.Identifier", file.display());
        assert_eq!(
            std::fs::read_to_string(stream).unwrap(),
            zone_text("https://example.com/a.bin")
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }
}
