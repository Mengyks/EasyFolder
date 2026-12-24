//! Desktop icon grid geometry, hit rects and drag/fallback mapping
//! (docs/02 §4.5, docs/05 §4–§5). Pure math — no Win32, fully unit-testable.
//!
//! Coordinates are physical pixels in the virtual screen unless a name ends in
//! `_dip`. The grid formulas mirror the pre-research observations:
//! `iconPx = round(imageSize × scale)`, `x0 = (pitchX - iconPx) / 2`,
//! `y0 ≈ round(1 DIP × scale)`, `pos = (x0 + col × pitchX, y0 + row × pitchY)`.

pub const LABEL_GAP_DIP: f64 = 4.0;
pub const LABEL_LINE_HEIGHT_DIP: f64 = 16.5;
pub const LABEL_MAX_LINES: i32 = 2;

/// Simulated desktop metrics for isolated `--fixtures` runs (the real Explorer
/// desktop is never touched there). Matches the pre-research machine at 200%:
/// 33 DIP icon → 66 px, 75×83 DIP pitch → 150×166 px.
pub const SIM_ICON_SIZE_DIP: i32 = 33;
pub const SIM_PITCH_X_DIP: f64 = 75.0;
pub const SIM_PITCH_Y_DIP: f64 = 83.0;

pub fn safe_scale(scale: f64) -> f64 {
    if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    }
}

/// Physical icon size for a DIP icon size on a monitor with `scale`.
pub fn icon_px_for(image_size_dip: i32, scale: f64) -> i32 {
    ((image_size_dip.max(1) as f64) * safe_scale(scale))
        .round()
        .max(1.0) as i32
}

/// Grid geometry of one monitor (physical px except `scale`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridGeom {
    pub icon_px: i32,
    /// `GetSpacing()` grid pitch in physical pixels.
    pub spacing: (i32, i32),
    pub scale: f64,
    /// Top-left of the monitor bounds in virtual-screen physical pixels.
    pub monitor_origin: (i32, i32),
}

impl GridGeom {
    pub fn new(icon_px: i32, spacing: (i32, i32), scale: f64, monitor_origin: (i32, i32)) -> Self {
        Self {
            icon_px: icon_px.max(1),
            spacing: (spacing.0.max(1), spacing.1.max(1)),
            scale: safe_scale(scale),
            monitor_origin,
        }
    }

    /// Horizontal icon offset inside a grid cell: `(pitchX - iconPx) / 2`.
    pub fn x0(&self) -> i32 {
        (self.spacing.0 - self.icon_px) / 2
    }

    /// Top inset of the first icon row: ≈ 1 DIP.
    pub fn y0(&self) -> i32 {
        (1.0 * self.scale).round() as i32
    }

    pub fn icon_dip(&self) -> f64 {
        self.icon_px as f64 / self.scale
    }

    pub fn spacing_dip(&self) -> (f64, f64) {
        (
            self.spacing.0 as f64 / self.scale,
            self.spacing.1 as f64 / self.scale,
        )
    }

    /// Screen position (icon top-left, physical px) of grid cell `(col, row)`.
    pub fn cell_to_abs(&self, col: i64, row: i64) -> (i32, i32) {
        (
            self.monitor_origin.0 + self.x0() + (col * self.spacing.0 as i64) as i32,
            self.monitor_origin.1 + self.y0() + (row * self.spacing.1 as i64) as i32,
        )
    }

    /// Grid cell of an icon at screen position `abs` (nearest cell).
    pub fn abs_to_cell(&self, abs: (i32, i32)) -> (i64, i64) {
        let fx = (abs.0 - self.monitor_origin.0 - self.x0()) as f64 / self.spacing.0 as f64;
        let fy = (abs.1 - self.monitor_origin.1 - self.y0()) as f64 / self.spacing.1 as f64;
        (fx.round() as i64, fy.round() as i64)
    }
}

pub fn label_gap_px(scale: f64) -> i32 {
    (LABEL_GAP_DIP * safe_scale(scale)).round().max(0.0) as i32
}

pub fn label_line_px(scale: f64) -> i32 {
    (LABEL_LINE_HEIGHT_DIP * safe_scale(scale)).round().max(1.0) as i32
}

/// Height of one icon cell in physical pixels: icon + label gap + up to two
/// label lines, capped by the grid pitch (never shorter than the icon itself).
/// Shared by the overlay renderer, hit rects and the drag-ghost surface.
pub fn cell_height_px(icon_px: i32, pitch_y: i32, scale: f64) -> i32 {
    let icon_px = icon_px.max(1);
    let label_h = label_gap_px(scale) + LABEL_MAX_LINES * label_line_px(scale);
    (icon_px + label_h).min(pitch_y.max(icon_px))
}

/// Hit / interaction rect of one desktop icon (screen physical px:
/// `(left, top, width, height)`): one grid cell wide, icon + label gap + up to
/// two label lines tall (never taller than the grid pitch).
pub fn hit_rect_px(icon_abs: (i32, i32), geom: &GridGeom) -> (i32, i32, i32, i32) {
    let w = geom.spacing.0;
    let h = cell_height_px(geom.icon_px, geom.spacing.1, geom.scale);
    (icon_abs.0 - geom.x0(), icon_abs.1, w, h)
}

fn div_ceil(a: i64, b: i64) -> i64 {
    -((-a).div_euclid(b))
}

/// Nearest grid cell to `target_abs` (icon top-left) whose icon fits fully
/// inside `work_rect` (left, top, right, bottom) and does not collide with any
/// occupied icon position (`docs/05 §5.3`: never pick an occupied cell, because
/// Explorer pushes the displaced icon away). Returns `((col, row), abs_pos)`;
/// `None` when no free cell exists inside the work area.
pub fn nearest_free_cell(
    target_abs: (i32, i32),
    geom: &GridGeom,
    work_rect: (i32, i32, i32, i32),
    occupied: &[(i32, i32)],
) -> Option<((i64, i64), (i32, i32))> {
    let px = geom.spacing.0 as i64;
    let py = geom.spacing.1 as i64;
    let origin_x = geom.monitor_origin.0 as i64 + geom.x0() as i64;
    let origin_y = geom.monitor_origin.1 as i64 + geom.y0() as i64;
    let icon = geom.icon_px as i64;
    let (wl, wt, wr, wb) = (
        work_rect.0 as i64,
        work_rect.1 as i64,
        work_rect.2 as i64,
        work_rect.3 as i64,
    );
    let col_min = div_ceil(wl - origin_x, px);
    let col_max = (wr - icon - origin_x).div_euclid(px);
    let row_min = div_ceil(wt - origin_y, py);
    let row_max = (wb - icon - origin_y).div_euclid(py);
    if col_max < col_min || row_max < row_min {
        return None;
    }
    let cols = (col_max - col_min + 1).min(256);
    let rows = (row_max - row_min + 1).min(256);
    let tx = target_abs.0 as i64;
    let ty = target_abs.1 as i64;
    // (dist², row, col, x, y)
    let mut best: Option<(i64, i64, i64, i32, i32)> = None;
    for r in 0..rows {
        let row = row_min + r;
        let y = origin_y + row * py;
        for c in 0..cols {
            let col = col_min + c;
            let x = origin_x + col * px;
            let blocked = occupied
                .iter()
                .any(|&(ox, oy)| (x - ox as i64).abs() < px && (y - oy as i64).abs() < py);
            if blocked {
                continue;
            }
            let dx = x - tx;
            let dy = y - ty;
            let dist = dx * dx + dy * dy;
            let better = match best {
                None => true,
                Some((best_dist, brow, bcol, _, _)) => (dist, row, col) < (best_dist, brow, bcol),
            };
            if better {
                best = Some((dist, row, col, x as i32, y as i32));
            }
        }
    }
    best.map(|(_, row, col, x, y)| ((col, row), (x, y)))
}

/// Column-major grid cells (col outer, row inner) whose icon fits fully inside
/// `work_rect`: the order Explorer uses when assigning positions to icons that
/// "reappear" on the desktop. Each entry is `((col, row), abs_top_left)`.
pub fn grid_cells_col_major(
    geom: &GridGeom,
    work_rect: (i32, i32, i32, i32),
) -> Vec<((i64, i64), (i32, i32))> {
    let px = geom.spacing.0 as i64;
    let py = geom.spacing.1 as i64;
    let origin_x = geom.monitor_origin.0 as i64 + geom.x0() as i64;
    let origin_y = geom.monitor_origin.1 as i64 + geom.y0() as i64;
    let icon = geom.icon_px as i64;
    let (wl, wt, wr, wb) = (
        work_rect.0 as i64,
        work_rect.1 as i64,
        work_rect.2 as i64,
        work_rect.3 as i64,
    );
    let col_min = div_ceil(wl - origin_x, px);
    let col_max = (wr - icon - origin_x).div_euclid(px);
    let row_min = div_ceil(wt - origin_y, py);
    let row_max = (wb - icon - origin_y).div_euclid(py);
    if col_max < col_min || row_max < row_min {
        return Vec::new();
    }
    let cols = (col_max - col_min + 1).min(256);
    let rows = (row_max - row_min + 1).min(256);
    let mut cells = Vec::with_capacity((cols * rows) as usize);
    for c in 0..cols {
        let col = col_min + c;
        let x = origin_x + col * px;
        for r in 0..rows {
            let row = row_min + r;
            let y = origin_y + row * py;
            cells.push(((col, row), (x as i32, y as i32)));
        }
    }
    cells
}

/// Fallback grid cell (col, row) for `meta.json.desktopFallback`.
pub fn fallback_from_abs(icon_abs: (i32, i32), geom: &GridGeom) -> (u32, u32) {
    let (c, r) = geom.abs_to_cell(icon_abs);
    (c.max(0) as u32, r.max(0) as u32)
}

/// Screen position for a `desktopFallback` grid cell.
pub fn abs_from_fallback(col: u32, row: u32, geom: &GridGeom) -> (i32, i32) {
    geom.cell_to_abs(col as i64, row as i64)
}

/// Screen physical icon position → DIP top-left relative to a monitor work area.
pub fn abs_to_work_dip(abs: (i32, i32), work_origin: (i32, i32), scale: f64) -> (f64, f64) {
    let s = safe_scale(scale);
    (
        (abs.0 - work_origin.0) as f64 / s,
        (abs.1 - work_origin.1) as f64 / s,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom_200() -> GridGeom {
        // Pre-research machine: 200% scale, imageSize 33 DIP (66 px), spacing (150, 166).
        GridGeom::new(66, (150, 166), 2.0, (0, 0))
    }

    #[test]
    fn icon_px_scales_with_dpi_and_rejects_bad_scale() {
        assert_eq!(icon_px_for(33, 2.0), 66);
        assert_eq!(icon_px_for(48, 2.0), 96);
        assert_eq!(icon_px_for(33, 1.0), 33);
        assert_eq!(icon_px_for(33, 1.5), 50); // 49.5 rounds to 50
        assert_eq!(icon_px_for(0, 1.0), 1);
        assert_eq!(icon_px_for(33, 0.0), 33);
        assert_eq!(icon_px_for(33, f64::NAN), 33);
    }

    #[test]
    fn grid_geometry_matches_research_formula() {
        let g = geom_200();
        assert_eq!(g.x0(), 42);
        assert_eq!(g.y0(), 2);
        assert_eq!(g.cell_to_abs(0, 0), (42, 2));
        assert_eq!(g.cell_to_abs(1, 0), (192, 2));
        assert_eq!(g.cell_to_abs(0, 1), (42, 168));
        assert_eq!(g.cell_to_abs(4, 3), (642, 500));
        assert_eq!(g.abs_to_cell((642, 500)), (4, 3));
        // Off-grid positions snap to the nearest cell.
        assert_eq!(g.abs_to_cell((640, 503)), (4, 3));
        // 48 DIP icon at 200%: 96 px, (150-96)/2 = 27.
        let g48 = GridGeom::new(96, (150, 206), 2.0, (0, 0));
        assert_eq!(g48.x0(), 27);
        assert_eq!(g48.cell_to_abs(0, 0), (27, 2));
    }

    #[test]
    fn grid_geometry_respects_monitor_origin() {
        let g = GridGeom::new(66, (150, 166), 2.0, (1920, 0));
        assert_eq!(g.cell_to_abs(0, 0), (1962, 2));
        assert_eq!(g.cell_to_abs(1, 2), (2112, 334));
        assert_eq!(g.abs_to_cell((2112, 334)), (1, 2));
    }

    #[test]
    fn hit_rect_covers_icon_and_two_label_lines_within_cell() {
        let g = geom_200();
        let (l, t, w, h) = hit_rect_px((42, 2), &g);
        assert_eq!((l, t), (0, 2));
        assert_eq!(w, 150);
        // 66 icon + 8 gap + 2×33 label lines = 140 (< pitch 166).
        assert_eq!(h, 140);
        // Icon at column 2 starts at its cell's left edge.
        assert_eq!(hit_rect_px((342, 2), &g).0, 300);
        // Cell height helper matches the hit rect and caps at the grid pitch.
        assert_eq!(cell_height_px(66, 166, 2.0), 140);
        assert_eq!(cell_height_px(66, 130, 2.0), 130);
        assert_eq!(cell_height_px(66, 60, 2.0), 66);
        assert_eq!(cell_height_px(0, 0, 0.0), 1);
    }

    #[test]
    fn nearest_free_cell_snaps_to_grid_and_avoids_occupied_cells() {
        let g = geom_200();
        let work = (0, 0, 2560, 1504);
        // Empty desktop: snaps the off-grid target to the nearest cell.
        let (cell, pos) = nearest_free_cell((700, 200), &g, work, &[]).unwrap();
        assert_eq!(cell, (4, 1));
        assert_eq!(pos, (642, 168));

        // Target cell (2,1) occupied by another icon → nearest free neighbours.
        let occupied = vec![g.cell_to_abs(2, 1)];
        let (cell, pos) = nearest_free_cell(g.cell_to_abs(2, 1), &g, work, &occupied).unwrap();
        assert_ne!(cell, (2, 1));
        assert_eq!(pos, g.cell_to_abs(cell.0, cell.1));
        // Candidate is directly adjacent (one grid step away).
        let dcol = (cell.0 - 2).abs();
        let drow = (cell.1 - 1).abs();
        assert!(dcol + drow == 1, "unexpected cell {cell:?}");
    }

    #[test]
    fn nearest_free_cell_clamps_inside_work_area() {
        let g = geom_200();
        // Taskbar bottom at 1504: rows at 2 + row×166; row 8 bottom = 2+1328+66=1396 fits,
        // row 9 bottom = 2+1494+66 = 1562 > 1504.
        let work = (0, 0, 2560, 1504);
        // Target far below the screen snaps to the last valid row.
        let (cell, pos) = nearest_free_cell((600, 5000), &g, work, &[]).unwrap();
        assert_eq!(cell.1, 8);
        assert_eq!(cell.0, 4);
        assert_eq!(pos, (642, 1330));
        assert!(pos.1 + g.icon_px <= 1504);

        // Target far right snaps to the last valid column.
        let (cell, pos) = nearest_free_cell((5000, 0), &g, work, &[]).unwrap();
        // origin_x=42, col_max = (2560-66-42)/150 = 16.
        assert_eq!(cell.0, 16);
        assert!(pos.0 + g.icon_px <= 2560);
        // Row 0 is y=2 which lies inside the work area.
        assert_eq!(cell.1, 0);
    }

    #[test]
    fn nearest_free_cell_respects_top_taskbar_work_area() {
        let g = geom_200();
        // Work area starts 48 px down (huge top taskbar): row 0 at y=2 is excluded.
        let work = (0, 48, 2560, 1504);
        let (cell, pos) = nearest_free_cell((600, 0), &g, work, &[]).unwrap();
        assert!(pos.1 >= 48, "pos {pos:?} must be inside work area");
        assert_eq!(cell.1, 1); // y = 168
        assert_eq!(cell.0, 4);
    }

    #[test]
    fn nearest_free_cell_returns_none_when_grid_is_full() {
        let g = geom_200();
        let work = (0, 0, 160, 80);
        // Only cell (0,0) fits: x0=42, icon 66 → 42+66=108 <= 160; y0=2 → 2+66=68 <= 80.
        let occupied = vec![g.cell_to_abs(0, 0)];
        assert!(nearest_free_cell((50, 10), &g, work, &occupied).is_none());
    }

    #[test]
    fn grid_cells_col_major_matches_desktop_fill_order() {
        let g = geom_200();
        let work = (0, 0, 2560, 1504);
        let cells = grid_cells_col_major(&g, work);
        assert_eq!(cells[0], ((0, 0), (42, 2)));
        assert_eq!(cells[1], ((0, 1), (42, 168)));
        // 9 rows fit (row 8 + icon 66 = 1396 <= 1504; row 9 = 1562 > 1504).
        assert_eq!(cells[9], ((1, 0), (192, 2)));
        assert_eq!(cells[5], ((0, 5), (42, 832)));
        assert!(cells.len() >= 18);
    }

    #[test]
    fn fallback_roundtrip_and_dip_conversion() {
        let g = geom_200();
        let abs = (642, 500);
        let (col, row) = fallback_from_abs(abs, &g);
        assert_eq!((col, row), (4, 3));
        assert_eq!(abs_from_fallback(col, row, &g), abs);

        let (x, y) = abs_to_work_dip((1920 + 150, 75), (1920, 0), 1.5);
        assert_eq!((x, y), (100.0, 50.0));
    }
}
