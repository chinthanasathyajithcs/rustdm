//! Which of a page's files to suggest, and why (N1b+). A whole set of parts
//! is always suggested. Of the single files: those for this computer when
//! the page has any, the newest version of each, the plain one of an
//! installer in many languages, one format of each release (an installer
//! before an archive), and never source code, patches or checksum files.
//! Every file gets a short reason either way, so the user sees why.

use super::FoundFile;

/// The computer the files are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Computer {
    pub os: Os,
    pub arch: Arch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Mac,
    Android,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
    X86,
    Arm,
    /// Itanium, PowerPC, RISC-V and other rare chips.
    Other,
}

impl Computer {
    /// The computer rustdm runs on.
    pub fn this() -> Self {
        let os = match std::env::consts::OS {
            "windows" => Os::Windows,
            "macos" => Os::Mac,
            "android" => Os::Android,
            _ => Os::Linux,
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => Arch::Arm64,
            "x86" => Arch::X86,
            "arm" => Arch::Arm,
            _ => Arch::X64,
        };
        Self { os, arch }
    }

    fn label(self) -> String {
        format!("{} {}", os_name(self.os), arch_name(self.arch))
    }
}

fn os_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "Windows",
        Os::Linux => "Linux",
        Os::Mac => "Mac",
        Os::Android => "Android",
    }
}

fn arch_name(arch: Arch) -> &'static str {
    match arch {
        Arch::X64 => "64-bit",
        Arch::Arm64 => "ARM 64-bit",
        Arch::X86 => "32-bit",
        Arch::Arm => "ARM",
        Arch::Other => "another kind of computer",
    }
}

/// The words of a name: split at anything that is not a letter or digit.
fn words(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

fn os_of(lower: &str) -> Option<Os> {
    let w = words(lower);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(x));
    let ends = |list: &[&str]| list.iter().any(|e| lower.ends_with(e));
    // `rarmacos` and `rarlinux` are one word, so those two count anywhere.
    if has(&["mac", "osx", "darwin", "apple"]) || lower.contains("macos") || ends(&[".dmg", ".pkg"])
    {
        Some(Os::Mac)
    } else if has(&["android"]) || ends(&[".apk"]) {
        Some(Os::Android)
    } else if has(&["ubuntu", "debian", "fedora", "appimage"])
        || lower.contains("linux")
        || ends(&[".deb", ".rpm", ".appimage", ".snap", ".flatpak"])
    {
        Some(Os::Linux)
    } else if has(&["win", "windows", "win32", "win64", "winarm64"])
        || ends(&[".exe", ".msi", ".msix"])
    {
        Some(Os::Windows)
    } else {
        None
    }
}

fn arch_of(lower: &str) -> Option<Arch> {
    let w = words(lower);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(x));
    if has(&["arm64", "aarch64", "winarm64"]) {
        Some(Arch::Arm64)
    } else if has(&["x64", "x86_64", "amd64", "win64", "64bit"]) || lower.contains("x86_64") {
        Some(Arch::X64)
    } else if has(&[
        "x86", "386", "i386", "i586", "i686", "ia32", "win32", "32bit",
    ]) {
        Some(Arch::X86)
    } else if has(&[
        "arm", "armhf", "armel", "armv5", "armv6", "armv6l", "armv7", "armv7l",
    ]) {
        Some(Arch::Arm)
    } else if has(&[
        "ia64",
        "itanium",
        "ppc",
        "ppc64",
        "ppc64le",
        "powerpc",
        "powerpc64",
        "powerpc64le",
        "s390x",
        "riscv64",
        "mips",
        "mips64",
        "mipsel",
        "loongarch64",
        "loong64",
        "riscv64gc",
        "sparc",
        "sparc64",
    ]) {
        Some(Arch::Other)
    } else {
        None
    }
}

/// Why a file is never suggested, whatever else it is.
fn never(lower: &str) -> Option<&'static str> {
    let w = words(lower);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(x));
    let ends = |list: &[&str]| list.iter().any(|e| lower.ends_with(e));
    if ends(&[
        ".sha256", ".sha512", ".sha1", ".md5", ".sig", ".asc", ".sum", ".minisig",
    ]) || has(&["sha256sums", "checksums", "sha256sum"])
    {
        Some("checksum or signature")
    } else if ends(&[".diff", ".patch", ".diff.gz", ".patch.gz", ".diff.xz"]) {
        Some("a patch")
    } else if has(&["src", "source", "sources"]) {
        Some("source code")
    } else if has(&["debug", "dbg", "symbols", "pdb"]) {
        Some("debug files")
    } else {
        None
    }
}

/// The name with each version-like run of digits (`2.12.3`, `2606`) as `#`,
/// and the numbers found, for "same thing, another version".
fn shape(lower: &str) -> (String, Vec<u64>) {
    let mut out = String::new();
    let mut numbers = Vec::new();
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_digit() {
            out.push(c);
            continue;
        }
        let mut run = String::from(c);
        loop {
            match chars.peek() {
                Some(d) if d.is_ascii_digit() => run.push(chars.next().unwrap()),
                // `2.12` stays one run; `.tar` ends it.
                Some('.') => {
                    let mut ahead = chars.clone();
                    ahead.next();
                    if ahead.peek().is_some_and(char::is_ascii_digit) {
                        run.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        numbers.extend(run.split('.').filter_map(|n| n.parse::<u64>().ok()));
        out.push('#');
    }
    (out, numbers)
}

/// The name without its arch word, so `7z2606-x64.exe` and `7z2606.exe`
/// read as one release.
fn without_arch(lower: &str) -> String {
    const ARCH_WORDS: [&str; 12] = [
        "-x86_64", "_x86_64", "-amd64", "_amd64", "-x64", "_x64", "-arm64", "_arm64", "-aarch64",
        "-x86", "-win64", "-win32",
    ];
    let mut out = lower.to_string();
    for word in ARCH_WORDS {
        out = out.replace(word, "");
    }
    out
}

fn is_archive(lower: &str) -> bool {
    [
        ".zip", ".7z", ".rar", ".tar", ".gz", ".xz", ".bz2", ".zst", ".tgz",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// The name without the format it comes in: `.tar.gz`, `.tar.xz`, `.zip`,
/// `.7z`, `.exe`, `.msi`.
fn release_key(lower: &str) -> String {
    const FORMATS: [&str; 10] = [
        ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".zip", ".7z", ".exe", ".msi", ".rar",
    ];
    for f in FORMATS {
        if let Some(stem) = lower.strip_suffix(f) {
            return stem.to_string();
        }
    }
    lower.to_string()
}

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
    } else {
        2
    }
}

/// Mark each file as suggested or not, with its reason.
pub fn suggest(files: &mut [FoundFile], me: Computer) {
    let lower: Vec<String> = files.iter().map(|f| f.name.to_ascii_lowercase()).collect();
    let mut why: Vec<Option<String>> = vec![None; files.len()];
    let mut ok = vec![true; files.len()];
    let page_has_mine = lower.iter().any(|n| os_of(n) == Some(me.os));

    // 1. Never: checksums, patches, source; files for another computer.
    for (i, name) in lower.iter().enumerate() {
        let reason = never(name).map(str::to_string).or_else(|| {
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
        if let Some(reason) = reason {
            ok[i] = false;
            why[i] = Some(reason);
        }
    }
    // 2. The newest version of each kind of file.
    // The format is left out, so `.tar.xz` and `.tar.gz` count as one kind.
    let shapes: Vec<(String, Vec<u64>)> = lower.iter().map(|n| shape(&release_key(n))).collect();
    for i in 0..files.len() {
        if !ok[i] {
            continue;
        }
        let newer = (0..files.len())
            .find(|&j| j != i && ok[j] && shapes[j].0 == shapes[i].0 && shapes[j].1 > shapes[i].1);
        if let Some(j) = newer {
            ok[i] = false;
            why[i] = Some(format!("older than {}", files[j].name));
        }
    }
    // 3. Of a program in many languages, the plain one. Only programs:
    // `lecture1a.pdf` next to `lecture1.pdf` is a file of its own.
    for i in 0..files.len() {
        if !ok[i] || os_of(&lower[i]) != Some(me.os) {
            continue;
        }
        let Some(plain) = plain_shape(&release_key(&lower[i])) else {
            continue;
        };
        if let Some(j) = (0..files.len()).find(|&j| ok[j] && shapes[j].0 == plain) {
            ok[i] = false;
            why[i] = Some(format!("another language or edition of {}", files[j].name));
        }
    }
    // 4. One build: the one that names this computer's arch wins.
    for i in 0..files.len() {
        if !ok[i] || arch_of(&lower[i]).is_some() {
            continue;
        }
        let same = without_arch(&lower[i]);
        let mine = (0..files.len()).find(|&j| {
            ok[j] && arch_of(&lower[j]) == Some(me.arch) && without_arch(&lower[j]) == same
        });
        if let Some(j) = mine {
            ok[i] = false;
            why[i] = Some(format!(
                "{} is the {} one",
                files[j].name,
                arch_name(me.arch)
            ));
        }
    }
    // 5. One format of each release: the installer, else the smallest.
    let rank = |i: usize| (format_rank(&lower[i]), files[i].size_bytes, i);
    for i in 0..files.len() {
        if !ok[i] {
            continue;
        }
        let key = release_key(&lower[i]);
        let best = (0..files.len())
            .filter(|&j| ok[j] && release_key(&lower[j]) == key)
            .min_by_key(|&j| rank(j));
        if let Some(j) = best.filter(|&j| j != i) {
            ok[i] = false;
            why[i] = Some(format!("same as {} in another format", files[j].name));
        }
    }
    for (i, file) in files.iter_mut().enumerate() {
        file.suggested = ok[i];
        file.why = if ok[i] {
            Some(good_reason(&lower[i], &shapes, i, me))
        } else {
            why[i].take()
        };
    }
}

/// "newest, Windows 64-bit" and the like.
fn good_reason(lower: &str, shapes: &[(String, Vec<u64>)], i: usize, me: Computer) -> String {
    let mut parts = Vec::new();
    let versions = shapes.iter().filter(|s| s.0 == shapes[i].0).count();
    if versions > 1 {
        parts.push("newest".to_string());
    }
    match (os_of(lower), arch_of(lower)) {
        (Some(_), Some(_)) => parts.push(me.label()),
        (Some(os), None) => parts.push(os_name(os).to_string()),
        _ => {}
    }
    if parts.is_empty() {
        "suggested".to_string()
    } else {
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn versions_are_read_as_one_number_each() {
        assert_eq!(
            shape("hello-2.12.3.tar.gz"),
            ("hello-#.tar.gz".into(), vec![2, 12, 3])
        );
        assert_eq!(
            shape("7z2606-x64.exe"),
            ("#z#-x#.exe".into(), vec![7, 2606, 64])
        );
    }

    #[test]
    fn go_and_rust_style_arch_names_are_read() {
        assert_eq!(arch_of("gh_2.108.0_linux_386.deb"), Some(Arch::X86));
        assert_eq!(arch_of("gh_2.108.0_linux_armv6.tar.gz"), Some(Arch::Arm));
        assert_eq!(arch_of("tool-armel.deb"), Some(Arch::Arm));
        assert_eq!(arch_of("gh_2.108.0_linux_amd64.deb"), Some(Arch::X64));
        assert_eq!(
            arch_of("rg-riscv64gc-unknown-linux-gnu.tar.gz"),
            Some(Arch::Other)
        );
        assert_eq!(arch_of("tool_linux_loong64.tar.gz"), Some(Arch::Other));
        assert_eq!(
            arch_of("ripgrep-14.1.1-powerpc64-unknown-linux-gnu.tar.gz"),
            Some(Arch::Other)
        );
    }
}
