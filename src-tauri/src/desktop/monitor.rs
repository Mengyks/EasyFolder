//! Monitor enumeration, DPI and work-area helpers (docs/05 §2 / §8, docs/02 §6).

use crate::core::model::MonitorWorkArea;
use crate::util::win::wide_to_string;
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    /// Opaque stable id: display device name (`\\.\DISPLAY1`) as fallback per docs/05 §3.
    pub monitor_id: String,
    pub device_name: String,
    pub work_area: MonitorWorkArea,
    /// Full monitor bounds in virtual-desktop physical pixels (left, top, right, bottom).
    pub monitor_rect_phys: (i32, i32, i32, i32),
    /// Work area in virtual-desktop physical pixels.
    pub work_rect_phys: (i32, i32, i32, i32),
    pub is_primary: bool,
    /// Native HMONITOR stored opaquely (not serialized).
    pub hmonitor: isize,
}

impl MonitorInfo {
    pub fn contains_physical(&self, x: i32, y: i32) -> bool {
        let (l, t, r, b) = self.monitor_rect_phys;
        x >= l && x < r && y >= t && y < b
    }
}

/// Per-Monitor V2 DPI awareness (call once, before any window is created).
pub fn ensure_dpi_awareness() -> bool {
    // SAFETY: process-wide setting, idempotent (fails harmlessly if already set by manifest/Tauri).
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HMONITOR>);
    list.push(hmonitor);
    BOOL(1)
}

/// Enumerates active monitors (primary first, then by id for determinism).
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: callback only pushes into the Vec borrowed for the duration of the call.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        );
    }

    let mut monitors = Vec::with_capacity(handles.len());
    for hmon in handles {
        // SAFETY: hmon is a live monitor handle from EnumDisplayMonitors.
        unsafe {
            let mut info_ex = MONITORINFOEXW::default();
            info_ex.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(hmon, &mut info_ex.monitorInfo as *mut MONITORINFO).as_bool() {
                continue;
            }
            let info = &info_ex.monitorInfo;
            let device_name = wide_to_string(&info_ex.szDevice);
            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let scale = if dpi_x >= 48 {
                dpi_x as f64 / 96.0
            } else {
                1.0
            };
            let mon = info.rcMonitor;
            let work = info.rcWork;
            let work_width_px = (work.right - work.left).max(0) as f64;
            let work_height_px = (work.bottom - work.top).max(0) as f64;
            let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY) != 0;
            let monitor_id = device_name.clone();
            monitors.push(MonitorInfo {
                monitor_id: monitor_id.clone(),
                device_name,
                work_area: MonitorWorkArea {
                    monitor_id,
                    x: work.left,
                    y: work.top,
                    width: work_width_px / scale,
                    height: work_height_px / scale,
                    scale,
                },
                monitor_rect_phys: (mon.left, mon.top, mon.right, mon.bottom),
                work_rect_phys: (work.left, work.top, work.right, work.bottom),
                is_primary,
                hmonitor: hmon.0 as isize,
            });
        }
    }
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.monitor_id.cmp(&b.monitor_id))
    });
    monitors
}

pub fn primary_monitor(monitors: &[MonitorInfo]) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
}

pub fn monitor_by_id<'a>(monitors: &'a [MonitorInfo], monitor_id: &str) -> Option<&'a MonitorInfo> {
    monitors
        .iter()
        .find(|m| m.monitor_id.eq_ignore_ascii_case(monitor_id))
        .or_else(|| monitors.iter().find(|m| m.monitor_id == monitor_id))
}

/// Finds the monitor containing a physical screen point (falls back to the monitor
/// of the point via the closest primary when outside all known rects).
pub fn monitor_at_point(monitors: &[MonitorInfo], x: i32, y: i32) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|m| m.contains_physical(x, y))
        .or_else(|| primary_monitor(monitors))
}

/// Finds the monitor containing a physical screen point using `MonitorFromPoint`
/// directly (useful during drags when the monitor list may be slightly stale).
pub fn native_monitor_at_point(x: i32, y: i32) -> isize {
    // SAFETY: plain query, no ownership.
    unsafe {
        windows::Win32::Graphics::Gdi::MonitorFromPoint(
            windows::Win32::Foundation::POINT { x, y },
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        )
        .0 as isize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_at_least_one_monitor_with_primary() {
        let _ = ensure_dpi_awareness();
        let monitors = enumerate_monitors();
        assert!(!monitors.is_empty(), "a desktop session must expose a monitor");
        let primary = primary_monitor(&monitors).unwrap();
        assert!(primary.is_primary);
        assert!(primary.work_area.width > 0.0);
        assert!(primary.work_area.height > 0.0);
        assert!(primary.work_area.scale >= 0.5);
        assert!(!primary.monitor_id.is_empty());
        // The center of the primary work area maps back to the primary monitor.
        let cx = primary.work_area.x
            + (primary.work_rect_phys.2 - primary.work_rect_phys.0) / 2;
        let cy = primary.work_area.y
            + (primary.work_rect_phys.3 - primary.work_rect_phys.1) / 2;
        let found = monitor_at_point(&monitors, cx, cy).unwrap();
        assert_eq!(found.monitor_id, primary.monitor_id);
        assert!(monitor_by_id(&monitors, &primary.monitor_id).is_some());
    }

    #[test]
    fn native_point_lookup_matches_enumeration() {
        let _ = ensure_dpi_awareness();
        let monitors = enumerate_monitors();
        let p = primary_monitor(&monitors).unwrap();
        let h = native_monitor_at_point(
            (p.work_rect_phys.0 + p.work_rect_phys.2) / 2,
            (p.work_rect_phys.1 + p.work_rect_phys.3) / 2,
        );
        assert_eq!(h, p.hmonitor);
    }
}
