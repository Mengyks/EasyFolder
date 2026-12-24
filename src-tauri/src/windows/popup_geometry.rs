//! Pure popup window geometry (docs/06 §2.3 / §2.4, docs/02 §6).
//! All inputs/outputs are DIP unless a field name ends in `_px`.

use crate::core::model::{
    DEFAULT_POPUP_HEIGHT, DEFAULT_POPUP_WIDTH, MIN_POPUP_HEIGHT, MIN_POPUP_WIDTH,
};

pub const POPUP_TILE_GAP_DIP: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub width_px: u32,
    pub height_px: u32,
    pub scale: f64,
}

impl WorkArea {
    pub fn right(&self) -> i32 {
        self.left + self.width_px as i32
    }
    pub fn bottom(&self) -> i32 {
        self.top + self.height_px as i32
    }
    pub fn scale(&self) -> f64 {
        if self.scale > 0.0 && self.scale.is_finite() {
            self.scale
        } else {
            1.0
        }
    }
    pub fn width_dip(&self) -> f64 {
        self.width_px as f64 / self.scale()
    }
    pub fn height_dip(&self) -> f64 {
        self.height_px as f64 / self.scale()
    }
}

/// Tile top-left in DIP relative to its monitor work area (from M2 `tile_rect`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileAnchor {
    pub x_dip: f64,
    pub y_dip: f64,
    /// Icon height in DIP (phase 2: equals the desktop imageSize, a square).
    pub height_dip: f64,
}

/// Clamps the requested popup size (DIP) to `[320, workWidth] × [260, workHeight]`.
/// Invalid values fall back to the default 400×340 first.
pub fn clamp_popup_size_dip(desired_w: f64, desired_h: f64, work: &WorkArea) -> (f64, f64) {
    let w = if desired_w.is_finite() && desired_w > 0.0 {
        desired_w
    } else {
        DEFAULT_POPUP_WIDTH
    };
    let h = if desired_h.is_finite() && desired_h > 0.0 {
        desired_h
    } else {
        DEFAULT_POPUP_HEIGHT
    };
    let max_w = work.width_dip().max(MIN_POPUP_WIDTH);
    let max_h = work.height_dip().max(MIN_POPUP_HEIGHT);
    (
        w.clamp(MIN_POPUP_WIDTH, max_w),
        h.clamp(MIN_POPUP_HEIGHT, max_h),
    )
}

/// Converts a DIP size to physical pixels, rounding to nearest and keeping ≥ 1 px.
pub fn dip_to_px(size_dip: (f64, f64), work: &WorkArea) -> (u32, u32) {
    let s = work.scale();
    (
        ((size_dip.0 * s).round() as i64).max(1) as u32,
        ((size_dip.1 * s).round() as i64).max(1) as u32,
    )
}

/// Computes the popup top-left in physical screen pixels.
/// - With a tile anchor: below the tile 8 DIP, aligned to the tile's left edge;
///   flips above the tile when it would exceed the work area; horizontally clamped.
/// - Without an anchor: centered in the work area.
pub fn compute_popup_position(
    anchor: Option<TileAnchor>,
    popup_px: (u32, u32),
    work: &WorkArea,
) -> (i32, i32) {
    let pw = popup_px.0 as i32;
    let ph = popup_px.1 as i32;
    let max_x = (work.right() - pw).max(work.left);
    let max_y = (work.bottom() - ph).max(work.top);

    if let Some(anchor) = anchor {
        let s = work.scale();
        let tile_left = work.left + (anchor.x_dip * s).round() as i32;
        let tile_top = work.top + (anchor.y_dip * s).round() as i32;
        let tile_h = (anchor.height_dip * s).round() as i32;
        let gap = (POPUP_TILE_GAP_DIP * s).round() as i32;

        let x = tile_left.clamp(work.left, max_x);
        let below = tile_top + tile_h + gap;
        let y = if below + ph <= work.bottom() {
            below
        } else {
            tile_top - gap - ph
        };
        let y = y.clamp(work.top, max_y);
        (x, y)
    } else {
        let x = work.left + ((work.width_px as i32 - pw) / 2).max(0);
        let y = work.top + ((work.height_px as i32 - ph) / 2).max(0);
        (x.clamp(work.left, max_x), y.clamp(work.top, max_y))
    }
}

/// Clamps a saved physical window rectangle into the work area (used when
/// restoring from maximize after display layout changes).
pub fn clamp_window_rect(rect: (i32, i32, u32, u32), work: &WorkArea) -> (i32, i32, u32, u32) {
    let w = rect.2.min(work.width_px).max(1);
    let h = rect.3.min(work.height_px).max(1);
    let x = rect
        .0
        .clamp(work.left, (work.right() - w as i32).max(work.left));
    let y = rect
        .1
        .clamp(work.top, (work.bottom() - h as i32).max(work.top));
    (x, y, w, h)
}

/// Full-work-area rectangle for a maximized popup.
pub fn maximized_rect(work: &WorkArea) -> (i32, i32, u32, u32) {
    (work.left, work.top, work.width_px, work.height_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_100() -> WorkArea {
        WorkArea {
            left: 0,
            top: 0,
            width_px: 1920,
            height_px: 1040,
            scale: 1.0,
        }
    }

    #[test]
    fn size_clamps_between_min_and_work_area() {
        let w = work_100();
        assert_eq!(clamp_popup_size_dip(100.0, 50.0, &w), (320.0, 260.0));
        assert_eq!(clamp_popup_size_dip(5000.0, 5000.0, &w), (1920.0, 1040.0));
        assert_eq!(clamp_popup_size_dip(400.0, 340.0, &w), (400.0, 340.0));
        // Invalid falls back to defaults first, then clamps.
        assert_eq!(clamp_popup_size_dip(f64::NAN, 0.0, &w), (400.0, 340.0));
        // Tiny work area keeps minimum sizes rather than zero.
        let tiny = WorkArea { left: 0, top: 0, width_px: 200, height_px: 150, scale: 1.0 };
        assert_eq!(clamp_popup_size_dip(400.0, 340.0, &tiny), (320.0, 260.0));
    }

    #[test]
    fn tile_anchor_places_below_aligned_left() {
        let w = work_100();
        let (x, y) = compute_popup_position(
            Some(TileAnchor { x_dip: 100.0, y_dip: 100.0, height_dip: 116.0 }),
            (400, 340),
            &w,
        );
        assert_eq!(x, 100);
        assert_eq!(y, 100 + 116 + 8);
    }

    #[test]
    fn flips_above_when_not_enough_space_below() {
        let w = work_100();
        // Tile near the bottom: below would exceed the work area.
        let (_, y) = compute_popup_position(
            Some(TileAnchor { x_dip: 100.0, y_dip: 900.0, height_dip: 116.0 }),
            (400, 340),
            &w,
        );
        assert_eq!(y, 900 - 8 - 340);
        // And stays inside the work area.
        assert!(y >= 0);
    }

    #[test]
    fn clamps_horizontally_within_work_area() {
        let w = WorkArea { left: 1920, top: 0, width_px: 1280, height_px: 720, scale: 1.0 };
        // Tile near the right edge: popup left would overflow -> clamp to right edge.
        let (x, y) = compute_popup_position(
            Some(TileAnchor { x_dip: 1100.0, y_dip: 40.0, height_dip: 116.0 }),
            (400, 340),
            &w,
        );
        assert_eq!(x, 1920 + 1280 - 400);
        assert_eq!(y, 40 + 116 + 8);
        // Tile left of work area (temporary clamped tile should already be inside) still clamps.
        let (x2, _) = compute_popup_position(
            Some(TileAnchor { x_dip: -50.0, y_dip: 40.0, height_dip: 116.0 }),
            (400, 340),
            &w,
        );
        assert_eq!(x2, 1920);
    }

    #[test]
    fn centered_fallback_when_no_anchor() {
        let w = work_100();
        let (x, y) = compute_popup_position(None, (400, 340), &w);
        assert_eq!(x, (1920 - 400) / 2);
        assert_eq!(y, (1040 - 340) / 2);
        // Popup larger than work area is pinned to top-left.
        let (x2, y2) = compute_popup_position(None, (3000, 2000), &w);
        assert_eq!((x2, y2), (0, 0));
    }

    #[test]
    fn scaled_geometry_at_200_percent() {
        let w = WorkArea { left: 0, top: 0, width_px: 2560, height_px: 1504, scale: 2.0 };
        assert_eq!(w.width_dip(), 1280.0);
        assert_eq!(w.height_dip(), 752.0);
        let size_dip = clamp_popup_size_dip(400.0, 340.0, &w);
        assert_eq!(size_dip, (400.0, 340.0));
        let px = dip_to_px(size_dip, &w);
        assert_eq!(px, (800, 680));
        // Tile at DIP (640, 176) → physical (1280, 352); popup below by 16 px gap.
        let (x, y) = compute_popup_position(Some(TileAnchor { x_dip: 640.0, y_dip: 176.0, height_dip: 116.0 }), px, &w);
        assert_eq!(x, 1280);
        assert_eq!(y, 352 + 232 + 16);
        // Work area clamp: popup 800x680 at tile near bottom flips above.
        let (_, y2) = compute_popup_position(Some(TileAnchor { x_dip: 640.0, y_dip: 500.0, height_dip: 116.0 }), px, &w);
        // Below: 1000+232+16+680 = 1928 > 1504 -> above: 1000-16-680 = 304
        assert_eq!(y2, 304);
    }

    #[test]
    fn restore_and_maximize_rectangles() {
        let w = work_100();
        assert_eq!(maximized_rect(&w), (0, 0, 1920, 1040));
        // Rectangle partially off-screen is clamped back inside.
        let clamped = clamp_window_rect((1800, 900, 400, 340), &w);
        assert_eq!(clamped, (1520, 700, 400, 340));
        // Oversized rect clamps to work area.
        assert_eq!(clamp_window_rect((0, 50, 5000, 5000), &w), (0, 0, 1920, 1040));
    }
}
