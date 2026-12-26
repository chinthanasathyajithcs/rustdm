//! Unpacking a finished download (N1c): `.zip` with rustdm's own code,
//! `.7z`, `.rar` and numbered parts with the 7-Zip on the user's computer.
//! Everything goes into a new folder beside the archive; nothing is
//! overwritten and the archive is kept.

pub mod seven;
pub mod zip;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU8;

/// How an archive is opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Archive {
    /// One `.zip`, read by rustdm itself.
    Zip(PathBuf),
    /// Read by 7-Zip, from this file: the first part of a set.
    SevenZip(PathBuf),
}

impl Archive {
    pub fn path(&self) -> &Path {
        match self {
            Archive::Zip(p) | Archive::SevenZip(p) => p,
        }
    }

    /// Whether more files may belong to it: `x.part1.rar`, `x.7z.001`, or a
    /// `x.rar` with an `x.r00` beside it.
    fn may_be_a_set(&self) -> bool {
        let Archive::SevenZip(path) = self else {
            return false;
        };
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        first_numbered_part(name).is_some() || name.to_ascii_lowercase().ends_with(".rar")
    }
}

/// Why an archive was not unpacked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnpackError {
    /// It has a password, and none or the wrong one was given.
    NeedsPassword,
    /// A `.7z`, `.rar` or numbered parts, and 7-Zip is not installed.
    Needs7Zip,
    /// Part of a set isn't there, or isn't whole, in words.
    MissingPart(String),
    /// Anything else, in words.
    Failed(String),
}

/// What unpacking made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpacked {
    pub folder: PathBuf,
    pub files: u64,
}

/// The archive `file` belongs to, or `None` when it is not one rustdm
/// unpacks. A numbered part leads to the set's first part, which may not be
/// on disk (the caller checks).
pub fn archive_of(file: &Path) -> Option<Archive> {
    let name = file.file_name()?.to_str()?.to_ascii_lowercase();
    let dir = file.parent().unwrap_or(Path::new(""));
    let original = file.file_name()?.to_str()?;
    if let Some(first) = first_numbered_part(original) {
        return Some(Archive::SevenZip(dir.join(first)));
    }
    if name.ends_with(".zip") {
        return Some(Archive::Zip(file.to_path_buf()));
    }
    if name.ends_with(".7z") || name.ends_with(".rar") {
        return Some(Archive::SevenZip(file.to_path_buf()));
    }
    // An old-style volume (`.r00`, `.r01`) opens from its `.rar`.
    let ext = name.rsplit_once('.').map(|(_, e)| e)?;
    if ext.len() == 3 && ext.starts_with('r') && ext[1..].bytes().all(|b| b.is_ascii_digit()) {
        let stem = &original[..original.len() - 4];
        return Some(Archive::SevenZip(dir.join(format!("{stem}.rar"))));
    }
    None
}

/// For a numbered part (`x.part3.rar`, `x.7z.002`, `x.003`), the name of
/// part 1 with the same number width; `None` for any other name.
fn first_numbered_part(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    // `game.part07.rar` → `game.part01.rar`
    if let Some(stem) = lower.strip_suffix(".rar") {
        if let Some(at) = stem.rfind(".part") {
            let digits = &stem[at + 5..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let one = format!("{:0width$}", 1, width = digits.len());
                return Some(format!("{}{one}.rar", &name[..at + 5]));
            }
        }
    }
    // `tool.7z.002` / `tool.zip.002` / `tool.002` → `….001`
    let (stem, digits) = name.rsplit_once('.')?;
    if digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit()) && !stem.is_empty() {
        return Some(format!("{stem}.001"));
    }
    None
}

/// The folder an archive unpacks into: its name without the archive
/// endings, beside it; " (2)", " (3)"… when that name is taken.
pub fn folder_for(archive: &Path) -> PathBuf {
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unpacked");
    let base = archive.parent().unwrap_or(Path::new(""));
    let stem = plain_name(name);
    let first = base.join(&stem);
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| base.join(format!("{stem} ({n})")))
        .find(|p| !p.exists())
        .expect("some number is free")
}

/// `game.part01.rar` → `game`, `tool.7z.001` → `tool`, `a.zip` → `a`.
fn plain_name(name: &str) -> String {
    let mut stem = name;
    for _ in 0..3 {
        let lower = stem.to_ascii_lowercase();
        let Some((before, ext)) = lower.rsplit_once('.') else {
            break;
        };
        let numbered = ext.len() == 3 && ext.bytes().all(|b| b.is_ascii_digit());
        let part = ext.starts_with("part") && ext[4..].bytes().all(|b| b.is_ascii_digit());
        let old_volume =
            ext.len() == 3 && ext.starts_with('r') && ext[1..].bytes().all(|b| b.is_ascii_digit());
        if matches!(ext, "zip" | "7z" | "rar") || numbered || part || old_volume {
            stem = &stem[..before.len()];
        } else {
            break;
        }
    }
    if stem.trim().is_empty() {
        "unpacked".to_string()
    } else {
        stem.to_string()
    }
}

/// Unpack `archive` into a new folder beside it. `password` is used when
/// the archive has one; `percent` follows the progress (255 until known).
pub fn unpack(
    archive: &Archive,
    password: Option<&str>,
    percent: &AtomicU8,
) -> Result<Unpacked, UnpackError> {
    let path = archive.path();
    if !path.is_file() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let why =
            format!("{name} is not in the folder: download it first (for a set, part 1 is needed)");
        return Err(if archive.may_be_a_set() {
            UnpackError::MissingPart(why)
        } else {
            UnpackError::Failed(why)
        });
    }
    let folder = folder_for(path);
    let seven = seven::find();
    let result = match (archive, &seven) {
        (Archive::Zip(_), _) => match zip::unpack(path, &folder, percent) {
            // A zip with a password: 7-Zip can open it.
            Err(UnpackError::NeedsPassword) if seven.is_some() => {
                seven::unpack(seven.as_deref().unwrap(), path, &folder, password, percent)
            }
            other => other,
        },
        (Archive::SevenZip(_), Some(exe)) => seven::unpack(exe, path, &folder, password, percent),
        (Archive::SevenZip(_), None) => Err(UnpackError::Needs7Zip),
    };
    match result {
        Ok(files) => {
            lift_single_folder(&folder);
            Ok(Unpacked { folder, files })
        }
        Err(e) => {
            remove_unfinished(&folder);
            Err(match e {
                UnpackError::MissingPart(_) if !archive.may_be_a_set() => {
                    UnpackError::Failed("the archive is incomplete: download it again".to_string())
                }
                e => e,
            })
        }
    }
}

/// An archive that holds one folder and nothing else would leave
/// `a/a/…`: that folder's contents move up into `folder`. Left as it is
/// when anything goes wrong.
fn lift_single_folder(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let entries: Vec<_> = entries.flatten().collect();
    let [only] = entries.as_slice() else {
        return;
    };
    if !only.file_type().is_ok_and(|t| t.is_dir()) {
        return;
    }
    let Some(parent) = folder.parent() else {
        return;
    };
    // Step aside under a free name first: the inner folder may share the outer's name.
    let aside = (0..)
        .map(|n| parent.join(format!(".rustdm-unpack-{n}")))
        .find(|p| !p.exists())
        .expect("some number is free");
    if std::fs::rename(only.path(), &aside).is_err() {
        return;
    }
    if std::fs::remove_dir(folder).is_err() || std::fs::rename(&aside, folder).is_err() {
        // Put it back as it was found.
        let _ = std::fs::create_dir_all(folder);
        let _ = std::fs::rename(&aside, folder.join(only.file_name()));
    }
}

/// The folder a failed run made goes, with whatever it got into it: it did
/// not exist before (`folder_for` picks a free name) and is unfinished.
fn remove_unfinished(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
}

/// How many files are in `folder` and below it.
pub fn count_files(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => count_files(&e.path()),
            Ok(_) => 1,
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(name: &str) -> Option<Archive> {
        archive_of(&Path::new("/d").join(name))
    }

    #[test]
    fn archives_and_where_a_set_opens_from() {
        let seven = |n: &str| Some(Archive::SevenZip(Path::new("/d").join(n)));
        assert_eq!(
            first("a.zip"),
            Some(Archive::Zip(Path::new("/d/a.zip").into()))
        );
        assert_eq!(first("a.7z"), seven("a.7z"));
        assert_eq!(first("A.RAR"), seven("A.RAR"));
        assert_eq!(first("game.part07.rar"), seven("game.part01.rar"));
        assert_eq!(first("game.part3.rar"), seven("game.part1.rar"));
        assert_eq!(first("game.part001.rar"), seven("game.part001.rar"));
        assert_eq!(first("tool.7z.002"), seven("tool.7z.001"));
        assert_eq!(first("tool.zip.003"), seven("tool.zip.001"));
        assert_eq!(first("movie.r02"), seven("movie.rar"));
        for not in ["a.pdf", "a.exe", "a.tar.gz", "a", "x.1"] {
            assert_eq!(first(not), None, "{not}");
        }
    }

    #[test]
    fn the_folder_is_named_without_archive_endings() {
        for (name, stem) in [
            ("a.zip", "a"),
            ("game.part01.rar", "game"),
            ("tool.7z.001", "tool"),
            ("Big.Game.v1.2.rar", "Big.Game.v1.2"),
            ("tool.zip.001", "tool"),
            ("movie.rar", "movie"),
            (".zip", "unpacked"),
        ] {
            assert_eq!(plain_name(name), stem, "{name}");
        }
    }

    #[test]
    fn a_taken_folder_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        assert_eq!(folder_for(&archive), dir.path().join("a"));
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("a (2)"), b"x").unwrap();
        assert_eq!(folder_for(&archive), dir.path().join("a (3)"));
    }

    #[test]
    fn one_folder_inside_is_lifted_up_and_anything_else_stays() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("tool");
        std::fs::create_dir_all(out.join("tool").join("doc")).unwrap();
        std::fs::write(out.join("tool").join("doc").join("a.txt"), b"x").unwrap();
        lift_single_folder(&out);
        assert!(out.join("doc").join("a.txt").is_file());
        assert!(!out.join("tool").exists());

        let two = dir.path().join("two");
        std::fs::create_dir_all(two.join("x")).unwrap();
        std::fs::write(two.join("readme.txt"), b"x").unwrap();
        lift_single_folder(&two);
        assert!(two.join("x").is_dir() && two.join("readme.txt").is_file());

        let file_only = dir.path().join("file");
        std::fs::create_dir_all(&file_only).unwrap();
        std::fs::write(file_only.join("a.bin"), b"x").unwrap();
        lift_single_folder(&file_only);
        assert!(file_only.join("a.bin").is_file());
    }

    #[test]
    fn a_missing_first_part_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_of(&dir.path().join("g.part2.rar")).unwrap();
        let err = unpack(&archive, None, &AtomicU8::new(255)).unwrap_err();
        let UnpackError::MissingPart(text) = err else {
            panic!("{err:?}")
        };
        assert!(text.contains("g.part1.rar is not in the folder"), "{text}");
    }
}
