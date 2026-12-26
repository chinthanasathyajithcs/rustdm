//! Which of a page's files to suggest, and why (N1b+). A whole set of parts
//! is always suggested. Of the single files: those for this computer when
//! the page has any, the newest version of each, the plain one of an
//! installer in many languages, one format of each release (an installer
//! before an archive), and never source code, patches or checksum files.
//! The page's own files come before those of the pages it links to, direct
//! files before torrents, and stable versions before test ones.
//! Every file gets a short reason either way, so the user sees why.

use super::judge::{is_picture, is_usual_download};
use super::names::{
    arch_name, arch_of, is_archive, is_test_version, never, os_name, os_of, release_key, shape,
    without_arch, Computer, Version,
};
use super::FoundFile;

/// Beside a file this big, a small one of an unusual kind is an extra.
const BIG_FILE_BYTES: u64 = 10 * 1024 * 1024;
const SMALL_EXTRA_BYTES: u64 = 1024 * 1024;
const TORRENT: &str = ".torrent";

/// For `winrar-x64-730de`, the shape of the plain `winrar-x64-730`: letters
/// right after the last number name a language or an edition.
fn plain_shape(stem: &str) -> Option<String> {
    let plain = stem.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    (plain.len() < stem.len() && plain.ends_with(|c: char| c.is_ascii_digit()))
        .then(|| shape(plain).0)
}

/// Which format of one release to suggest: an installer first.
fn format_rank(lower: &str) -> u8 {
    if lower.ends_with(".exe") {
        0
    } else if lower.ends_with(".msi") {
        1
    } else if lower.ends_with(".msix") {
        2
    } else {
        3
    }
}

/// Mark each file as suggested or not, with its reason.
pub fn suggest(files: &mut [FoundFile], me: Computer) {
    let mut marks = Marks::new(files, me);
    marks.drop_never_and_other_computers();
    marks.drop_other_pages_files();
    marks.drop_small_extras();
    marks.drop_torrents();
    marks.drop_test_versions();
    marks.keep_newest();
    marks.keep_plain_language();
    marks.keep_this_arch();
    marks.keep_one_format();
    let reasons: Vec<(bool, String)> = (0..files.len()).map(|i| marks.verdict(i)).collect();
    for (file, (suggested, why)) in files.iter_mut().zip(reasons) {
        file.suggested = suggested;
        file.why = Some(why);
    }
}

/// Whether the page is for programs (or empty) and none is for `me`: only
/// other computers' files, or archives such as source code.
pub(super) fn lacks_this_computer(files: &[FoundFile], me: Computer) -> bool {
    let names: Vec<Name> = files.iter().map(Name::of).collect();
    let about_programs = |n: &Name| os_of(&n.lower).is_some() || is_archive(&n.lower);
    let has_mine = files
        .iter()
        .zip(&names)
        .any(|(file, name)| file.suggested && os_of(&name.lower) == Some(me.os));
    !has_mine && (names.is_empty() || names.iter().any(about_programs))
}

/// What a name says, read once. A torrent is read as the file it is for.
struct Name {
    lower: String,
    is_torrent: bool,
    shape: String,
    versions: Version,
    from_other_page: bool,
    size_bytes: Option<u64>,
    shown: String,
}

impl Name {
    fn of(file: &FoundFile) -> Self {
        let full = file.name.to_ascii_lowercase();
        let (lower, is_torrent) = match full.strip_suffix(TORRENT) {
            Some(base) => (base.to_string(), true),
            None => (full, false),
        };
        // The format is left out, so `.tar.xz` and `.tar.gz` count as one kind.
        let (shape, versions) = shape(&release_key(&lower));
        Self {
            lower,
            is_torrent,
            shape,
            versions,
            from_other_page: file.via.is_some(),
            size_bytes: file.size_bytes,
            shown: file.name.clone(),
        }
    }

    /// What comes before the first number: `node-v` of `node-v26.15.1.tar.gz`.
    fn product(&self) -> &str {
        let end = self.lower.find(|c: char| c.is_ascii_digit());
        &self.lower[..end.unwrap_or(self.lower.len())]
    }
}

/// The files of a page while they are weighed: each step rules some out,
/// and only looks at those still in.
struct Marks {
    names: Vec<Name>,
    /// Why a file is out; `None` while it is in.
    out: Vec<Option<String>>,
    me: Computer,
}

impl Marks {
    fn new(files: &[FoundFile], me: Computer) -> Self {
        Self {
            names: files.iter().map(Name::of).collect(),
            out: vec![None; files.len()],
            me,
        }
    }

    /// The files still in.
    fn left(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.names.len()).filter(|&i| self.out[i].is_none())
    }

    /// Rule out each file still in for which `reason` gives one, one by one:
    /// a file ruled out no longer counts for the next.
    fn rule_out(&mut self, reason: impl Fn(&Self, usize) -> Option<String>) {
        for i in 0..self.names.len() {
            if self.out[i].is_none() {
                self.out[i] = reason(self, i);
            }
        }
    }

    /// Checksums, patches, source; files for another computer.
    fn drop_never_and_other_computers(&mut self) {
        let me = self.me;
        let page_has_mine = self.names.iter().any(|n| os_of(&n.lower) == Some(me.os));
        self.rule_out(|marks, i| {
            let name = &marks.names[i].lower;
            if let Some(reason) = never(name) {
                return Some(reason.to_string());
            }
            match (os_of(name), arch_of(name)) {
                (Some(os), _) if os != me.os => Some(format!("for {}", os_name(os))),
                (_, Some(arch)) if arch != me.arch => Some(format!("for {}", arch_name(arch))),
                // A page with downloads for this computer: other archives
                // are extras. Documents and media stay.
                (None, _) if page_has_mine && is_archive(name) => Some(format!(
                    "an extra; the page has a {} download",
                    os_name(me.os)
                )),
                _ => None,
            }
        });
    }

    /// When the page has its own file for this computer, files from the
    /// pages it links to (the newest version, another program) are not what
    /// the user came for.
    fn drop_other_pages_files(&mut self) {
        let has_own = self.left().any(|i| {
            !self.names[i].from_other_page && os_of(&self.names[i].lower) == Some(self.me.os)
        });
        self.rule_out(|marks, i| {
            (has_own && marks.names[i].from_other_page)
                .then(|| "from another page; this page has its own".to_string())
        });
    }

    /// Thumbnails, records and notes beside a big file.
    fn drop_small_extras(&mut self) {
        let has_big = self.left().any(|i| {
            self.names[i]
                .size_bytes
                .is_some_and(|s| s >= BIG_FILE_BYTES)
        });
        self.rule_out(|marks, i| {
            let name = &marks.names[i];
            let small = name.size_bytes.is_some_and(|s| s < SMALL_EXTRA_BYTES);
            let usual = name.is_torrent || is_usual_download(&name.lower);
            (has_big && small && !usual).then(|| "a small extra".to_string())
        });
    }

    fn drop_torrents(&mut self) {
        let has_direct = self.left().any(|i| !self.names[i].is_torrent);
        self.rule_out(|marks, i| {
            (has_direct && marks.names[i].is_torrent)
                .then(|| "a torrent; the page has direct files".to_string())
        });
    }

    /// An alpha, beta or release candidate beside a stable version.
    fn drop_test_versions(&mut self) {
        self.rule_out(|marks, i| {
            let name = &marks.names[i];
            if !is_test_version(&name.lower) || name.product().is_empty() {
                return None;
            }
            let stable = marks.left().find(|&j| {
                let other = &marks.names[j];
                !is_test_version(&other.lower)
                    && !other.versions.is_empty()
                    && other.product() == name.product()
            })?;
            Some(format!(
                "a test version; {} is stable",
                marks.names[stable].shown
            ))
        });
    }

    /// The newest version of each kind of file. A file from another page
    /// doesn't make one on this page old.
    fn keep_newest(&mut self) {
        self.rule_out(|marks, i| {
            let name = &marks.names[i];
            let newer = marks.left().find(|&j| {
                let other = &marks.names[j];
                other.shape == name.shape
                    && other.versions > name.versions
                    && (name.from_other_page || !other.from_other_page)
            })?;
            Some(format!("older than {}", marks.names[newer].shown))
        });
    }

    /// Of a program in many languages, the plain one. Only programs:
    /// `lecture1a.pdf` next to `lecture1.pdf` is a file of its own.
    fn keep_plain_language(&mut self) {
        self.rule_out(|marks, i| {
            let name = &marks.names[i].lower;
            if os_of(name) != Some(marks.me.os) {
                return None;
            }
            let plain = plain_shape(&release_key(name))?;
            let j = marks.left().find(|&j| marks.names[j].shape == plain)?;
            Some(format!(
                "another language or edition of {}",
                marks.names[j].shown
            ))
        });
    }

    /// One build: the one that names this computer's arch wins.
    fn keep_this_arch(&mut self) {
        self.rule_out(|marks, i| {
            let name = &marks.names[i].lower;
            if arch_of(name).is_some() {
                return None;
            }
            let same = without_arch(name);
            let mine = marks.left().find(|&j| {
                let other = &marks.names[j].lower;
                arch_of(other) == Some(marks.me.arch) && without_arch(other) == same
            })?;
            Some(format!(
                "{} is the {} one",
                marks.names[mine].shown,
                arch_name(marks.me.arch)
            ))
        });
    }

    /// One format of each release: the installer, else the smallest. Of a
    /// picture's sizes, the biggest.
    fn keep_one_format(&mut self) {
        self.rule_out(|marks, i| {
            let key = release_key(&marks.names[i].lower);
            let best = marks
                .left()
                .filter(|&j| release_key(&marks.names[j].lower) == key)
                .min_by_key(|&j| {
                    let name = &marks.names[j];
                    let size = match is_picture(&name.lower) {
                        true => name.size_bytes.map(|bytes| u64::MAX - bytes),
                        false => name.size_bytes,
                    };
                    (format_rank(&name.lower), size, j)
                })?;
            let shown = &marks.names[best].shown;
            (best != i).then(|| match is_picture(&marks.names[i].lower) {
                true => format!("a smaller {shown}, or another format"),
                false => format!("same as {shown} in another format"),
            })
        });
    }

    /// Whether file `i` is suggested, and why or why not.
    fn verdict(&self, i: usize) -> (bool, String) {
        match &self.out[i] {
            Some(why) => (false, why.clone()),
            None => (true, self.good_reason(i)),
        }
    }

    /// "newest, Windows 64-bit" and the like.
    fn good_reason(&self, i: usize) -> String {
        let name = &self.names[i];
        let alike = || self.names.iter().filter(|n| n.shape == name.shape);
        let newest = alike().any(|n| n.versions < name.versions)
            && !alike().any(|n| n.versions > name.versions);
        let computer = match (os_of(&name.lower), arch_of(&name.lower)) {
            (Some(_), Some(_)) => Some(self.me.label()),
            (Some(os), None) => Some(os_name(os).to_string()),
            _ => None,
        };
        match (newest, computer) {
            (true, Some(computer)) => format!("newest, {computer}"),
            (true, None) => "newest".to_string(),
            (false, Some(computer)) => computer,
            (false, None) => "suggested".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::names::{Arch, Os};
    use super::*;

    const WIN64: Computer = Computer {
        os: Os::Windows,
        arch: Arch::X64,
    };
    const LINUX64: Computer = Computer {
        os: Os::Linux,
        arch: Arch::X64,
    };

    fn files(names: &[(&str, u64)]) -> Vec<FoundFile> {
        names
            .iter()
            .map(|(name, size)| FoundFile {
                url: format!("https://a.example/{name}"),
                name: name.to_string(),
                size_bytes: Some(*size),
                host: "a.example".to_string(),
                link_text: String::new(),
                mirrors: Vec::new(),
                suggested: false,
                why: None,
                sha256: None,
                via: None,
            })
            .collect()
    }

    fn picked(list: &[FoundFile]) -> Vec<&str> {
        list.iter()
            .filter(|f| f.suggested)
            .map(|f| f.name.as_str())
            .collect()
    }

    fn reason<'a>(list: &'a [FoundFile], name: &str) -> &'a str {
        list.iter()
            .find(|f| f.name == name)
            .and_then(|f| f.why.as_deref())
            .unwrap_or("")
    }

    /// The 7-Zip download page, in short.
    fn seven_zip() -> Vec<FoundFile> {
        files(&[
            ("7z2606-x64.exe", 1_600),
            ("7z2606.exe", 1_300),
            ("7z2606-arm64.exe", 1_500),
            ("7z2606-x64.msi", 1_900),
            ("7z2606-linux-x64.tar.xz", 1_500),
            ("7z2606-mac.tar.xz", 940),
            ("7z2606-src.7z", 1_500),
            ("7z2606-extra.7z", 1_700),
            ("7zr.exe", 590),
            ("7z920-ia64.msi", 1_900),
            ("7z2301-x64.exe", 1_500),
            ("7z2301-linux-x64.tar.xz", 1_400),
        ])
    }

    #[test]
    fn on_windows_the_newest_64_bit_installer_is_suggested() {
        let mut list = seven_zip();
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["7z2606-x64.exe", "7zr.exe"]);
        assert_eq!(reason(&list, "7z2606-x64.exe"), "newest, Windows 64-bit");
        assert_eq!(
            reason(&list, "7z2606-extra.7z"),
            "an extra; the page has a Windows download"
        );
        assert_eq!(reason(&list, "7z2606-arm64.exe"), "for ARM 64-bit");
        assert_eq!(
            reason(&list, "7z920-ia64.msi"),
            "for another kind of computer"
        );
        assert_eq!(reason(&list, "7z2606-linux-x64.tar.xz"), "for Linux");
        assert_eq!(reason(&list, "7z2606-src.7z"), "source code");
        assert_eq!(reason(&list, "7z2301-x64.exe"), "older than 7z2606-x64.exe");
        assert_eq!(
            reason(&list, "7z2606.exe"),
            "7z2606-x64.exe is the 64-bit one"
        );
        assert_eq!(
            reason(&list, "7z2606-x64.msi"),
            "same as 7z2606-x64.exe in another format"
        );
    }

    #[test]
    fn of_a_pictures_sizes_the_biggest_is_suggested() {
        let mut list = files(&[
            ("field.jpg", 3_000),
            ("field.jpg", 40_000),
            ("field.jpg", 9_000),
        ]);
        suggest(&mut list, WIN64);
        let marked: Vec<_> = list.iter().map(|f| f.suggested).collect();
        assert_eq!(marked, [false, true, false]);
        assert_eq!(
            list[2].why.as_deref(),
            Some("a smaller field.jpg, or another format")
        );
    }

    #[test]
    fn on_linux_the_linux_build_is_suggested() {
        let mut list = seven_zip();
        suggest(&mut list, LINUX64);
        assert_eq!(picked(&list), ["7z2606-linux-x64.tar.xz"]);
        assert_eq!(reason(&list, "7z2606-x64.exe"), "for Windows");
    }

    #[test]
    fn a_release_listing_suggests_the_newest_tarball_and_no_patch() {
        let mut list = files(&[
            ("hello-2.9.tar.gz", 700),
            ("hello-2.12.tar.gz", 990),
            ("hello-2.12.3.tar.gz", 1_100),
            ("hello-2.6.tar.xz", 388),
            ("hello-2.6.tar.gz", 580),
            ("hello-2.6-2.7.diff.gz", 164),
            ("hello-2.12.3.tar.gz.sig", 1),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["hello-2.12.3.tar.gz"]);
        assert_eq!(reason(&list, "hello-2.6-2.7.diff.gz"), "a patch");
        assert_eq!(
            reason(&list, "hello-2.12.3.tar.gz.sig"),
            "checksum or signature"
        );
    }

    /// VLC's page: `winarm64` is one word, and the archives are smaller than
    /// the installer.
    #[test]
    fn the_installer_is_suggested_over_a_smaller_archive_and_the_arm_build() {
        let mut list = files(&[
            ("vlc-3.0.24-win64.7z", 376),
            ("vlc-3.0.24-win64.msi", 605),
            ("vlc-3.0.24-win64.exe", 441),
            ("vlc-3.0.24-winarm64.exe", 388),
            ("vlc-3.0.24-winarm64.zip", 732),
            ("vlc-3.0.24-win32.exe", 431),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["vlc-3.0.24-win64.exe"]);
        assert_eq!(reason(&list, "vlc-3.0.24-winarm64.exe"), "for ARM 64-bit");
        assert_eq!(reason(&list, "vlc-3.0.24-winarm64.zip"), "for ARM 64-bit");
        assert_eq!(
            reason(&list, "vlc-3.0.24-win64.7z"),
            "same as vlc-3.0.24-win64.exe in another format"
        );
    }

    /// WinRAR's page: one plain installer and dozens in other languages,
    /// some still at the version before.
    #[test]
    fn of_an_installer_in_many_languages_only_the_plain_one_is_suggested() {
        let mut list = files(&[
            ("winrar-x64-723ar.exe", 360),
            ("winrar-x64-730.exe", 360),
            ("winrar-x64-730d.exe", 360),
            ("winrar-x64-730esla.exe", 360),
            ("winrar-x64-723srbcyr.exe", 360),
            ("rarmacos-x64-723.tar.gz", 70),
            ("rarlinux-x64-730.tar.gz", 70),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["winrar-x64-730.exe"]);
        for name in ["winrar-x64-730d.exe", "winrar-x64-723ar.exe"] {
            assert_eq!(
                reason(&list, name),
                "another language or edition of winrar-x64-730.exe"
            );
        }
        assert_eq!(reason(&list, "rarmacos-x64-723.tar.gz"), "for Mac");
        assert_eq!(reason(&list, "rarlinux-x64-730.tar.gz"), "for Linux");
    }

    #[test]
    fn lettered_documents_are_not_taken_for_languages() {
        let mut list = files(&[("lecture1.pdf", 10), ("lecture1a.pdf", 12)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["lecture1.pdf", "lecture1a.pdf"]);
    }

    #[test]
    fn an_installer_with_no_plain_name_beside_it_stays_suggested() {
        let mut list = files(&[("tool-x64-730de.exe", 10), ("tool-x64-730fr.exe", 12)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list).len(), 2);
    }

    #[test]
    fn a_manual_stays_suggested_next_to_a_windows_installer() {
        let mut list = files(&[("game-setup.exe", 10), ("manual.pdf", 1)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["game-setup.exe", "manual.pdf"]);
    }

    #[test]
    fn plain_files_on_a_page_without_versions_are_all_suggested() {
        let mut list = files(&[("manual.pdf", 10), ("photos.zip", 20)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["manual.pdf", "photos.zip"]);
        assert_eq!(reason(&list, "manual.pdf"), "suggested");
    }

    fn via(mut file: FoundFile) -> FoundFile {
        file.via = Some("https://a.example/downloads/".to_string());
        file
    }

    /// Python's page for 3.13.0, whose menu opens a page with 3.15.3.
    #[test]
    fn a_file_from_another_page_never_beats_the_pages_own() {
        let mut list = files(&[
            ("python-3.13.0-amd64.exe", 28_000_000),
            ("python-3.13.0.exe", 26_000_000),
        ]);
        list.extend(
            files(&[
                ("python-3.15.3-amd64.exe", 35_000_000),
                ("python-manager-26.5.msix", 77_000_000),
            ])
            .into_iter()
            .map(via),
        );
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["python-3.13.0-amd64.exe"]);
        assert_eq!(
            reason(&list, "python-3.15.3-amd64.exe"),
            "from another page; this page has its own"
        );
    }

    #[test]
    fn a_file_from_another_page_is_suggested_when_this_one_has_none_for_the_computer() {
        let mut list = files(&[("manual.pdf", 10)]);
        list.extend(files(&[("setup-2.0.exe", 20)]).into_iter().map(via));
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["manual.pdf", "setup-2.0.exe"]);
    }

    /// GIMP's page: each file also as a torrent.
    #[test]
    fn a_torrent_is_not_suggested_beside_a_direct_file() {
        let mut list = files(&[
            ("gimp-3.2.8-x86_64.dmg", 196),
            ("gimp-3.2.8-x86_64.dmg.torrent", 1),
            ("gimp-3.2.8-setup.exe", 185),
            ("gimp-3.2.8-setup.exe.torrent", 1),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["gimp-3.2.8-setup.exe"]);
        assert_eq!(reason(&list, "gimp-3.2.8-x86_64.dmg.torrent"), "for Mac");
        assert_eq!(
            reason(&list, "gimp-3.2.8-setup.exe.torrent"),
            "a torrent; the page has direct files"
        );
    }

    #[test]
    fn a_torrent_is_suggested_when_the_page_has_nothing_else() {
        let mut list = files(&[("movie.torrent", 1)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["movie.torrent"]);
    }

    /// Ubuntu's release folder, on Windows: a disc image is for any computer.
    #[test]
    fn the_newest_disc_images_are_suggested_on_any_system() {
        let mut list = files(&[
            ("ubuntu-24.04.4-desktop-amd64.iso", 6_000),
            ("ubuntu-24.04.5-desktop-amd64.iso", 6_000),
            ("ubuntu-24.04.5.1-desktop-amd64.iso", 6_000),
            ("ubuntu-24.04.5.1-desktop-amd64.iso.torrent", 1),
            ("ubuntu-24.04.5-live-server-amd64.iso", 4_000),
            ("ubuntu-24.04.5-live-server-arm64.iso", 4_000),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(
            picked(&list),
            [
                "ubuntu-24.04.5.1-desktop-amd64.iso",
                "ubuntu-24.04.5-live-server-amd64.iso"
            ]
        );
    }

    /// The Internet Archive lists its thumbnails and records beside a film.
    #[test]
    fn small_extras_beside_a_big_file_are_not_suggested() {
        let mut list = files(&[
            ("film.mp4", 61_000_000),
            ("film.srt", 40_000),
            ("booklet.pdf", 300_000),
            ("__ia_thumb.jpg", 8_000),
            ("film_meta.xml", 1_500),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["film.mp4", "film.srt", "booklet.pdf"]);
        assert_eq!(reason(&list, "__ia_thumb.jpg"), "a small extra");
    }

    #[test]
    fn small_pictures_on_a_page_of_small_files_stay_suggested() {
        let mut list = files(&[("cat.jpg", 8_000), ("dog.png", 9_000)]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list).len(), 2);
    }

    #[test]
    fn a_test_version_is_not_suggested_beside_a_stable_one() {
        let mut list = files(&[
            ("node-v26.15.1.tar.gz", 130),
            ("node-v27.0.0-alpha.0.4.0.tar.gz", 147),
            ("other-1.0-beta2.tar.gz", 9),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(
            picked(&list),
            ["node-v26.15.1.tar.gz", "other-1.0-beta2.tar.gz"],
            "a test version alone stays"
        );
        assert_eq!(
            reason(&list, "node-v27.0.0-alpha.0.4.0.tar.gz"),
            "a test version; node-v26.15.1.tar.gz is stable"
        );
    }

    #[test]
    fn a_store_package_is_another_format_of_the_installer() {
        let mut list = files(&[
            ("blender-4.2.23-windows-x64.msix", 400),
            ("blender-4.2.23-windows-x64.msi", 340),
        ]);
        suggest(&mut list, WIN64);
        assert_eq!(picked(&list), ["blender-4.2.23-windows-x64.msi"]);
    }
}
