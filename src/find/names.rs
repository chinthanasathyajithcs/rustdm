//! What a file's name says: which computer it is for, its version, its
//! format, and whether it is something nobody picks by itself (a checksum, a
//! patch, source code).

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

    pub(super) fn label(self) -> String {
        format!("{} {}", os_name(self.os), arch_name(self.arch))
    }
}

pub(super) fn os_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "Windows",
        Os::Linux => "Linux",
        Os::Mac => "Mac",
        Os::Android => "Android",
    }
}

pub(super) fn arch_name(arch: Arch) -> &'static str {
    match arch {
        Arch::X64 => "64-bit",
        Arch::Arm64 => "ARM 64-bit",
        Arch::X86 => "32-bit",
        Arch::Arm => "ARM",
        Arch::Other => "another kind of computer",
    }
}

/// The words of a name: split at anything that is not a letter or digit.
pub(super) fn words(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

pub(super) fn os_of(lower: &str) -> Option<Os> {
    // A disc image is written to a stick on any computer, even Ubuntu's.
    if lower.ends_with(".iso") || lower.ends_with(".img") {
        return None;
    }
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

pub(super) fn arch_of(lower: &str) -> Option<Arch> {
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
pub(super) fn never(lower: &str) -> Option<&'static str> {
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

/// The numbers in a name, each run on its own: `[[4, 2, 1], [64]]`.
pub(super) type Version = Vec<Vec<u64>>;

/// The name with each version-like run of digits (`2.12.3`, `2606`) as `#`,
/// and the numbers found, each run on its own (so 4.2.1 is newer than 4.2
/// whatever follows), for "same thing, another version".
pub(super) fn shape(lower: &str) -> (String, Version) {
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
        numbers.push(run.split('.').filter_map(|n| n.parse().ok()).collect());
        out.push('#');
    }
    (out, numbers)
}

/// Whether the name says alpha, beta, release candidate or nightly, also as
/// Python writes it (`3.15.0b1`).
pub(super) fn is_test_version(lower: &str) -> bool {
    words(lower).into_iter().any(|word| {
        let stem = word.trim_end_matches(|c: char| c.is_ascii_digit());
        let marker = stem.trim_start_matches(|c: char| c.is_ascii_digit());
        match marker {
            "alpha" | "beta" | "rc" | "nightly" => true,
            "a" | "b" => marker.len() < stem.len() && stem.len() < word.len(),
            _ => false,
        }
    })
}

/// The name without its arch word, so `7z2606-x64.exe` and `7z2606.exe`
/// read as one release.
pub(super) fn without_arch(lower: &str) -> String {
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

pub(super) fn is_archive(lower: &str) -> bool {
    [
        ".zip", ".7z", ".rar", ".tar", ".gz", ".xz", ".bz2", ".zst", ".tgz",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// The name without the format it comes in: `.tar.gz`, `.tar.xz`, `.zip`,
/// `.7z`, `.exe`, `.msi`, `.msix`.
pub(super) fn release_key(lower: &str) -> String {
    const FORMATS: [&str; 11] = [
        ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".zip", ".7z", ".exe", ".msi",
        ".msix", ".rar",
    ];
    for f in FORMATS {
        if let Some(stem) = lower.strip_suffix(f) {
            return stem.to_string();
        }
    }
    lower.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_as_one_number_each() {
        assert_eq!(
            shape("hello-2.12.3.tar.gz"),
            ("hello-#.tar.gz".into(), vec![vec![2, 12, 3]])
        );
        assert_eq!(
            shape("7z2606-x64.exe"),
            ("#z#-x#.exe".into(), vec![vec![7], vec![2606], vec![64]])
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

    #[test]
    fn a_longer_version_is_newer_whatever_number_follows_it() {
        assert!(shape("app-4.2.1-x64.exe").1 > shape("app-4.2-x64.exe").1);
    }

    #[test]
    fn test_versions_are_told_from_stable_ones() {
        for name in [
            "gimp-3.2.0-rc1-x86_64.dmg",
            "python-3.15.0b1-amd64.exe",
            "node-v27.0.0-alpha.0.4.0.tar.gz",
            "tool-nightly.zip",
        ] {
            assert!(is_test_version(name), "{name}");
        }
        for name in ["python-3.15.0-amd64.exe", "alphabet-1.0.zip", "arch.iso"] {
            assert!(!is_test_version(name), "{name}");
        }
    }
}
