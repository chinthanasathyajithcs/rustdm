//! The groups files are sorted in, by the ending of their name: each can have
//! a folder of its own, picked by the user or made by "Sort by file type".

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What kind of file a download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileType {
    Image,
    Video,
    Music,
    Document,
    Compressed,
    Program,
    /// Anything else, and a group only a newer rustdm knows.
    #[serde(other)]
    Other,
}

/// The endings of each group.
const ENDINGS: [(FileType, &[&str]); 6] = [
    (
        FileType::Image,
        &[
            "jpg", "jpeg", "jfif", "png", "gif", "webp", "avif", "bmp", "svg", "tif", "tiff",
            "heic", "heif", "jxl", "ico", "psd",
        ],
    ),
    (
        FileType::Video,
        &[
            "mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv", "flv", "ts",
        ],
    ),
    (
        FileType::Music,
        &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma"],
    ),
    (
        FileType::Document,
        &[
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "epub", "odt", "ods", "csv",
            "rtf",
        ],
    ),
    (
        FileType::Compressed,
        &["zip", "rar", "7z", "tar", "gz", "xz", "bz2", "zst", "tgz"],
    ),
    (
        FileType::Program,
        &[
            "exe", "msi", "msix", "appx", "apk", "dmg", "deb", "rpm", "iso", "img",
        ],
    ),
];

impl FileType {
    /// The group of a file with this name.
    pub fn of_name(name: &str) -> Self {
        let Some(ending) = Path::new(name).extension().and_then(|e| e.to_str()) else {
            return FileType::Other;
        };
        let ending = ending.to_ascii_lowercase();
        ENDINGS
            .iter()
            .find(|(_, endings)| endings.contains(&ending.as_str()))
            .map_or(FileType::Other, |(kind, _)| *kind)
    }

    /// The group of a video saved in the quality with this `VideoChoice::id`: a
    /// sound-only one is music, whatever its ending (`.webm` can be either).
    pub fn of_choice(choice_id: &str) -> Self {
        match choice_id.starts_with("audio") {
            true => FileType::Music,
            false => FileType::Video,
        }
    }

    /// The name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            FileType::Image => "Image",
            FileType::Video => "Video",
            FileType::Music => "Music",
            FileType::Document => "Document",
            FileType::Compressed => "Compressed",
            FileType::Program => "Program",
            FileType::Other => "Other",
        }
    }

    /// The folder "Sort by file type" puts it in, inside the download folder.
    pub fn sort_folder(self) -> Option<&'static str> {
        match self {
            FileType::Image => Some("Images"),
            FileType::Video => Some("Video"),
            FileType::Music => Some("Music"),
            FileType::Document => Some("Documents"),
            FileType::Compressed => Some("Compressed"),
            FileType::Program => Some("Programs"),
            FileType::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn the_ending_of_the_name_gives_the_group() {
        for (name, kind) in [
            ("wallhaven-k81776.jpg", FileType::Image),
            ("wallhaven-1.PNG", FileType::Image),
            ("a.webp", FileType::Image),
            ("movie.MKV", FileType::Video),
            ("song.mp3", FileType::Music),
            ("book.pdf", FileType::Document),
            ("src.tar.gz", FileType::Compressed),
            ("setup.exe", FileType::Program),
            ("notes.xyz", FileType::Other),
            ("no-ending", FileType::Other),
            ("", FileType::Other),
        ] {
            assert_eq!(FileType::of_name(name), kind, "{name}");
        }
    }

    #[test]
    fn a_sound_only_quality_is_music() {
        assert_eq!(FileType::of_choice("audio-m4a"), FileType::Music);
        assert_eq!(FileType::of_choice("audio-webm"), FileType::Music);
        assert_eq!(FileType::of_choice("1080p-webm"), FileType::Video);
    }

    #[test]
    fn no_ending_is_in_two_groups() {
        let all: Vec<&str> = ENDINGS
            .iter()
            .flat_map(|(_, e)| e.iter().copied())
            .collect();
        let once: std::collections::HashSet<&str> = all.iter().copied().collect();
        assert_eq!(all.len(), once.len());
    }

    #[test]
    fn a_group_from_a_newer_rustdm_does_not_spoil_the_saved_ones() {
        let saved = r#"{"image":"/pics","hologram":"/holo"}"#;
        let read: BTreeMap<FileType, String> = serde_json::from_str(saved).unwrap();
        assert_eq!(read[&FileType::Image], "/pics");
        assert_eq!(
            serde_json::to_string(&BTreeMap::from([(FileType::Image, "/pics")])).unwrap(),
            r#"{"image":"/pics"}"#
        );
    }
}
