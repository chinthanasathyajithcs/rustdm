//! A `.zip` unpacked by rustdm itself: every name checked first (no `..`,
//! no absolute path), links left out, the free space checked against the
//! unpacked size, and never more written than an entry says it holds.

use super::UnpackError;
use crate::tui::format::format_bytes;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

struct Entry {
    index: usize,
    target: PathBuf,
    size: u64,
}

/// Unpack `archive` into `folder` (made here). Returns how many files it wrote.
pub fn unpack(archive: &Path, folder: &Path, percent: &AtomicU8) -> Result<u64, UnpackError> {
    let file = File::open(archive).map_err(|e| failed("couldn't open the zip", e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| UnpackError::Failed(format!("not a zip rustdm can read: {e}")))?;
    let entries = entries(&mut zip, folder)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let parent = folder.parent().unwrap_or(folder);
    crate::disk::ensure_disk_space(parent, total, crate::disk::SAFETY_MARGIN_BYTES).map_err(
        |_| {
            UnpackError::Failed(format!(
                "not enough free space: unpacked it is {}",
                format_bytes(total)
            ))
        },
    )?;
    std::fs::create_dir(folder).map_err(|e| failed("couldn't make the folder", e))?;
    let mut done = 0u64;
    for entry in &entries {
        write(&mut zip, entry)?;
        done += entry.size;
        if let Some(p) = (done * 100).checked_div(total) {
            percent.store(p as u8, Ordering::Relaxed);
        }
    }
    Ok(entries.len() as u64)
}

/// The files to write, after checking every entry.
fn entries(zip: &mut zip::ZipArchive<File>, folder: &Path) -> Result<Vec<Entry>, UnpackError> {
    let mut out = Vec::new();
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(damaged)?;
        if entry.encrypted() {
            return Err(UnpackError::NeedsPassword);
        }
        let Some(safe) = entry.enclosed_name() else {
            let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
            return Err(UnpackError::Failed(format!(
                "the zip has an entry with an unsafe name ({name}); nothing was unpacked"
            )));
        };
        // Folders are made as files need them; links could point anywhere.
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        out.push(Entry {
            index,
            target: folder.join(safe),
            size: entry.size(),
        });
    }
    Ok(out)
}

fn write(zip: &mut zip::ZipArchive<File>, item: &Entry) -> Result<(), UnpackError> {
    if let Some(parent) = item.target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| failed("couldn't make a folder", e))?;
    }
    let mut entry = zip.by_index(item.index).map_err(damaged)?;
    let mut out = File::create(&item.target).map_err(|e| failed("couldn't write a file", e))?;
    let copied = io::copy(&mut (&mut entry).take(item.size), &mut out)
        .map_err(|e| failed("couldn't write a file", e))?;
    if copied != item.size {
        return Err(UnpackError::Failed(
            "the zip is damaged: a file in it ended early".to_string(),
        ));
    }
    Ok(())
}

fn damaged(e: zip::result::ZipError) -> UnpackError {
    UnpackError::Failed(format!("the zip is damaged: {e}"))
}

fn failed(what: &str, e: io::Error) -> UnpackError {
    UnpackError::Failed(format!("{what}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn files_and_folders_are_unpacked_with_progress() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        make_zip(
            &archive,
            &[("readme.txt", b"hi"), ("docs/manual.txt", b"read me")],
        );
        let folder = dir.path().join("a");
        let percent = AtomicU8::new(255);
        assert_eq!(unpack(&archive, &folder, &percent), Ok(2));
        assert_eq!(
            std::fs::read(folder.join("docs/manual.txt")).unwrap(),
            b"read me"
        );
        assert_eq!(percent.load(Ordering::Relaxed), 100);
    }

    #[test]
    fn an_entry_that_climbs_out_stops_everything() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("bad.zip");
        make_zip(&archive, &[("ok.txt", b"x"), ("../evil.txt", b"x")]);
        let folder = dir.path().join("bad");
        let err = unpack(&archive, &folder, &AtomicU8::new(255)).unwrap_err();
        assert!(
            matches!(&err, UnpackError::Failed(t) if t.contains("unsafe name")),
            "{err:?}"
        );
        assert!(!folder.exists(), "nothing was written");
        assert!(!dir.path().join("evil.txt").exists());
    }

    #[test]
    fn a_file_that_is_not_a_zip_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("fake.zip");
        std::fs::write(&archive, b"not a zip at all").unwrap();
        let err = unpack(&archive, &dir.path().join("fake"), &AtomicU8::new(255)).unwrap_err();
        assert!(
            matches!(&err, UnpackError::Failed(t) if t.contains("not a zip")),
            "{err:?}"
        );
    }
}
