//! Where the board goes between the in-game panels.
//!
//! On a desktop window or tablet the board is centred in the window with panels at its
//! sides and player bars above and below. A phone has no height to spare for bars, so
//! there the board fills the height and everything else moves to a column on its left.

use crate::core::GameMode;
use crate::ui::styles::Layout;
use bevy_egui::egui;

/// Width of the left column on a phone.
pub const COMPACT_SIDE_WIDTH: f32 = 224.0;
/// Width kept free on the right of a phone screen for the view and menu buttons.
pub const COMPACT_BUTTONS_WIDTH: f32 = 84.0;
/// The PGN replay's move list.
pub const REPLAY_LIST_WIDTH: f32 = 300.0;
pub const COMPACT_REPLAY_LIST_WIDTH: f32 = 200.0;
const COMPACT_BOTTOM_BAR: f32 = 56.0;
const COMPACT_EDGE: f32 = 6.0;

/// Space the panels take on each side of the board, in points.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reserved {
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
}

pub fn reserved(mode: GameMode, compact: bool) -> Reserved {
    match (mode, compact) {
        (GameMode::PgnReplay, true) => Reserved {
            left: 0.0,
            right: COMPACT_REPLAY_LIST_WIDTH,
            bottom: COMPACT_BOTTOM_BAR,
        },
        (GameMode::PgnReplay, false) => Reserved {
            right: REPLAY_LIST_WIDTH,
            ..Default::default()
        },
        (GameMode::Spectator, true) => Reserved {
            left: COMPACT_SIDE_WIDTH,
            right: COMPACT_BUTTONS_WIDTH,
            bottom: COMPACT_BOTTOM_BAR,
        },
        (_, true) => Reserved {
            left: COMPACT_SIDE_WIDTH,
            right: COMPACT_BUTTONS_WIDTH,
            bottom: 0.0,
        },
        (_, false) => Reserved {
            left: Layout::SIDE_PANEL_WIDTH,
            ..Default::default()
        },
    }
}

/// The 2D board's left edge, top edge and size within `available`. `bars` is the height of
/// the player bars, which a phone does not draw here.
pub fn place_2d(
    available: egui::Vec2,
    reserved: Reserved,
    bars: f32,
    compact: bool,
) -> (f32, f32, f32) {
    let free_width = (available.x - reserved.left - reserved.right).max(0.0);
    if compact {
        let free_height = (available.y - reserved.bottom - 2.0 * COMPACT_EDGE).max(0.0);
        let size = free_width.min(free_height);
        return (
            reserved.left + (free_width - size) / 2.0,
            COMPACT_EDGE + (free_height - size) / 2.0,
            size,
        );
    }
    let size = free_width.min((available.y - bars).max(0.0));
    // Centred in the window unless a panel is in the way.
    let furthest = (available.x - reserved.right - size).max(reserved.left);
    let left = ((available.x - size) / 2.0).clamp(reserved.left, furthest);
    (left, 0.0, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [GameMode; 4] = [
        GameMode::SinglePlayer,
        GameMode::OnlineMultiplayer,
        GameMode::Spectator,
        GameMode::PgnReplay,
    ];

    /// Phone screens in points, after the zoom, one with a camera cutout taken off.
    const PHONES: [(f32, f32); 5] = [
        (711.0, 400.0),
        (780.0, 360.0),
        (750.0, 360.0),
        (809.0, 364.0),
        (802.0, 357.0),
    ];

    #[test]
    fn a_phone_board_never_touches_the_panels_and_fills_the_height() {
        for (width, height) in PHONES {
            for mode in MODES {
                let r = reserved(mode, true);
                let (left, top, size) = place_2d(egui::vec2(width, height), r, 170.0, true);
                assert!(left >= r.left && left + size <= width - r.right + 0.01);
                assert!(top >= 0.0 && top + size <= height - r.bottom + 0.01);
            }
            let r = reserved(GameMode::SinglePlayer, true);
            let (_, _, size) = place_2d(egui::vec2(width, height), r, 170.0, true);
            assert!(size >= 0.93 * height, "{width}x{height}: {size}");
            // Every square is a comfortable finger target.
            assert!(size / 8.0 >= 40.0, "{width}x{height}: {size}");
        }
    }

    #[test]
    fn a_tablet_board_clears_the_side_panel() {
        // Open foldables, a 4:3 tablet and a 16:10 one, in points.
        for (width, height) in [
            (924.0, 833.0),
            (980.0, 945.0),
            (1292.0, 914.0),
            (1280.0, 800.0),
        ] {
            let r = reserved(GameMode::SinglePlayer, false);
            let (left, _, size) = place_2d(egui::vec2(width, height), r, 170.0, false);
            assert!(
                left >= r.left && left + size <= width + 0.01,
                "{width}x{height}"
            );
            assert!(size > 0.6 * height, "{width}x{height}: {size}");
        }
    }

    #[test]
    fn a_wide_desktop_window_keeps_the_board_centred() {
        for mode in MODES {
            let (left, top, size) = place_2d(
                egui::vec2(1280.0, 720.0),
                reserved(mode, false),
                170.0,
                false,
            );
            assert_eq!((left, top, size), (365.0, 0.0, 550.0));
        }
    }
}
