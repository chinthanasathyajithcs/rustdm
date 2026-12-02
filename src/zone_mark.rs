//! The "from the internet" mark (Mark of the Web) on finished downloads: the
//! `Zone.Identifier` stream Windows reads to warn before an unknown program
//! runs, as it does for files a browser saved.

use std::path::Path;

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
        // Built from the path itself, so a name that is not valid Unicode is kept.
        let mut stream = path.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        std::fs::write(stream, zone_text(url))
    } else {
        Ok(())
    }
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
