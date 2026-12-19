//! Which of a page's links are checked first. At most `MAX_CHECKS` are, so
//! the likeliest go first, told by their names alone: parts of a set, files
//! for this computer, files that name no computer, links that only talk
//! about a download, files for other computers, then torrents and checksums.
//! Of each kind, the newest version first. The page's order is kept in the
//! answer.

use super::names::{arch_of, never, os_of, release_key, shape, Computer, Version};
use super::parts::are_pieces;
use std::collections::{BTreeSet, HashMap};

/// Most parts checked for one page: a set cut short is useless, so parts
/// may go past the usual limit, up to this.
pub const MAX_PART_CHECKS: usize = 300;

/// What a link's name makes it, likeliest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Part,
    ThisComputer,
    AnyComputer,
    NoName,
    OtherComputer,
    Aside,
}

/// The links to check, by index and in page order: the likeliest `limit` of
/// them, or more when a set of parts needs it. `names` holds each link's
/// file name, if it shows one.
pub(super) fn likeliest(names: &[Option<String>], me: Computer, limit: usize) -> Vec<usize> {
    let lower: Vec<Option<String>> = names
        .iter()
        .map(|n| n.as_deref().map(str::to_ascii_lowercase))
        .collect();
    let kinds = kinds_of(&lower, me);
    let ages = ages_of(&lower, &kinds);
    let parts = kinds.iter().filter(|k| **k == Kind::Part).count();
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_key(|&i| (kinds[i], ages[i], i));
    order.truncate(limit.max(parts.min(MAX_PART_CHECKS)));
    order.sort_unstable();
    order
}

fn kinds_of(lower: &[Option<String>], me: Computer) -> Vec<Kind> {
    let pieces = are_pieces(lower);
    lower
        .iter()
        .zip(pieces)
        .map(|(name, is_piece)| match name {
            None => Kind::NoName,
            Some(_) if is_piece => Kind::Part,
            Some(name) => kind_of(name, me),
        })
        .collect()
}

fn kind_of(lower: &str, me: Computer) -> Kind {
    if lower.ends_with(".torrent") || never(lower).is_some() {
        return Kind::Aside;
    }
    let other_arch = arch_of(lower).is_some_and(|arch| arch != me.arch);
    match os_of(lower) {
        _ if other_arch => Kind::OtherComputer,
        Some(os) if os != me.os => Kind::OtherComputer,
        Some(_) => Kind::ThisComputer,
        None => Kind::AnyComputer,
    }
}

/// For each name, how many newer versions of the same file there are; parts
/// and links without a name have no age.
fn ages_of(lower: &[Option<String>], kinds: &[Kind]) -> Vec<usize> {
    let shapes: Vec<Option<(String, Version)>> = lower
        .iter()
        .zip(kinds)
        .map(|(name, kind)| match (name, kind) {
            (Some(name), kind) if *kind != Kind::Part => Some(shape(&release_key(name))),
            _ => None,
        })
        .collect();
    let mut versions: HashMap<(&str, Kind), BTreeSet<&Version>> = HashMap::new();
    for (found, kind) in shapes.iter().zip(kinds) {
        if let Some((shape, version)) = found {
            versions
                .entry((shape.as_str(), *kind))
                .or_default()
                .insert(version);
        }
    }
    let newest_first: HashMap<(&str, Kind), HashMap<&Version, usize>> = versions
        .into_iter()
        .map(|(key, set)| (key, set.into_iter().rev().zip(0..).collect()))
        .collect();
    shapes
        .iter()
        .zip(kinds)
        .map(|(found, kind)| {
            let (shape, version) = found.as_ref()?;
            newest_first
                .get(&(shape.as_str(), *kind))?
                .get(version)
                .copied()
        })
        .map(Option::unwrap_or_default)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::names::{Arch, Os};

    const WIN64: Computer = Computer {
        os: Os::Windows,
        arch: Arch::X64,
    };

    fn kept(names: &[&str], limit: usize) -> Vec<usize> {
        let names: Vec<Option<String>> = names
            .iter()
            .map(|n| (!n.is_empty()).then(|| n.to_string()))
            .collect();
        likeliest(&names, WIN64, limit)
    }

    #[test]
    fn everything_is_kept_in_page_order_when_it_fits() {
        assert_eq!(kept(&["b.dmg", "a.exe", ""], 3), [0, 1, 2]);
    }

    #[test]
    fn the_likeliest_kinds_come_first() {
        let names = [
            "app.exe.torrent",
            "app-macos.dmg",
            "",
            "manual.pdf",
            "app-setup.exe",
            "game.part1.rar",
        ];
        assert_eq!(kept(&names, 1), [5]);
        assert_eq!(kept(&names, 2), [4, 5]);
        assert_eq!(kept(&names, 3), [3, 4, 5]);
        assert_eq!(kept(&names, 4), [2, 3, 4, 5]);
        assert_eq!(kept(&names, 5), [1, 2, 3, 4, 5]);
    }

    /// Blender's folder: sorted as text, so 4.2.23 comes after 4.2.10.
    #[test]
    fn the_newest_version_comes_first() {
        let names = [
            "blender-4.2.1-windows-x64.msi",
            "blender-4.2.10-windows-x64.msi",
            "blender-4.2.23-windows-x64.msi",
            "blender-4.2.9-windows-x64.msi",
        ];
        assert_eq!(kept(&names, 1), [2]);
        assert_eq!(kept(&names, 2), [1, 2]);
    }

    #[test]
    fn the_newest_of_every_file_comes_before_older_ones() {
        let names = ["b-9.zip", "b-8.zip", "a-2.zip", "a-1.zip"];
        assert_eq!(kept(&names, 2), [0, 2]);
    }

    #[test]
    fn a_set_of_parts_is_never_cut_at_the_usual_limit() {
        let mut names: Vec<String> = (1..=150).map(|n| format!("game.part{n}.rar")).collect();
        names.push("other.zip".to_string());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(kept(&names, 100), (0..150).collect::<Vec<_>>());
    }

    #[test]
    fn the_first_volume_of_an_old_style_set_counts_as_a_part() {
        let names = ["game.r00", "game.r01", "setup.exe", "game.rar"];
        assert_eq!(kept(&names, 3), [0, 1, 3]);
    }

    #[test]
    fn even_parts_have_a_limit() {
        let names: Vec<String> = (1..=MAX_PART_CHECKS + 50)
            .map(|n| format!("game.part{n:04}.rar"))
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(kept(&names, 100).len(), MAX_PART_CHECKS);
    }
}
