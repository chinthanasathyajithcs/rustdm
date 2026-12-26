//! rustdm's name and its crab in chrome, as on the banner and the icon. Each
//! character cell shows two square dots, one above the other.

use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::Frame;

/// Dots from top to bottom: two for each row of the terminal.
const DOTS: usize = 14;
pub const ROWS: u16 = DOTS as u16 / 2;
/// Empty columns between the crab and the name.
const GAP: u16 = 3;

/// `#` metal, `+` a softened corner, `o` an eye's rim, `*` the light in it,
/// `|` a stalk.
const CRAB: [&str; DOTS] = [
    "....oo......oo....",
    "...o*.o....o*.o...",
    "...o..o....o..o...",
    "....oo......oo....",
    ".....|......|.....",
    "....+########+....",
    "..+####....####+..",
    ".######....######.",
    "+###..........###+",
    "#####........#####",
    "+#####......#####+",
    ".######....######.",
    "..+#####..#####+..",
    "....+########+....",
];
const NAME: [&str; DOTS] = [
    "........................................###.................",
    "............................###.........###.................",
    "............................###.........###.................",
    "............................###.........###.................",
    "###.+##.###...###.+######+.######.+####+###..###.+###+.+###+",
    "#######.###...###.########.######.#########..###############",
    "#######.###...###.###..###..###...####.####..####.#####.####",
    "####....###...###.###.......###...###...###..###...###...###",
    "###.....###...###.#######+..###...###...###..###...###...###",
    "###.....###...###.+#######..###...###...###..###...###...###",
    "###.....###...###......###..###...###...###..###...###...###",
    "###.....####.####.###..###..###+..####.####..###...###...###",
    "###.....#########.########..#####.#########..###...###...###",
    "###.....+####+###.+######+..+####.+####+###..###...###...###",
];
/// How bright each line of dots is: light above and below, and the dark line
/// of the horizon that makes it look like chrome.
const NAME_SHINE: [u8; DOTS] = [
    255, 255, 252, 248, 244, 234, 218, 188, 142, 172, 208, 232, 246, 252,
];
const CRAB_SHINE: [u8; DOTS] = [
    236, 214, 190, 166, 140, 255, 242, 224, 198, 148, 184, 202, 180, 142,
];
/// How much of the light a softened corner keeps, in percent.
const SOFT_PERCENT: u16 = 45;
const STALK: u8 = 140;

/// Draw the logo at the top left of `area`: the crab and the name, or only
/// the name where both don't fit. Returns false when neither does.
pub fn render_logo(frame: &mut Frame, area: Rect) -> bool {
    let (crab, name) = (width(&CRAB), width(&NAME));
    if area.height < ROWS || area.width < name {
        return false;
    }
    let both = crab + GAP + name;
    let mut x = area.x;
    if area.width >= both {
        draw(frame, x, area.y, &CRAB, &CRAB_SHINE);
        x += crab + GAP;
    }
    draw(frame, x, area.y, &NAME, &NAME_SHINE);
    true
}

fn width(drawing: &[&str; DOTS]) -> u16 {
    drawing[0].len() as u16
}

/// The brightness of one dot, or `None` where the drawing is empty.
fn dot(drawing: &[&str; DOTS], shine: &[u8; DOTS], x: usize, y: usize) -> Option<u8> {
    let soft = |light: u8| (u16::from(light) * SOFT_PERCENT / 100) as u8;
    match drawing[y].as_bytes().get(x)? {
        b'#' | b'o' => Some(shine[y]),
        b'+' => Some(soft(shine[y])),
        b'*' => Some(u8::MAX),
        b'|' => Some(STALK),
        _ => None,
    }
}

fn draw(frame: &mut Frame, left: u16, top: u16, drawing: &[&str; DOTS], shine: &[u8; DOTS]) {
    let buffer = frame.buffer_mut();
    for row in 0..ROWS {
        for column in 0..width(drawing) {
            let at = |y: u16| dot(drawing, shine, usize::from(column), usize::from(y));
            let Some(cell) = buffer.cell_mut((left + column, top + row)) else {
                continue;
            };
            // Only these three blocks: every Windows console font has them.
            match (at(row * 2), at(row * 2 + 1)) {
                (None, None) => {}
                (Some(upper), None) => {
                    cell.set_char('▀').set_fg(theme::chrome(upper));
                }
                (None, Some(lower)) => {
                    cell.set_char('▄').set_fg(theme::chrome(lower));
                }
                (Some(upper), Some(lower)) if upper == lower => {
                    cell.set_char('█').set_fg(theme::chrome(upper));
                }
                (Some(upper), Some(lower)) => {
                    cell.set_char('▄')
                        .set_fg(theme::chrome(lower))
                        .set_bg(theme::chrome(upper));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::test_support::screen_text;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn drawn(width: u16, height: u16) -> (bool, String) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut fits = false;
        terminal.draw(|f| fits = render_logo(f, f.area())).unwrap();
        (fits, screen_text(&terminal))
    }

    #[test]
    fn every_line_of_a_drawing_is_as_wide_as_the_first() {
        for drawing in [&CRAB, &NAME] {
            assert!(drawing.iter().all(|l| l.len() == drawing[0].len()));
        }
    }

    #[test]
    fn the_crab_is_left_out_first_and_then_the_name() {
        let widest_line = |text: &str| {
            let ends = text.lines().map(|l| l.trim_end().chars().count());
            ends.max().unwrap_or(0)
        };
        assert_eq!(widest_line(&drawn(100, 10).1), 81);
        assert_eq!(widest_line(&drawn(80, 10).1), 60);
        for (width, height) in [(59, 10), (100, 6), (1, 1)] {
            let (fits, text) = drawn(width, height);
            assert!(!fits && text.trim().is_empty(), "{width}x{height}: {text}");
        }
    }

    #[test]
    fn only_blocks_every_windows_console_font_has() {
        let (_, text) = drawn(100, 10);
        assert!(text.contains('█'));
        let odd: Vec<char> = text.chars().filter(|c| !" \n▀▄█".contains(*c)).collect();
        assert!(odd.is_empty(), "{odd:?}");
    }
}
