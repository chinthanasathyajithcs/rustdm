//! Every colour and style the TUI draws with: the Silver look, flat greys
//! with white as the accent and red only for problems, to match the metal
//! extension. Colours are 24-bit, so they look the same in every terminal that
//! has true colour (the Windows console has since Windows 10). Plain text keeps
//! the terminal's own colour and nothing paints the background.

use crate::ipc::protocol::DownloadStatus;
use ratatui::style::{Color, Modifier, Style};

/// The Silver palette. Styles below are built only from these.
pub mod palette {
    use ratatui::style::Color;

    /// The accent: the badge, progress, the active status.
    pub const SILVER: Color = Color::Rgb(0xf2, 0xf2, 0xf2);
    /// Finished parts of the segment map.
    pub const STEEL: Color = Color::Rgb(0xa0, 0xa0, 0xa0);
    /// Where connections are writing.
    pub const GLINT: Color = Color::Rgb(0xff, 0xff, 0xff);
    /// The speed graph.
    pub const GRAPHITE: Color = Color::Rgb(0x9a, 0x9a, 0x9a);
    /// Text on a silver background.
    pub const ON_SILVER: Color = Color::Rgb(0x11, 0x11, 0x11);
    pub const BRIGHT: Color = Color::Rgb(0xf2, 0xf2, 0xf2);
    pub const STONE: Color = Color::Rgb(0xb8, 0xb8, 0xb8);
    pub const MUTED: Color = Color::Rgb(0x8e, 0x8e, 0x8e);
    pub const FAINT: Color = Color::Rgb(0x76, 0x76, 0x76);
    pub const DUSK: Color = Color::Rgb(0x5a, 0x5a, 0x5a);
    /// Panel borders.
    pub const FRAME: Color = Color::Rgb(0x4a, 0x4a, 0x4a);
    /// Borders that should recede further.
    pub const RULE: Color = Color::Rgb(0x36, 0x36, 0x36);
    /// The empty part of a progress bar.
    pub const TRACK: Color = Color::Rgb(0x30, 0x30, 0x30);
    /// Missing parts of the segment map.
    pub const HOLLOW: Color = Color::Rgb(0x26, 0x26, 0x26);
    pub const BUTTON_BG: Color = Color::Rgb(0x2a, 0x2a, 0x2a);
    pub const QUIT_BG: Color = Color::Rgb(0x1e, 0x1e, 0x1e);
    pub const FIELD_BG: Color = Color::Rgb(0x1d, 0x1d, 0x1d);
    pub const SELECTED_BG: Color = Color::Rgb(0x2e, 0x2e, 0x2e);
    /// Finished downloads and prompts.
    pub const PALE: Color = Color::Rgb(0xd6, 0xd6, 0xd6);
    /// A download that stopped getting data: a problem, but a quieter one.
    pub const DULL_RED: Color = Color::Rgb(0xc9, 0x7a, 0x74);
    /// Problems.
    pub const RED: Color = Color::Rgb(0xec, 0x6a, 0x5e);
    /// Claude's badge and retrying downloads.
    pub const PEWTER: Color = Color::Rgb(0xbd, 0xbd, 0xbd);

    /// Every colour above.
    pub const ALL: [Color; 22] = [
        SILVER,
        STEEL,
        GLINT,
        GRAPHITE,
        ON_SILVER,
        BRIGHT,
        STONE,
        MUTED,
        FAINT,
        DUSK,
        FRAME,
        RULE,
        TRACK,
        HOLLOW,
        BUTTON_BG,
        QUIT_BG,
        FIELD_BG,
        SELECTED_BG,
        PALE,
        DULL_RED,
        RED,
        PEWTER,
    ];
}

use palette::*;

const fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

const fn bold(color: Color) -> Style {
    Style::new().fg(color).add_modifier(Modifier::BOLD)
}

/// A shade of the logo's chrome, from 0 (black) to 255 (white).
pub const fn chrome(light: u8) -> Color {
    Color::Rgb(light, light, light)
}

/// The `rustdm` badge.
pub const BRAND: Style = Style::new()
    .fg(ON_SILVER)
    .bg(SILVER)
    .add_modifier(Modifier::BOLD);
/// The badge on downloads Claude added.
pub const AI_BADGE: Style = Style::new()
    .fg(ON_SILVER)
    .bg(PEWTER)
    .add_modifier(Modifier::BOLD);
/// Highlights: total speed, dialog borders, Help's keys.
pub const ACCENT: Style = fg(SILVER);
/// The screen being shown, in the header.
pub const CURRENT: Style = bold(SILVER);
/// The tab being shown above the table.
pub const TAB_SELECTED: Style = bold(SILVER).add_modifier(Modifier::UNDERLINED);
/// Labels and secondary text.
pub const MUTED: Style = fg(palette::MUTED);
/// Hints and separators that should recede.
pub const DIM: Style = fg(FAINT);
/// Borders of panels that are not the focus: the table, the logs.
pub const FRAME: Style = fg(RULE);
/// The border of the details pane.
pub const PANEL: Style = fg(palette::FRAME);
/// A panel's title.
pub const PANEL_TITLE: Style = bold(BRIGHT);
pub const ERROR: Style = fg(RED);
pub const SUCCESS: Style = fg(PALE);
/// Something in progress: an active connection.
pub const WORKING: Style = fg(SILVER);
/// The filled part of a progress bar.
pub const BAR: Style = fg(SILVER);
/// The empty part of a progress bar.
pub const BAR_TRACK: Style = fg(TRACK);
pub const SEGMENT_DONE: Style = fg(STEEL);
pub const SEGMENT_PARTIAL: Style = fg(SILVER);
/// Where a connection is writing.
pub const SEGMENT_CURSOR: Style = fg(GLINT);
pub const SEGMENT_MISSING: Style = fg(HOLLOW);
pub const GRAPH: Style = fg(GRAPHITE);
/// A key in the footer, before what it does.
pub const KEY: Style = bold(STONE);
pub const TABLE_HEADER: Style = bold(palette::MUTED);
pub const SELECTED_ROW: Style = Style::new()
    .fg(BRIGHT)
    .bg(SELECTED_BG)
    .add_modifier(Modifier::BOLD);
pub const BUTTON: Style = Style::new().fg(STONE).bg(BUTTON_BG);
pub const BUTTON_ADD: Style = Style::new().fg(ON_SILVER).bg(SILVER);
pub const BUTTON_QUIT: Style = Style::new().fg(palette::MUTED).bg(QUIT_BG);
/// A text field that does not have the cursor.
pub const FIELD: Style = Style::new().fg(STONE).bg(FIELD_BG);
/// The text field being typed in.
pub const FIELD_FOCUSED: Style = Style::new().fg(BRIGHT).bg(BUTTON_BG);
/// Laid over the screen behind an open dialog.
pub const BEHIND_DIALOG: Style = Style::new().add_modifier(Modifier::DIM);
/// A prompt waiting for input.
pub const PROMPT: Style = bold(PALE);
/// A question that needs an answer before anything else happens.
pub const CONFIRM: Style = bold(SILVER);
/// An active download that has had no data for a while.
pub const STALLED: Style = fg(DULL_RED);

pub fn status_style(status: DownloadStatus) -> Style {
    match status {
        DownloadStatus::Active => fg(SILVER),
        DownloadStatus::Queued => fg(STONE),
        DownloadStatus::Pausing | DownloadStatus::Paused => fg(FAINT),
        DownloadStatus::Retrying => fg(PEWTER),
        DownloadStatus::Completed => fg(PALE),
        DownloadStatus::Failed => fg(RED),
        DownloadStatus::Cancelled => fg(DUSK),
        // Waiting for the user, so it stands out from the downloads that run alone.
        DownloadStatus::Choosing | DownloadStatus::Waiting => CONFIRM,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_is_grey_except_the_two_reds() {
        for colour in palette::ALL {
            let Color::Rgb(r, g, b) = colour else {
                panic!("{colour:?} is not a 24-bit colour");
            };
            if colour == RED || colour == DULL_RED {
                assert!(r > g && r > b, "{colour:?} is a red");
            } else {
                assert!(r == g && g == b, "{colour:?} is a grey");
            }
        }
    }

    #[test]
    fn choosing_is_bold_silver_so_it_reads_as_needing_you() {
        let style = status_style(DownloadStatus::Choosing);
        assert_eq!(style.fg, Some(SILVER));
        assert!(style.add_modifier.contains(Modifier::BOLD));
        assert_ne!(style, status_style(DownloadStatus::Active));
    }

    #[test]
    fn every_status_has_its_own_colour_except_the_two_kinds_of_pause() {
        let all = [
            DownloadStatus::Queued,
            DownloadStatus::Active,
            DownloadStatus::Paused,
            DownloadStatus::Retrying,
            DownloadStatus::Completed,
            DownloadStatus::Failed,
            DownloadStatus::Cancelled,
            DownloadStatus::Choosing,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(status_style(*a), status_style(*b), "{a:?} and {b:?}");
            }
        }
        assert_eq!(
            status_style(DownloadStatus::Pausing),
            status_style(DownloadStatus::Paused)
        );
        assert_ne!(STALLED, status_style(DownloadStatus::Active));
    }
}
