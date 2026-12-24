//! Persisted desktop-restore markers + startup fallback reconciliation rules.
//!
//! Markers live in `<data_dir>\desktop-restore-state.json` (inside
//! `%LOCALAPPDATA%\EasyFolder`, never on the desktop). A marker is written only
//! when a session restored a folder to a verified position. The next start uses
//! it — together with Explorer's "earliest free grid cells" reflow signature —
//! to tell a post-restart reflow apart from a legitimate user move while the app
//! was not running.

use crate::desktop::layout::{self, GridGeom};
use crate::desktop::monitor::MonitorInfo;
use crate::desktop::shell::{DesktopLayout, RestoreOutcome};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const RESTORE_STATE_FILE: &str = "desktop-restore-state.json";
pub const RESTORE_STATE_VERSION: u32 = 1;
/// Physical-pixel tolerance when comparing grid-aligned icon positions.
pub const POS_TOLERANCE_PX: i32 = 2;

pub fn pos_matches(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= POS_TOLERANCE_PX && (a.1 - b.1).abs() <= POS_TOLERANCE_PX
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RestoreState {
    pub version: u32,
    pub folders: HashMap<String, RestoreRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreRecord {
    pub path: String,
    /// Screen icon top-left (virtual-screen physical px) verified at restore.
    pub pos: [i32; 2],
    pub restored_at: String,
}

impl RestoreRecord {
    pub fn pos(&self) -> (i32, i32) {
        (self.pos[0], self.pos[1])
    }
}

impl RestoreState {
    pub fn marker_pos(&self, folder_id: &str) -> Option<(i32, i32)> {
        self.folders.get(folder_id).map(|r| r.pos())
    }

    pub fn record(&mut self, folder_id: &str, path: &str, pos: (i32, i32)) {
        self.folders.insert(
            folder_id.to_string(),
            RestoreRecord {
                path: path.to_string(),
                pos: [pos.0, pos.1],
                restored_at: crate::util::time::now_iso_utc(),
            },
        );
    }

    pub fn remove(&mut self, folder_id: &str) {
        self.folders.remove(folder_id);
    }

    /// Drops markers for folders that no longer exist; true when anything changed.
    pub fn retain_ids(&mut self, ids: &HashSet<String>) -> bool {
        let before = self.folders.len();
        self.folders.retain(|id, _| ids.contains(id));
        self.folders.len() != before
    }
}

pub fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RESTORE_STATE_FILE)
}

pub fn load(data_dir: &Path) -> RestoreState {
    let path = state_path(data_dir);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::debug!("desktop: restore marker read failed: {e}");
            }
            return RestoreState::default();
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match serde_json::from_str::<RestoreState>(text) {
        Ok(state) if state.version == RESTORE_STATE_VERSION => state,
        Ok(state) => {
            log::warn!(
                "desktop: ignoring restore markers with unsupported version {}",
                state.version
            );
            RestoreState::default()
        }
        Err(e) => {
            log::warn!("desktop: restore markers corrupt, ignoring: {e}");
            RestoreState::default()
        }
    }
}

pub fn save(data_dir: &Path, state: &RestoreState) -> Result<(), String> {
    let path = state_path(data_dir);
    let tmp = data_dir.join(format!("{RESTORE_STATE_FILE}.tmp"));
    let mut to_write = state.clone();
    to_write.version = RESTORE_STATE_VERSION;
    let mut text = serde_json::to_string_pretty(&to_write).map_err(|e| e.to_string())?;
    text.push('\n');
    (|| -> std::io::Result<()> {
        fs::create_dir_all(data_dir)?;
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&tmp, &path)?;
        Ok(())
    })()
    .map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("restore marker save failed: {e}")
    })
}

/// Applies a restore outcome to the marker map: verified restores record the
/// restored position; failed restores keep the previous last-verified marker
/// (so a failed exit never destroys the history that protects `desktopFallback`
/// on the next start). Markers are only dropped when their folder disappears.
/// `id_by_path` maps the exact target path string → (folder id, folder path).
pub fn apply_outcome(
    state: &mut RestoreState,
    id_by_path: &HashMap<String, (String, String)>,
    outcome: &RestoreOutcome,
) {
    for item in &outcome.items {
        let Some((id, path)) = id_by_path.get(&item.path) else {
            continue;
        };
        if item.ok() {
            if let Some(pos) = item.final_pos.or(item.saved_pos) {
                state.record(id, path, pos);
            }
        }
    }
}

/// One visible EasyFolder whose live Explorer position differs from its
/// persisted `desktopFallback`.
#[derive(Debug, Clone, PartialEq)]
pub struct MismatchCandidate {
    pub folder_id: String,
    pub live_pos: (i32, i32),
    pub fallback_pos: (i32, i32),
    /// Position recorded when the last session restored this folder cleanly.
    pub marker_pos: Option<(i32, i32)>,
    /// True when another (non-EasyFolder) desktop item occupies the fallback cell.
    pub target_blocked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupDecision {
    /// Keep the live Explorer position and update `desktopFallback` to it.
    AdoptLive,
    /// Move the icon back to `desktopFallback` (post-restart Explorer reflow).
    RestoreFallback,
    /// Keep the old fallback frozen but leave the icon at its live position
    /// (restore target blocked); the fallback must not be overwritten.
    FreezeFallback,
}

impl StartupDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            StartupDecision::AdoptLive => "adopt-live",
            StartupDecision::RestoreFallback => "restore-fallback",
            StartupDecision::FreezeFallback => "freeze-fallback",
        }
    }
}

/// Decides how to treat every visible fallback mismatch at startup.
///
/// A mismatch is auto-corrected only with strong reflow evidence:
/// - the folder was cleanly restored to that fallback at the end of the last
///   session (`marker_pos ≈ fallback_pos`);
/// - no other visible EasyFolder is still sitting at its fallback (if the layout
///   was partly preserved, displaced folders were moved by the user);
/// - the live positions of all displaced folders are exactly the earliest free
///   grid cells (Explorer's "reappeared icon" assignment pattern).
pub fn decide_startup_corrections(
    candidates: &[MismatchCandidate],
    stable_visible_folder_present: bool,
    live_positions_fit_reflow: bool,
) -> HashMap<String, StartupDecision> {
    let mut decisions = HashMap::with_capacity(candidates.len());
    for candidate in candidates {
        let clean_marker = candidate
            .marker_pos
            .map(|m| pos_matches(m, candidate.fallback_pos))
            .unwrap_or(false);
        let decision = if !clean_marker || stable_visible_folder_present || !live_positions_fit_reflow
        {
            StartupDecision::AdoptLive
        } else if candidate.target_blocked {
            StartupDecision::FreezeFallback
        } else {
            StartupDecision::RestoreFallback
        };
        decisions.insert(candidate.folder_id.clone(), decision);
    }
    decisions
}

/// Free grid cells of the whole desktop in Explorer's column-major fill order
/// (primary monitor first, then other monitors by position), ignoring any cell
/// colliding with `occupied` (non-EasyFolder desktop items).
pub fn free_cells_in_fill_order(
    layout: &DesktopLayout,
    monitors: &[MonitorInfo],
    occupied: &[(i32, i32)],
) -> Vec<(i32, i32)> {
    let mut ordered: Vec<&MonitorInfo> = monitors.iter().collect();
    ordered.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.monitor_rect_phys.0.cmp(&b.monitor_rect_phys.0))
            .then_with(|| a.monitor_rect_phys.1.cmp(&b.monitor_rect_phys.1))
    });
    let mut free = Vec::new();
    for mon in ordered {
        let scale = mon.work_area.scale;
        let geom = GridGeom::new(
            layout::icon_px_for(layout.image_size_dip, scale),
            layout.spacing,
            scale,
            (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
        );
        for (_cell, pos) in layout::grid_cells_col_major(&geom, mon.work_rect_phys) {
            let blocked = occupied.iter().any(|&(ox, oy)| {
                (pos.0 - ox).abs() < layout.spacing.0 && (pos.1 - oy).abs() < layout.spacing.1
            });
            if !blocked {
                free.push(pos);
            }
        }
    }
    free
}

/// True when the live positions of the displaced folders are exactly the first
/// N free grid cells — the signature Explorer produces when icons "reappear"
/// after a restart and are assigned to the earliest free cells.
pub fn live_positions_fit_first_free_cells(
    live_positions: &[(i32, i32)],
    layout: &DesktopLayout,
    monitors: &[MonitorInfo],
    occupied: &[(i32, i32)],
) -> bool {
    let n = live_positions.len();
    if n == 0 {
        return false;
    }
    let free = free_cells_in_fill_order(layout, monitors, occupied);
    if free.len() < n {
        return false;
    }
    let expected = &free[..n];
    // Explorer's assignment order among the cells is not guaranteed; require a
    // one-to-one match (within tolerance) instead of positional order.
    let mut used = vec![false; n];
    for &live in live_positions {
        let Some(idx) = expected
            .iter()
            .enumerate()
            .position(|(i, &cell)| !used[i] && pos_matches(live, cell))
        else {
            return false;
        };
        used[idx] = true;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::MonitorWorkArea;
    use crate::desktop::shell::DesktopItem;

    fn monitor(id: &str, rect: (i32, i32, i32, i32), scale: f64, primary: bool) -> MonitorInfo {
        let (l, t, r, b) = rect;
        MonitorInfo {
            monitor_id: id.to_string(),
            device_name: id.to_string(),
            work_area: MonitorWorkArea {
                monitor_id: id.to_string(),
                x: l,
                y: t,
                width: (r - l) as f64 / scale,
                height: (b - t) as f64 / scale,
                scale,
            },
            monitor_rect_phys: rect,
            work_rect_phys: rect,
            is_primary: primary,
            hmonitor: 0,
        }
    }

    fn layout_200(items: Vec<DesktopItem>) -> DesktopLayout {
        DesktopLayout {
            view_hwnd: 1,
            view_origin: (0, 0),
            image_size_dip: 33,
            spacing: (150, 166),
            flags: 0,
            sort_columns: 0,
            items,
        }
    }

    fn cell(col: i32, row: i32) -> (i32, i32) {
        (42 + col * 150, 2 + row * 166)
    }

    #[test]
    fn markers_roundtrip_save_load_and_prune() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).folders.is_empty());

        let mut state = RestoreState::default();
        state.record("f1", r"C:\Users\A\Desktop\A", (2442, 500));
        state.record("f2", r"C:\Users\A\Desktop\B", (2442, 666));
        assert_eq!(state.marker_pos("f1"), Some((2442, 500)));
        save(dir.path(), &state).unwrap();

        let loaded = load(dir.path());
        assert_eq!(loaded.version, RESTORE_STATE_VERSION);
        assert_eq!(loaded.marker_pos("f1"), Some((2442, 500)));
        assert_eq!(loaded.marker_pos("f2"), Some((2442, 666)));

        let mut loaded = loaded;
        let ids: HashSet<String> = ["f1".to_string()].into_iter().collect();
        assert!(loaded.retain_ids(&ids));
        assert_eq!(loaded.folders.len(), 1);
        assert!(loaded.marker_pos("f2").is_none());
        assert!(!loaded.retain_ids(&ids));

        loaded.remove("f1");
        assert!(loaded.folders.is_empty());

        // Corrupt content falls back to empty state without panicking.
        fs::write(state_path(dir.path()), b"{not json").unwrap();
        assert!(load(dir.path()).folders.is_empty());
    }

    #[test]
    fn apply_outcome_records_verified_restores_and_keeps_previous_markers() {
        use crate::desktop::shell::RestoreItemOutcome;

        let mut state = RestoreState::default();
        state.record("old", r"C:\D\Old", (1, 2));

        let mut id_by_path = HashMap::new();
        id_by_path.insert(r"C:\D\A".to_string(), ("a".to_string(), r"C:\D\A".to_string()));
        id_by_path.insert(r"C:\D\B".to_string(), ("b".to_string(), r"C:\D\B".to_string()));
        id_by_path.insert(r"C:\D\Old".to_string(), ("old".to_string(), r"C:\D\Old".to_string()));

        let outcome = RestoreOutcome {
            view_available: true,
            save_attempted: true,
            save_view_state_ok: Some(true),
            items: vec![
                RestoreItemOutcome {
                    path: r"C:\D\A".into(),
                    saved_pos: Some((2442, 500)),
                    attrs_restored: true,
                    seen_in_view: true,
                    positioned: true,
                    save_view_state_ok: Some(true),
                    final_pos: Some((2442, 500)),
                    matches_saved_pos: true,
                    rehidden: false,
                    error: None,
                },
                RestoreItemOutcome {
                    path: r"C:\D\B".into(),
                    saved_pos: Some((2442, 666)),
                    attrs_restored: false,
                    seen_in_view: false,
                    positioned: false,
                    save_view_state_ok: Some(true),
                    final_pos: None,
                    matches_saved_pos: false,
                    rehidden: true,
                    error: Some("item did not appear in desktop view".into()),
                },
                // Failed restore: the previous last-verified marker is kept so
                // the historical fallback stays protected.
                RestoreItemOutcome {
                    path: r"C:\D\Old".into(),
                    saved_pos: Some((1, 2)),
                    attrs_restored: true,
                    seen_in_view: false,
                    positioned: false,
                    save_view_state_ok: None,
                    final_pos: None,
                    matches_saved_pos: false,
                    rehidden: false,
                    error: Some("item did not appear in desktop view".into()),
                },
            ],
        };
        apply_outcome(&mut state, &id_by_path, &outcome);
        assert_eq!(state.marker_pos("a"), Some((2442, 500)));
        assert!(state.marker_pos("b").is_none());
        assert_eq!(state.marker_pos("old"), Some((1, 2)));
    }

    #[test]
    fn reflow_signature_matches_field_reboot_layout() {
        // Field case (2026-12-24): 14 non-EasyFolder items filled col0 rows 0-8
        // and col1 rows 0-4; the 6 reappeared EasyFolders landed on the next
        // six free cells (col1 rows 5-8 + col2 rows 0-1).
        let monitors = vec![monitor("M1", (0, 0, 2560, 1504), 2.0, true)];
        let layout = layout_200(Vec::new());
        let mut occupied = Vec::new();
        for row in 0..9 {
            occupied.push(cell(0, row));
        }
        for row in 0..5 {
            occupied.push(cell(1, row));
        }
        let reflowed = vec![
            cell(1, 5),
            cell(1, 6),
            cell(1, 7),
            cell(1, 8),
            cell(2, 0),
            cell(2, 1),
        ];
        assert!(live_positions_fit_first_free_cells(
            &reflowed,
            &layout,
            &monitors,
            &occupied
        ));

        // A legitimate user move to a different (free) cell is not the reflow set.
        let mut moved = reflowed.clone();
        moved[0] = cell(16, 3); // the old bottom-right fallback
        assert!(!live_positions_fit_first_free_cells(
            &moved,
            &layout,
            &monitors,
            &occupied
        ));

        // Empty positions can never look like a reflow.
        assert!(!live_positions_fit_first_free_cells(
            &[],
            &layout,
            &monitors,
            &occupied
        ));
    }

    #[test]
    fn first_free_cells_skip_occupied_and_follow_column_major_order() {
        let monitors = vec![monitor("M1", (0, 0, 2560, 1504), 2.0, true)];
        let layout = layout_200(Vec::new());
        let free = free_cells_in_fill_order(&layout, &monitors, &[cell(0, 0), cell(0, 1)]);
        assert_eq!(free[0], cell(0, 2));
        assert_eq!(free[6], cell(0, 8));
        assert_eq!(free[7], cell(1, 0));
    }

    #[test]
    fn startup_decisions_only_correct_on_clean_reflow_evidence() {
        let candidate = |id: &str, marker, blocked| MismatchCandidate {
            folder_id: id.to_string(),
            live_pos: cell(1, 5),
            fallback_pos: cell(16, 3),
            marker_pos: marker,
            target_blocked: blocked,
        };

        // Clean marker + all displaced + reflow signature → restore fallback.
        let c = vec![candidate("f1", Some(cell(16, 3)), false)];
        let d = decide_startup_corrections(&c, false, true);
        assert_eq!(d["f1"], StartupDecision::RestoreFallback);

        // No marker (old version / user move) → adopt live.
        let c = vec![candidate("f1", None, false)];
        let d = decide_startup_corrections(&c, false, true);
        assert_eq!(d["f1"], StartupDecision::AdoptLive);

        // Marker exists but points elsewhere (not the persisted fallback) → adopt.
        let c = vec![candidate("f1", Some(cell(16, 4)), false)];
        let d = decide_startup_corrections(&c, false, true);
        assert_eq!(d["f1"], StartupDecision::AdoptLive);

        // Another visible folder stayed at its fallback → user moved this one.
        let c = vec![candidate("f1", Some(cell(16, 3)), false)];
        let d = decide_startup_corrections(&c, true, true);
        assert_eq!(d["f1"], StartupDecision::AdoptLive);

        // Live positions are not the earliest free cells → user move.
        let c = vec![candidate("f1", Some(cell(16, 3)), false)];
        let d = decide_startup_corrections(&c, false, false);
        assert_eq!(d["f1"], StartupDecision::AdoptLive);

        // Reflow evidence but the fallback cell is occupied → freeze old fallback.
        let c = vec![candidate("f1", Some(cell(16, 3)), true)];
        let d = decide_startup_corrections(&c, false, true);
        assert_eq!(d["f1"], StartupDecision::FreezeFallback);
    }

    #[test]
    fn position_matching_tolerates_small_rounding_only() {
        assert!(pos_matches((2442, 500), (2442, 500)));
        assert!(pos_matches((2442, 500), (2444, 502)));
        assert!(!pos_matches((2442, 500), (2445, 500)));
        assert!(!pos_matches((2442, 500), (342, 2)));
    }
}
