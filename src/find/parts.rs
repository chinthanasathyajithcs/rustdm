//! Numbered pieces of one big file, grouped into sets: `game.part01.rar`,
//! `Game Part 2.bin`, `archive.7z.001`, and the older `game.rar` + `game.r00`
//! or `game.zip` + `game.z01` volumes. A set says which numbers are missing.

use std::collections::BTreeMap;

/// Most digits a part number has (`part0001`).
const MAX_PART_DIGITS: usize = 4;

/// Where a file name sits in a set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The set's name: the file name with its number as `*`.
    pub set: String,
    pub number: u32,
    /// Old-style volumes: the `.rar` or `.zip` itself is number 0.
    pub starts_at_zero: bool,
}

/// One set of pieces in number order, and the numbers not found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set<T> {
    pub name: String,
    pub pieces: Vec<(u32, T)>,
    pub missing: Vec<u32>,
}

/// Items grouped into sets, and the items that belong to none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grouped<T> {
    pub sets: Vec<Set<T>>,
    pub singles: Vec<T>,
}

/// The set a file name belongs to, if it is a numbered piece. A plain `.rar`
/// or `.zip` is no piece by itself; `group` adds it to its volumes.
pub fn piece_of(name: &str) -> Option<Piece> {
    part_word(name)
        .or_else(|| three_digit(name))
        .or_else(|| old_volume(name))
}

/// For each name (lower case), whether it is a numbered piece or the plain
/// `.rar` or `.zip` of old-style volumes also in the list.
pub(super) fn are_pieces(names: &[Option<String>]) -> Vec<bool> {
    let known: Vec<String> = names.iter().flatten().cloned().collect();
    names
        .iter()
        .map(|name| {
            name.as_deref()
                .is_some_and(|n| piece_of(n).is_some() || volume_main(n, &known).is_some())
        })
        .collect()
}

/// Group `items` by their names' sets, keeping page order. The first item
/// with a number wins; a set needs two pieces, or one piece whose number
/// says others exist.
pub fn group<T>(items: Vec<T>, name_of: impl Fn(&T) -> &str) -> Grouped<T> {
    let mains: Vec<String> = items
        .iter()
        .map(|item| name_of(item).to_ascii_lowercase())
        .collect();
    let mut order: Vec<String> = Vec::new();
    let mut sets: BTreeMap<String, (bool, BTreeMap<u32, T>)> = BTreeMap::new();
    let mut singles = Vec::new();
    for item in items {
        let name = name_of(&item).to_string();
        let piece = piece_of(&name).or_else(|| volume_main(&name, &mains));
        let Some(piece) = piece else {
            singles.push(item);
            continue;
        };
        let key = piece.set.to_ascii_lowercase();
        if !sets.contains_key(&key) {
            order.push(piece.set.clone());
        }
        let entry = sets
            .entry(key)
            .or_insert_with(|| (piece.starts_at_zero, BTreeMap::new()));
        entry.1.entry(piece.number).or_insert(item);
    }
    let mut grouped = Grouped {
        sets: Vec::new(),
        singles,
    };
    for name in order {
        let Some((starts_at_zero, pieces)) = sets.remove(&name.to_ascii_lowercase()) else {
            continue;
        };
        let first = u32::from(!starts_at_zero);
        let last = pieces.keys().next_back().copied().unwrap_or(first);
        let missing = (first..=last).filter(|n| !pieces.contains_key(n)).collect();
        let lone_first = pieces.len() == 1 && last == first;
        let pieces: Vec<(u32, T)> = pieces.into_iter().collect();
        if lone_first {
            grouped
                .singles
                .extend(pieces.into_iter().map(|(_, item)| item));
        } else {
            grouped.sets.push(Set {
                name,
                pieces,
                missing,
            });
        }
    }
    grouped
}

/// `…part01.rar`, `… Part 2.bin`, `…-part3.zip`, `…_part.04.7z`.
fn part_word(name: &str) -> Option<Piece> {
    let lower = name.to_ascii_lowercase();
    let mut search = lower.len();
    while let Some(at) = lower[..search].rfind("part") {
        search = at;
        let before_ok = at == 0 || matches!(lower.as_bytes()[at - 1], b'.' | b'_' | b'-' | b' ');
        if !before_ok {
            continue;
        }
        let mut digits_at = at + "part".len();
        if matches!(
            lower.as_bytes().get(digits_at),
            Some(b'.' | b'_' | b'-' | b' ')
        ) {
            digits_at += 1;
        }
        let digits = leading_digits(&lower[digits_at..]);
        let after = digits_at + digits.len();
        let ends_well = after == lower.len() || lower.as_bytes()[after] == b'.';
        if digits.is_empty() || digits.len() > MAX_PART_DIGITS || !ends_well {
            continue;
        }
        return Some(Piece {
            set: format!("{}*{}", &name[..digits_at], &name[after..]),
            number: digits.parse().ok()?,
            starts_at_zero: false,
        });
    }
    None
}

/// `archive.7z.001`, `movie.mkv.012`.
fn three_digit(name: &str) -> Option<Piece> {
    let (stem, ending) = name.rsplit_once('.')?;
    if stem.is_empty() || ending.len() != 3 || !ending.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Piece {
        set: format!("{stem}.*"),
        number: ending.parse().ok()?,
        starts_at_zero: false,
    })
}

/// `game.r00` (after `game.rar`) and `game.z01` (before `game.zip`).
fn old_volume(name: &str) -> Option<Piece> {
    let (stem, ending) = name.rsplit_once('.')?;
    let lower = ending.to_ascii_lowercase();
    let (kind, digits) = lower.split_at_checked(1)?;
    if stem.is_empty() || digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    let (set, number) = match kind {
        // game.rar is the first volume, game.r00 the second.
        "r" => (format!("{stem}.rar + .r*"), n + 1),
        // game.z01 is the first volume; game.zip (number 0 here) the last.
        "z" => (format!("{stem}.zip + .z*"), n),
        _ => return None,
    };
    Some(Piece {
        set,
        number,
        starts_at_zero: true,
    })
}

/// A plain `game.rar` or `game.zip` whose numbered volumes are also listed
/// in `names` (lower case): it is number 0 of their set.
fn volume_main(name: &str, names: &[String]) -> Option<Piece> {
    let (stem, ending) = name.rsplit_once('.')?;
    let lower_stem = stem.to_ascii_lowercase();
    let (kind, set) = match ending.to_ascii_lowercase().as_str() {
        "rar" => ('r', format!("{stem}.rar + .r*")),
        "zip" => ('z', format!("{stem}.zip + .z*")),
        _ => return None,
    };
    let has_volumes = names.iter().any(|other| {
        old_volume(other).is_some()
            && other
                .rsplit_once('.')
                .is_some_and(|(s, e)| s == lower_stem && e.starts_with(kind))
    });
    has_volumes.then_some(Piece {
        set,
        number: 0,
        starts_at_zero: true,
    })
}

fn leading_digits(text: &str) -> &str {
    let end = text
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(text.len());
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(name: &str) -> Option<(String, u32)> {
        piece_of(name).map(|p| (p.set, p.number))
    }

    fn sets_of(names: &[&str]) -> Grouped<String> {
        group(names.iter().map(|n| n.to_string()).collect(), |n| {
            n.as_str()
        })
    }

    #[test]
    fn the_part_word_in_its_usual_spellings() {
        assert_eq!(piece("game.part01.rar"), Some(("game.part*.rar".into(), 1)));
        assert_eq!(
            piece("Game Part 2.bin"),
            Some(("Game Part *.bin".into(), 2))
        );
        assert_eq!(piece("game-part3.zip"), Some(("game-part*.zip".into(), 3)));
        assert_eq!(piece("game_part.04.7z"), Some(("game_part.*.7z".into(), 4)));
        assert_eq!(
            piece("Movie.PART10.mkv"),
            Some(("Movie.PART*.mkv".into(), 10))
        );
    }

    #[test]
    fn words_that_only_contain_part_are_not_parts() {
        assert_eq!(piece("department2.pdf"), None);
        assert_eq!(piece("party.zip"), None);
        assert_eq!(piece("counterpart1x.rar"), None);
        assert_eq!(piece("part12345.rar"), None, "too many digits");
    }

    #[test]
    fn three_digit_endings_and_old_volumes() {
        assert_eq!(piece("archive.7z.001"), Some(("archive.7z.*".into(), 1)));
        assert_eq!(piece("game.r00"), Some(("game.rar + .r*".into(), 1)));
        assert_eq!(piece("game.z02"), Some(("game.zip + .z*".into(), 2)));
        assert_eq!(piece("game.rar"), None, "a plain rar alone is no piece");
        assert_eq!(piece(".001"), None);
    }

    #[test]
    fn a_set_lists_its_pieces_in_order_and_the_missing_numbers() {
        let g = sets_of(&[
            "game.part03.rar",
            "game.part01.rar",
            "readme.txt",
            "game.part05.rar",
        ]);
        assert_eq!(g.sets.len(), 1);
        let set = &g.sets[0];
        assert_eq!(set.name, "game.part*.rar");
        let numbers: Vec<u32> = set.pieces.iter().map(|(n, _)| *n).collect();
        assert_eq!(numbers, [1, 3, 5]);
        assert_eq!(set.missing, [2, 4]);
        assert_eq!(g.singles, ["readme.txt"]);
    }

    #[test]
    fn old_rar_volumes_take_in_the_plain_rar() {
        let g = sets_of(&["game.rar", "game.r00", "game.r01", "other.rar"]);
        assert_eq!(g.sets.len(), 1);
        assert_eq!(g.sets[0].name, "game.rar + .r*");
        assert_eq!(g.sets[0].pieces.len(), 3);
        assert!(g.sets[0].missing.is_empty());
        assert_eq!(
            g.singles,
            ["other.rar"],
            "a rar without volumes stays single"
        );
    }

    #[test]
    fn a_split_zip_without_its_zip_misses_number_zero() {
        let g = sets_of(&["game.z01", "game.z02"]);
        assert_eq!(g.sets[0].missing, [0]);
    }

    #[test]
    fn the_first_of_two_same_numbers_wins() {
        let items = vec![
            ("game.part1.rar".to_string(), "mirror A"),
            ("game.part1.rar".to_string(), "mirror B"),
            ("game.part2.rar".to_string(), "mirror A"),
        ];
        let g = group(items, |(name, _)| name.as_str());
        assert_eq!(g.sets[0].pieces[0].1 .1, "mirror A");
        assert_eq!(g.sets[0].pieces.len(), 2);
    }

    #[test]
    fn a_lone_first_part_stays_single_but_a_lone_later_part_is_a_set() {
        let g = sets_of(&["song.part1.mp3"]);
        assert!(g.sets.is_empty());
        assert_eq!(g.singles, ["song.part1.mp3"]);
        let g = sets_of(&["game.part3.rar"]);
        assert_eq!(g.sets[0].missing, [1, 2]);
    }

    #[test]
    fn sets_keep_page_order_and_ignore_case_for_matching() {
        let g = sets_of(&["b.part1.rar", "A.7z.001", "B.PART2.RAR", "a.7z.002"]);
        let names: Vec<&str> = g.sets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["b.part*.rar", "A.7z.*"]);
        assert!(g.sets.iter().all(|s| s.pieces.len() == 2));
    }
}
