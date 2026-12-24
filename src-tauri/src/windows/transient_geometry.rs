//! Pure geometry for M4 transient windows (rename / toast) — docs/07 §6.1 / §8.2.
//! All inputs/outputs are DIP unless a field name ends in `_px`.

use crate::core::model::{MonitorWorkArea, Rect};
use crate::windows::popup_geometry::WorkArea;

pub const TRANSIENT_GAP_DIP: f64 = 8.0;
pub const TOAST_CORNER_MARGIN_DIP: f64 = 16.0;

/// A tile (or any anchored item) rectangle in DIP relative to its monitor work area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectAnchor {
    pub x_dip: f64,
    pub y_dip: f64,
    pub width_dip: f64,
    pub height_dip: f64,
}

/// Physical window rectangle (screen coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowBox {
    pub x: i32,
    pub y: i32,
    pub width_px: u32,
    pub height_px: u32,
}

/// Converts M2 `MonitorWorkArea` (physical work-area origin, DIP size, scale)
/// into the shared `WorkArea` representation used by geometry helpers.
pub fn work_area_from_monitor(wa: &MonitorWorkArea) -> WorkArea {
    let scale = if wa.scale > 0.0 && wa.scale.is_finite() {
        wa.scale
    } else {
        1.0
    };
    WorkArea {
        left: wa.x,
        top: wa.y,
        width_px: (wa.width * scale).round().max(1.0) as u32,
        height_px: (wa.height * scale).round().max(1.0) as u32,
        scale,
    }
}

pub fn rect_anchor(rect: &Rect) -> RectAnchor {
    RectAnchor {
        x_dip: rect.x,
        y_dip: rect.y,
        width_dip: rect.width,
        height_dip: rect.height,
    }
}

fn clamp_dip(value: f64, max: f64) -> f64 {
    value.clamp(0.0, max.max(0.0))
}

fn dip_box_to_px(x_dip: f64, y_dip: f64, w_dip: f64, h_dip: f64, work: &WorkArea) -> WindowBox {
    let s = work.scale();
    let work_w_dip = work.width_dip();
    let work_h_dip = work.height_dip();
    let w = w_dip.min(work_w_dip).max(1.0);
    let h = h_dip.min(work_h_dip).max(1.0);
    let x = clamp_dip(x_dip, work_w_dip - w);
    let y = clamp_dip(y_dip, work_h_dip - h);
    WindowBox {
        x: work.left + (x * s).round() as i32,
        y: work.top + (y * s).round() as i32,
        width_px: ((w * s).round() as i64).max(1) as u32,
        height_px: ((h * s).round() as i64).max(1) as u32,
    }
}

/// Rename window placement (docs/07 §6.1):
/// - below the tile 8 DIP, horizontally centered on the tile;
/// - flips above the tile 8 DIP when it would leave the work area;
/// - clamped within the tile's monitor work area; centered when there is no anchor.
pub fn compute_rename_box(anchor: Option<RectAnchor>, size_dip: (f64, f64), work: &WorkArea) -> WindowBox {
    let work_w = work.width_dip();
    let work_h = work.height_dip();
    let w = size_dip.0.min(work_w).max(1.0);
    let h = size_dip.1.min(work_h).max(1.0);
    let (x_dip, y_dip) = match anchor {
        Some(a) => {
            let center_x = a.x_dip + a.width_dip / 2.0;
            let x = center_x - w / 2.0;
            let below = a.y_dip + a.height_dip + TRANSIENT_GAP_DIP;
            let above = a.y_dip - TRANSIENT_GAP_DIP - h;
            let y = if below + h <= work_h {
                below
            } else {
                above
            };
            (clamp_dip(x, work_w - w), clamp_dip(y, work_h - h))
        }
        None => ((work_w - w) / 2.0, (work_h - h) / 2.0),
    };
    dip_box_to_px(x_dip, y_dip, w, h, work)
}

/// Toast placement (docs/07 §8.2):
/// - with a tile anchor: above the tile 8 DIP first, flipping below 8 DIP when it
///   does not fit; horizontally centered on the tile; clamped to the work area;
/// - without an anchor: bottom-right corner of the work area, 16 DIP from the edges.
pub fn compute_toast_box(anchor: Option<RectAnchor>, size_dip: (f64, f64), work: &WorkArea) -> WindowBox {
    let work_w = work.width_dip();
    let work_h = work.height_dip();
    let w = size_dip.0.min(work_w).max(1.0);
    let h = size_dip.1.min(work_h).max(1.0);
    let (x_dip, y_dip) = match anchor {
        Some(a) => {
            let center_x = a.x_dip + a.width_dip / 2.0;
            let x = center_x - w / 2.0;
            let above = a.y_dip - TRANSIENT_GAP_DIP - h;
            let below = a.y_dip + a.height_dip + TRANSIENT_GAP_DIP;
            let y = if above >= 0.0 { above } else { below };
            (clamp_dip(x, work_w - w), clamp_dip(y, work_h - h))
        }
        None => (
            clamp_dip(work_w - w - TOAST_CORNER_MARGIN_DIP, work_w - w),
            clamp_dip(work_h - h - TOAST_CORNER_MARGIN_DIP, work_h - h),
        ),
    };
    dip_box_to_px(x_dip, y_dip, w, h, work)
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

    fn tile_at(x: f64, y: f64) -> RectAnchor {
        RectAnchor {
            x_dip: x,
            y_dip: y,
            width_dip: 96.0,
            height_dip: 116.0,
        }
    }

    #[test]
    fn rename_below_tile_centered_horizontally() {
        let box_ = compute_rename_box(Some(tile_at(100.0, 100.0)), (340.0, 160.0), &work_100());
        // Center: 100 + 48 - 170 = -22 -> clamped to 0.
        assert_eq!(box_.x, 0);
        assert_eq!(box_.y, 100 + 116 + 8);
        assert_eq!((box_.width_px, box_.height_px), (340, 160));

        // Tile further right keeps it centered without clamping.
        let box2 = compute_rename_box(Some(tile_at(500.0, 100.0)), (340.0, 160.0), &work_100());
        assert_eq!(box2.x, 500 + 48 - 170);
        assert_eq!(box2.y, 224);
    }

    #[test]
    fn rename_flips_above_when_below_overflows() {
        let box_ = compute_rename_box(Some(tile_at(800.0, 900.0)), (340.0, 160.0), &work_100());
        assert_eq!(box_.y, 900 - 8 - 160);
        assert!(box_.y >= 0);
    }

    #[test]
    fn rename_clamps_horizontally_to_work_area() {
        let work = WorkArea {
            left: 1920,
            top: 0,
            width_px: 1280,
            height_px: 720,
            scale: 1.0,
        };
        let box_ = compute_rename_box(Some(tile_at(1150.0, 40.0)), (340.0, 160.0), &work);
        assert_eq!(box_.x, 1920 + 1280 - 340);
        assert_eq!(box_.y, 40 + 116 + 8);
    }

    #[test]
    fn rename_centers_without_anchor() {
        let box_ = compute_rename_box(None, (340.0, 160.0), &work_100());
        assert_eq!(box_.x, (1920 - 340) / 2);
        assert_eq!(box_.y, (1040 - 160) / 2);
    }

    #[test]
    fn toast_prefers_above_tile_then_flips_below() {
        // Tile at y=100: above would be 100-8-56=36 -> fits.
        let above = compute_toast_box(Some(tile_at(500.0, 100.0)), (360.0, 56.0), &work_100());
        assert_eq!(above.x, 500 + 48 - 180);
        assert_eq!(above.y, 36);

        // Tile at y=20: above would be negative -> below 20+116+8=144.
        let below = compute_toast_box(Some(tile_at(500.0, 20.0)), (360.0, 56.0), &work_100());
        assert_eq!(below.y, 20 + 116 + 8);
    }

    #[test]
    fn toast_onboarding_size_and_edge_clamp() {
        let work = work_100();
        // Tile near the right edge: 1850 + 48 - 180 = 1718 -> clamped to 1920-360=1560.
        // Tile at y=200 leaves room above: 200 - 8 - 112 = 80.
        let box_ = compute_toast_box(Some(tile_at(1850.0, 200.0)), (360.0, 112.0), &work);
        assert_eq!(box_.x, 1920 - 360);
        assert_eq!(box_.y, 200 - 8 - 112);
        assert_eq!(box_.height_px, 112);
        // Too close to the top: above would be negative, so it flips below.
        let flipped = compute_toast_box(Some(tile_at(500.0, 100.0)), (360.0, 112.0), &work);
        assert_eq!(flipped.y, 100 + 116 + 8);
    }

    #[test]
    fn toast_without_anchor_sits_bottom_right() {
        let box_ = compute_toast_box(None, (360.0, 56.0), &work_100());
        assert_eq!(box_.x, 1920 - 360 - 16);
        assert_eq!(box_.y, 1040 - 56 - 16);
    }

    #[test]
    fn scaled_geometry_at_200_percent() {
        let work = WorkArea {
            left: 0,
            top: 0,
            width_px: 2560,
            height_px: 1504,
            scale: 2.0,
        };
        // DIP work area 1280x752; tile at DIP (640, 176), size 96x116.
        let tile = tile_at(640.0, 176.0);
        let rename = compute_rename_box(Some(tile), (340.0, 160.0), &work);
        // x: 640+48-170=518 DIP -> 1036 px; y: 176+116+8=300 DIP -> 600 px.
        assert_eq!(rename.x, 1036);
        assert_eq!(rename.y, 600);
        assert_eq!((rename.width_px, rename.height_px), (680, 320));

        let toast = compute_toast_box(Some(tile), (360.0, 56.0), &work);
        // x: 640+48-180=508 DIP -> 1016 px; y: 176-8-56=112 DIP -> 224 px.
        assert_eq!(toast.x, 1016);
        assert_eq!(toast.y, 224);
        assert_eq!((toast.width_px, toast.height_px), (720, 112));
    }

    #[test]
    fn work_area_from_monitor_converts_logical_size() {
        let mon = MonitorWorkArea {
            monitor_id: "M1".into(),
            x: 100,
            y: 50,
            width: 1280.0,
            height: 752.0,
            scale: 2.0,
        };
        let work = work_area_from_monitor(&mon);
        assert_eq!(work.left, 100);
        assert_eq!(work.top, 50);
        assert_eq!(work.width_px, 2560);
        assert_eq!(work.height_px, 1504);
        assert_eq!(work.scale(), 2.0);
    }
}
