//! Explorer desktop Shell view integration (docs/02 §4.5, docs/05 §3–§5, §8).
//!
//! Every function here that touches COM runs on a COM-initialized STA worker
//! (`AppState::com`) — never on the overlay window message thread. COM objects
//! are opened and released inside a single job; only plain data crosses threads.
//!
//! Contract highlights (S-B1–S-B3, S-B6):
//! - layout read via `IShellWindows → IShellBrowser → IShellView → IFolderView2`
//!   (`Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList`, never `GetItem(index)`);
//! - real-icon hiding via temporary `HIDDEN | SYSTEM` attributes + `SHChangeNotify`;
//! - restore via `SetRedraw(false)` → clear attrs → re-filter → wait for item →
//!   `SelectAndPositionItems(SVSI_POSITIONITEM)` → `SaveViewState()` → `SetRedraw(true)`;
//! - position write-back skips/degrade when auto-arrange or sort is active;
//! - icons are extracted at the exact physical pixel size with `IShellItemImageFactory`.

use crate::desktop::layout::{icon_px_for, GridGeom};
use std::ffi::c_void;
use std::time::Duration;
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::{HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IServiceProvider, CLSCTX_ALL};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IEnumIDList, IFolderView2, IShellBrowser, IShellItem, IShellItemImageFactory, IShellView,
    IShellWindows, SHChangeNotify, SHCreateItemFromIDList, SHCreateItemFromParsingName,
    ShellWindows, FOLDERVIEWMODE, SHCNE_CREATE, SHCNE_UPDATEDIR, SHCNF_FLAGS, SHCNF_FLUSH,
    SHCNF_PATHW, SID_STopLevelBrowser, SIGDN, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SVGIO_ALLVIEW, SVSI_POSITIONITEM, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
};

/// `FWF_AUTOARRANGE` (docs/02 §4.5).
pub const FWF_AUTOARRANGE: u32 = 0x1;
/// `FWF_SNAPTOGRID`.
pub const FWF_SNAPTOGRID: u32 = 0x4;

const HIDDEN_SYSTEM: u32 = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, PartialEq)]
pub struct DesktopItem {
    pub name: String,
    /// Filesystem path for real files/folders (None for virtual Shell items).
    pub path: Option<String>,
    /// Icon bitmap top-left relative to the desktop view client origin (physical px).
    pub pos: (i32, i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DesktopLayout {
    pub view_hwnd: isize,
    /// Desktop view client origin `(0, 0)` in virtual-screen physical pixels.
    pub view_origin: (i32, i32),
    /// `GetViewModeAndIconSize().imageSize` (DIP).
    pub image_size_dip: i32,
    /// `GetSpacing()` grid pitch in physical pixels.
    pub spacing: (i32, i32),
    /// `GetCurrentFolderFlags()`.
    pub flags: u32,
    /// `GetSortColumnCount()`.
    pub sort_columns: u32,
    pub items: Vec<DesktopItem>,
}

impl DesktopLayout {
    pub fn auto_arrange(&self) -> bool {
        (self.flags & FWF_AUTOARRANGE) != 0
    }

    pub fn sorted(&self) -> bool {
        self.sort_columns > 0
    }

    /// Reason why position write-back must be skipped, if any (docs/05 §5.3.6).
    pub fn writeback_degraded(&self) -> Option<&'static str> {
        if self.auto_arrange() {
            Some("auto-arrange")
        } else if self.sorted() {
            Some("sort")
        } else {
            None
        }
    }

    /// Absolute (virtual-screen) icon top-left of a view item.
    pub fn abs_pos(&self, item: &DesktopItem) -> (i32, i32) {
        (
            self.view_origin.0 + item.pos.0,
            self.view_origin.1 + item.pos.1,
        )
    }

    pub fn item_by_path(&self, path: &str) -> Option<&DesktopItem> {
        self.items
            .iter()
            .find(|it| it.path.as_deref().map(|p| same_path(p, path)).unwrap_or(false))
    }

    /// All item positions on screen (for drag occupancy checks).
    pub fn occupied_abs_positions(&self) -> Vec<(i32, i32)> {
        self.items.iter().map(|it| self.abs_pos(it)).collect()
    }
}

/// Case-insensitive path comparison tolerating trailing separators.
pub fn same_path(a: &str, b: &str) -> bool {
    let a = a.trim_end_matches(['\\', '/']);
    let b = b.trim_end_matches(['\\', '/']);
    if a.len() == b.len() && a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.to_lowercase() == b.to_lowercase()
}

/// True when Windows is configured to show protected OS files (`ShowSuperHidden=1`);
/// then `HIDDEN|SYSTEM` does not hide icons and the overlay degrades to a
/// transparent hit area (docs/02 §4.5.5).
pub fn show_super_hidden_enabled() -> bool {
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: read-only registry query with valid wide strings and buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("ShowSuperHidden"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    status.0 == 0 && value != 0
}

/// Tells Explorer the desktop directory content changed (attribute flips etc.).
pub fn notify_desktop_updated(desktop_path: &str) {
    let h = HSTRING::from(desktop_path);
    // SAFETY: plain Shell notification; the path buffer outlives the call.
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEDIR,
            SHCNF_FLAGS(SHCNF_PATHW.0 | SHCNF_FLUSH.0),
            Some(h.as_ptr() as *const c_void),
            None,
        );
    }
}

/// Tells Explorer a new top-level desktop item was created: an item-level
/// `SHCNE_CREATE` (with `SHCNF_FLUSH`) so Explorer resolves the icon from the
/// actual new file instead of keeping a stale/default cached icon, followed by
/// a directory refresh so the new icon is laid out and painted.
pub fn notify_desktop_item_created(desktop_path: &str, item_path: &str) {
    let item_h = HSTRING::from(item_path);
    // SAFETY: plain Shell notifications; the path buffers outlive the calls.
    unsafe {
        SHChangeNotify(
            SHCNE_CREATE,
            SHCNF_FLAGS(SHCNF_PATHW.0 | SHCNF_FLUSH.0),
            Some(item_h.as_ptr() as *const c_void),
            None,
        );
    }
    notify_desktop_updated(desktop_path);
}

// =====================================================================================
// Desktop view access (STA)
// =====================================================================================

fn desktop_view() -> windows::core::Result<(IFolderView2, IShellView, HWND)> {
    // SAFETY: all COM calls are made on the calling (COM-initialized STA) thread.
    unsafe {
        let shell_windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let v_loc = VARIANT::from(0i32); // CSIDL_DESKTOP = 0
        let v_root = VARIANT::default();
        let mut hwnd: i32 = 0;
        let disp =
            shell_windows.FindWindowSW(&v_loc, &v_root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let provider: IServiceProvider = disp.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        let view: IShellView = browser.QueryActiveShellView()?;
        let fv: IFolderView2 = view.cast()?;
        let view_hwnd = view.GetWindow()?;
        Ok((fv, view, view_hwnd))
    }
}

/// Owned copy of a child pidl (the COM allocation is freed immediately).
fn copy_pidl(ptr: *const ITEMIDLIST) -> Option<Vec<u8>> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the pidl chain is a sequence of `cb`-byte items ending with cb == 0.
    unsafe {
        let mut size = 0usize;
        let mut cur = ptr as *const u8;
        loop {
            let cb = u16::from_le_bytes([*cur, *cur.add(1)]) as usize;
            size += 2;
            if cb == 0 {
                break;
            }
            if cb < 2 || size > 65_536 {
                return None;
            }
            cur = cur.add(cb);
            size += cb - 2;
        }
        Some(std::slice::from_raw_parts(ptr as *const u8, size).to_vec())
    }
}

fn shell_item_string(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: `GetDisplayName` returns a COM-allocated string freed with CoTaskMemFree.
    unsafe {
        let pw = item.GetDisplayName(kind).ok()?;
        if pw.is_null() {
            return None;
        }
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const c_void));
        s.filter(|s| !s.is_empty())
    }
}

struct ViewItem {
    name: String,
    path: Option<String>,
    pidl: Vec<u8>,
    pos: Option<(i32, i32)>,
}

fn enumerate_view(fv: &IFolderView2) -> Vec<ViewItem> {
    let mut out = Vec::new();
    // SAFETY: COM enumeration on the calling STA thread; every item pidl is freed.
    unsafe {
        let Ok(en) = fv.Items::<IEnumIDList>(SVGIO_ALLVIEW) else {
            return out;
        };
        loop {
            let mut arr: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
            let mut fetched: u32 = 0;
            let hr = en.Next(&mut arr[..], Some(&mut fetched));
            if hr.is_err() || fetched == 0 || arr[0].is_null() {
                if !arr[0].is_null() {
                    CoTaskMemFree(Some(arr[0] as *const c_void));
                }
                break;
            }
            let pidl = arr[0];
            // Items(SVGIO_ALLVIEW) + SHCreateItemFromIDList (never GetItem(index)).
            let item_res: Result<IShellItem, _> = SHCreateItemFromIDList(pidl);
            let (name, path) = match &item_res {
                Ok(it) => (
                    shell_item_string(it, SIGDN_NORMALDISPLAY).unwrap_or_default(),
                    shell_item_string(it, SIGDN_FILESYSPATH),
                ),
                Err(_) => (String::new(), None),
            };
            let pos = fv.GetItemPosition(pidl).map(|p| (p.x, p.y)).ok();
            let bytes = copy_pidl(pidl).unwrap_or_default();
            CoTaskMemFree(Some(pidl as *const c_void));
            if !bytes.is_empty() {
                out.push(ViewItem {
                    name,
                    path,
                    pidl: bytes,
                    pos,
                });
            }
            if out.len() > 5000 {
                break;
            }
        }
    }
    out
}

fn find_view_item(fv: &IFolderView2, path: &str) -> Option<ViewItem> {
    enumerate_view(fv)
        .into_iter()
        .find(|it| it.path.as_deref().map(|p| same_path(p, path)).unwrap_or(false))
}

fn wait_for_view_item(fv: &IFolderView2, path: &str) -> bool {
    for delay in [15u64, 25, 50, 100, 150, 250, 400, 500] {
        std::thread::sleep(Duration::from_millis(delay));
        if find_view_item(fv, path).is_some() {
            return true;
        }
    }
    false
}

/// Lightweight existence probe for one path (stops at the first match and
/// skips display-name / pidl copying).
fn view_contains_path(fv: &IFolderView2, path: &str) -> bool {
    // SAFETY: COM enumeration on the calling STA thread; every pidl is freed.
    unsafe {
        let Ok(en) = fv.Items::<IEnumIDList>(SVGIO_ALLVIEW) else {
            return false;
        };
        loop {
            let mut arr: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
            let mut fetched: u32 = 0;
            let hr = en.Next(&mut arr[..], Some(&mut fetched));
            if hr.is_err() || fetched == 0 || arr[0].is_null() {
                if !arr[0].is_null() {
                    CoTaskMemFree(Some(arr[0] as *const c_void));
                }
                return false;
            }
            let pidl = arr[0];
            let mut found = false;
            let item_res: Result<IShellItem, _> = SHCreateItemFromIDList(pidl);
            if let Ok(item) = item_res {
                if let Some(p) = shell_item_string(&item, SIGDN_FILESYSPATH) {
                    if same_path(&p, path) {
                        found = true;
                    }
                }
            }
            CoTaskMemFree(Some(pidl as *const c_void));
            if found {
                return true;
            }
        }
    }
}

/// Waits (bounded) until a re-hidden item has actually left the view
/// enumeration, so restoring `SetRedraw(true)` cannot paint the native icon.
fn wait_for_view_item_gone(fv: &IFolderView2, path: &str) -> bool {
    for delay in [0u64, 5, 10, 15, 20, 30, 40, 60, 80, 120] {
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if !view_contains_path(fv, path) {
            return true;
        }
    }
    false
}

fn read_item_client_pos(fv: &IFolderView2, pidl: &[u8]) -> Option<(i32, i32)> {
    // SAFETY: pidl is a copied child pidl valid for the call duration.
    unsafe { fv.GetItemPosition(pidl.as_ptr() as *const ITEMIDLIST).ok().map(|p| (p.x, p.y)) }
}

/// Polls `GetItemPosition` until the position reaches `target` (client coords)
/// or stays stable for two reads, replacing a fixed sleep after positioning.
fn wait_for_item_position(
    fv: &IFolderView2,
    pidl: &[u8],
    target: (i32, i32),
) -> Option<(i32, i32)> {
    let mut last = read_item_client_pos(fv, pidl);
    let mut stable = 0u32;
    for delay in [8u64, 8, 12, 16, 24, 32, 48, 64] {
        std::thread::sleep(Duration::from_millis(delay));
        let current = read_item_client_pos(fv, pidl);
        if current.is_some() && current == last {
            stable += 1;
            if current == Some(target) || stable >= 2 {
                return current;
            }
        } else {
            stable = 0;
            last = current;
        }
    }
    last
}

/// Screen position of the desktop view's client origin (virtual-screen px).
/// `GetItemPosition` / `SelectAndPositionItems` use this client coordinate space.
fn client_origin(hwnd: HWND) -> (i32, i32) {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: read-only coordinate conversion for a live window.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

/// Reads the desktop Shell view layout (S-B1). Read-only.
pub fn read_layout() -> Result<DesktopLayout, String> {
    let (fv, _view, view_hwnd) =
        desktop_view().map_err(|e| format!("desktop view unavailable: {e}"))?;
    let view_origin = client_origin(view_hwnd);
    let mut mode = FOLDERVIEWMODE::default();
    let mut image_size_dip = 0i32;
    // SAFETY: IFolderView2 methods on the STA thread.
    unsafe {
        let _ = fv.GetViewModeAndIconSize(&mut mode, &mut image_size_dip);
    }
    if image_size_dip <= 0 {
        image_size_dip = 33;
    }
    let mut spacing = POINT::default();
    // SAFETY: IFolderView::GetSpacing writes into the provided POINT.
    let spacing_ok = unsafe { fv.GetSpacing(&mut spacing) }.is_ok();
    if !spacing_ok || spacing.x <= 0 || spacing.y <= 0 {
        // Defensive fallback only; the caller logs and keeps going.
        spacing.x = 150;
        spacing.y = 166;
    }
    let flags = unsafe { fv.GetCurrentFolderFlags() }.unwrap_or(0);
    let sort_columns = unsafe { fv.GetSortColumnCount() }.unwrap_or(0).max(0) as u32;
    let items = enumerate_view(&fv)
        .into_iter()
        .filter_map(|it| {
            it.pos.map(|pos| DesktopItem {
                name: it.name,
                path: it.path,
                pos,
            })
        })
        .collect();
    Ok(DesktopLayout {
        view_hwnd: view_hwnd.0 as isize,
        view_origin,
        image_size_dip,
        spacing: (spacing.x, spacing.y),
        flags,
        sort_columns,
        items,
    })
}

// =====================================================================================
// Real icon hiding (S-B2)
// =====================================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct HideOutcome {
    pub path: String,
    /// Attributes to restore later (`orig & !(HIDDEN|SYSTEM)`), `Some` on success.
    pub restore_attrs: Option<u32>,
    pub error: Option<String>,
}

/// Sets `HIDDEN | SYSTEM` on the given EasyFolder directories (preserving their
/// other attribute bits) and triggers a desktop re-filter. Returns the saved
/// restore attributes per path.
pub fn hide_paths(desktop_path: &str, paths: Vec<String>) -> Vec<HideOutcome> {
    let mut outcomes = Vec::with_capacity(paths.len());
    let mut changed = false;
    for path in paths {
        let h = HSTRING::from(path.as_str());
        // SAFETY: plain kernel32 attribute calls; HSTRING stays alive for the call.
        let attrs = unsafe { GetFileAttributesW(&h) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            outcomes.push(HideOutcome {
                path,
                restore_attrs: None,
                error: Some("GetFileAttributesW failed".into()),
            });
            continue;
        }
        let restore_attrs = attrs & !HIDDEN_SYSTEM;
        let new_attrs = attrs | FILE_ATTRIBUTE_DIRECTORY.0 | HIDDEN_SYSTEM;
        // SAFETY: setting attributes on our own EasyFolder directory.
        match unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(new_attrs)) } {
            Ok(()) => {
                if new_attrs != attrs {
                    changed = true;
                }
                outcomes.push(HideOutcome {
                    path,
                    restore_attrs: Some(restore_attrs),
                    error: None,
                });
            }
            Err(e) => outcomes.push(HideOutcome {
                path,
                restore_attrs: None,
                error: Some(e.to_string()),
            }),
        }
    }
    if changed {
        notify_desktop_updated(desktop_path);
    }
    outcomes
}

// =====================================================================================
// Restore real icons + positions (S-B2 / S-B3)
// =====================================================================================

/// Pixel tolerance when checking a read-back icon position against `saved_pos`
/// (positions are grid-snapped; allow minor DPI rounding only).
pub const RESTORE_POS_TOLERANCE_PX: i32 = 2;

/// True when two screen icon positions describe the same cell.
pub fn restore_pos_matches(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= RESTORE_POS_TOLERANCE_PX && (a.1 - b.1).abs() <= RESTORE_POS_TOLERANCE_PX
}

/// What to do when a restore cannot be verified (positioning failed, the view
/// was unavailable, `SaveViewState` failed or the final position differs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePolicy {
    /// Put `HIDDEN|SYSTEM` back so the next start's crash recovery re-applies
    /// `desktopFallback` instead of letting Explorer reflow the icon. Used by
    /// the quit / session-end path and startup crash recovery.
    RehideOnFailure,
    /// Leave the icon visible even if positioning failed (explicit "show real
    /// icons" / degraded modes where hiding does not apply).
    KeepVisibleOnFailure,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RestoreTarget {
    pub path: String,
    /// `Some(attrs)` → restore exactly these attributes;
    /// `None` → clear `HIDDEN|SYSTEM` from the current attributes (crash recovery).
    pub restore_attrs: Option<u32>,
    /// Last known icon top-left in virtual-screen physical pixels.
    pub saved_pos: Option<(i32, i32)>,
}

/// Per-target verification result of one restore run.
#[derive(Debug, Clone, PartialEq)]
pub struct RestoreItemOutcome {
    pub path: String,
    pub saved_pos: Option<(i32, i32)>,
    /// Attributes no longer contain `HIDDEN|SYSTEM` (icon is visible on disk).
    pub attrs_restored: bool,
    /// Item was found in the desktop view after clearing attributes.
    pub seen_in_view: bool,
    /// `SelectAndPositionItems` succeeded for this target.
    pub positioned: bool,
    /// Result of the single `SaveViewState` call that persisted this target's
    /// position; `None` when nothing was positioned.
    pub save_view_state_ok: Option<bool>,
    /// Final absolute position read back from the view.
    pub final_pos: Option<(i32, i32)>,
    /// True when the target needed no positioning or its final position
    /// matched `saved_pos` within tolerance.
    pub matches_saved_pos: bool,
    /// Under `RehideOnFailure`: the folder was put back to `HIDDEN|SYSTEM`.
    pub rehidden: bool,
    pub error: Option<String>,
}

impl RestoreItemOutcome {
    /// True when attributes were restored and, if a position was requested, the
    /// icon was positioned, persisted and verified at that position.
    pub fn ok(&self) -> bool {
        if self.error.is_some() || !self.attrs_restored {
            return false;
        }
        match self.saved_pos {
            None => true,
            Some(_) => {
                self.positioned
                    && self.save_view_state_ok == Some(true)
                    && self.matches_saved_pos
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RestoreOutcome {
    pub items: Vec<RestoreItemOutcome>,
    /// The desktop view was available during this restore.
    pub view_available: bool,
    /// Whether a `SaveViewState` call was attempted.
    pub save_attempted: bool,
    /// Result of the single `SaveViewState` call, when attempted.
    pub save_view_state_ok: Option<bool>,
}

impl RestoreOutcome {
    pub fn total(&self) -> usize {
        self.items.len()
    }

    pub fn attrs_restored(&self) -> usize {
        self.items.iter().filter(|it| it.attrs_restored).count()
    }

    pub fn seen_count(&self) -> usize {
        self.items.iter().filter(|it| it.seen_in_view).count()
    }

    pub fn positioned(&self) -> usize {
        self.items.iter().filter(|it| it.positioned).count()
    }

    /// Targets that requested a position (have `saved_pos`).
    pub fn needs_position(&self) -> usize {
        self.items.iter().filter(|it| it.saved_pos.is_some()).count()
    }

    pub fn matched(&self) -> usize {
        self.items
            .iter()
            .filter(|it| it.saved_pos.is_some() && it.matches_saved_pos)
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.items.iter().filter(|it| !it.ok()).count()
    }

    pub fn rehidden(&self) -> usize {
        self.items.iter().filter(|it| it.rehidden).count()
    }

    pub fn all_ok(&self) -> bool {
        self.items.iter().all(|it| it.ok())
    }

    pub fn summary(&self) -> String {
        let save = match self.save_view_state_ok {
            Some(true) => "ok",
            Some(false) => "failed",
            None => "n/a",
        };
        format!(
            "total={} attrsRestored={}/{} seen={}/{} positioned={}/{} saveViewState={} matched={}/{} failed={} rehidden={}",
            self.total(),
            self.attrs_restored(),
            self.total(),
            self.seen_count(),
            self.total(),
            self.positioned(),
            self.needs_position(),
            save,
            self.matched(),
            self.needs_position(),
            self.failed_count(),
            self.rehidden(),
        )
    }

    /// Logs the honest restore result: one summary line plus one warning per
    /// unverified target (never report attribute restores as full success).
    pub fn log_summary(&self, context: &str) {
        if self.all_ok() {
            log::info!("desktop: {context}: {}", self.summary());
        } else {
            log::warn!("desktop: {context}: {}", self.summary());
        }
        for item in &self.items {
            if !item.ok() {
                log::warn!(
                    "desktop: {context}: restore issue for '{}': {} (saved={:?}, final={:?}, rehidden={})",
                    item.path,
                    item.error.as_deref().unwrap_or("position not verified"),
                    item.saved_pos,
                    item.final_pos,
                    item.rehidden
                );
            }
        }
    }
}

/// Restores real desktop icons (clears hidden attributes) and re-applies their
/// saved positions inside a single `SetRedraw(false/true)` bracket (S-B2 flow:
/// clear attrs → re-filter → wait for appearance → `SelectAndPositionItems` →
/// `SaveViewState` → verify final positions).
///
/// Unlike the earlier implementation, every target reports whether it was
/// actually seen, positioned, saved and verified; under `RehideOnFailure` a
/// failed restore puts `HIDDEN|SYSTEM` back so the next start's crash recovery
/// can place the folder from `desktopFallback`.
pub fn restore_and_reposition(
    desktop_path: &str,
    targets: Vec<RestoreTarget>,
    policy: RestorePolicy,
) -> RestoreOutcome {
    let mut outcome = RestoreOutcome::default();
    if targets.is_empty() {
        return outcome;
    }
    let view = desktop_view().ok();
    outcome.view_available = view.is_some();
    let view_origin = view
        .as_ref()
        .map(|(_, _, hwnd)| client_origin(*hwnd))
        .unwrap_or((0, 0));
    let mut redraw_off = false;
    if let Some((fv, _sv, _hwnd)) = &view {
        // SAFETY: IFolderView2::SetRedraw on the STA thread.
        if unsafe { fv.SetRedraw(false) }.is_ok() {
            redraw_off = true;
        }
    }

    let n = targets.len();
    let mut items: Vec<RestoreItemOutcome> = targets
        .iter()
        .map(|t| RestoreItemOutcome {
            path: t.path.clone(),
            saved_pos: t.saved_pos,
            attrs_restored: false,
            seen_in_view: false,
            positioned: false,
            save_view_state_ok: None,
            final_pos: None,
            matches_saved_pos: t.saved_pos.is_none(),
            rehidden: false,
            error: None,
        })
        .collect();

    // 1) Clear hidden attributes for targets that still carry them. Already
    //    visible targets (startup correction) need no attribute write. Under
    //    RehideOnFailure, never make an icon visible when the view is missing
    //    and a position must be applied — keep it hidden for crash recovery.
    let mut attrs_changed = false;
    for (i, target) in targets.iter().enumerate() {
        let h = HSTRING::from(target.path.as_str());
        // SAFETY: plain attribute calls with a valid wide path.
        let current = unsafe { GetFileAttributesW(&h) };
        if current == INVALID_FILE_ATTRIBUTES {
            items[i].error = Some("folder not found (GetFileAttributesW failed)".into());
            continue;
        }
        let was_hidden = (current & HIDDEN_SYSTEM) == HIDDEN_SYSTEM;
        if !was_hidden {
            items[i].attrs_restored = true;
            continue;
        }
        if view.is_none()
            && target.saved_pos.is_some()
            && policy == RestorePolicy::RehideOnFailure
        {
            items[i].error = Some("desktop view unavailable; icon kept hidden".into());
            continue;
        }
        let restore = target
            .restore_attrs
            .unwrap_or_else(|| current & !HIDDEN_SYSTEM);
        match unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(restore)) } {
            Ok(()) => {
                items[i].attrs_restored = true;
                attrs_changed = true;
            }
            Err(e) => {
                items[i].error = Some(format!("clear hidden attributes failed: {e}"));
            }
        }
    }
    if attrs_changed {
        notify_desktop_updated(desktop_path);
    }

    // 2) Wait for items that need a position to show up in the desktop view.
    let mut seen: Vec<Option<ViewItem>> = (0..n).map(|_| None).collect();
    if let Some((fv, sv, _hwnd)) = &view {
        let mut remaining: Vec<usize> = (0..n)
            .filter(|&i| items[i].attrs_restored && targets[i].saved_pos.is_some())
            .collect();
        let assign_seen = |view_items: &[ViewItem],
                           remaining: &mut Vec<usize>,
                           seen: &mut Vec<Option<ViewItem>>| {
            remaining.retain(|&i| {
                let target = &targets[i];
                match view_items.iter().find(|it| {
                    it.path
                        .as_deref()
                        .map(|p| same_path(p, &target.path))
                        .unwrap_or(false)
                }) {
                    Some(it) => {
                        seen[i] = Some(ViewItem {
                            name: it.name.clone(),
                            path: it.path.clone(),
                            pidl: it.pidl.clone(),
                            pos: it.pos,
                        });
                        false
                    }
                    None => true,
                }
            });
        };
        if !remaining.is_empty() {
            // Check immediately first (already-visible targets need no wait).
            let view_items = enumerate_view(fv);
            assign_seen(&view_items, &mut remaining, &mut seen);
            for delay in [15u64, 25, 50, 100, 150, 250, 400, 500, 500] {
                if remaining.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(delay));
                let view_items = enumerate_view(fv);
                assign_seen(&view_items, &mut remaining, &mut seen);
            }
        }

        for i in 0..n {
            if targets[i].saved_pos.is_none() || !items[i].attrs_restored {
                continue;
            }
            match &seen[i] {
                Some(it) => {
                    items[i].seen_in_view = true;
                    items[i].final_pos = it
                        .pos
                        .map(|(x, y)| (x + view_origin.0, y + view_origin.1));
                }
                None => {
                    items[i].error = Some("item did not appear in desktop view".into());
                }
            }
        }

        // 3) Position each visible target back to its saved position.
        let mut any_positioned = false;
        for (i, target) in targets.iter().enumerate() {
            let Some(item) = &seen[i] else { continue };
            let Some((x, y)) = target.saved_pos else {
                continue;
            };
            if items[i].error.is_some() {
                continue;
            }
            // Positions in the folder view use client coordinates.
            let pt = POINT {
                x: x - view_origin.0,
                y: y - view_origin.1,
            };
            let ptrs: [*const ITEMIDLIST; 1] = [item.pidl.as_ptr() as *const ITEMIDLIST];
            // SAFETY: SelectAndPositionItems with a copied child pidl + target point.
            match unsafe {
                fv.SelectAndPositionItems(
                    1,
                    ptrs.as_ptr(),
                    Some(&pt as *const POINT),
                    SVSI_POSITIONITEM.0 as u32,
                )
            } {
                Ok(()) => {
                    items[i].positioned = true;
                    any_positioned = true;
                }
                Err(e) => {
                    log::warn!(
                        "shell: SelectAndPositionItems failed for '{}': {e}",
                        target.path
                    );
                    items[i].error = Some(format!("SelectAndPositionItems failed: {e}"));
                }
            }
        }

        // 4) Persist the layout once, then poll until positions converge and
        //    verify each target against its saved position.
        if any_positioned {
            outcome.save_attempted = true;
            // SAFETY: persist the desktop icon layout.
            let save = unsafe { sv.SaveViewState() };
            let save_ok = match &save {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("shell: SaveViewState failed during restore: {e}");
                    false
                }
            };
            outcome.save_view_state_ok = Some(save_ok);
            for item in items.iter_mut() {
                if item.positioned {
                    item.save_view_state_ok = Some(save_ok);
                    if !save_ok && item.error.is_none() {
                        item.error = Some("SaveViewState failed".into());
                    }
                }
            }
            let waiting: Vec<usize> = (0..n).filter(|&i| items[i].positioned).collect();
            let read_position = |view_items: &[ViewItem], i: usize| -> Option<(i32, i32)> {
                view_items
                    .iter()
                    .find(|it| {
                        it.path
                            .as_deref()
                            .map(|p| same_path(p, &targets[i].path))
                            .unwrap_or(false)
                    })
                    .and_then(|it| it.pos)
                    .map(|(x, y)| (x + view_origin.0, y + view_origin.1))
            };
            for delay in [16u64, 24, 32, 48, 64, 80, 100, 120, 160] {
                let view_items = enumerate_view(fv);
                let all_match = waiting.iter().all(|&i| {
                    let Some(saved) = targets[i].saved_pos else {
                        return true;
                    };
                    read_position(&view_items, i)
                        .map(|p| restore_pos_matches(p, saved))
                        .unwrap_or(false)
                });
                if all_match {
                    break;
                }
                std::thread::sleep(Duration::from_millis(delay));
            }
            let view_items = enumerate_view(fv);
            for i in 0..n {
                if targets[i].saved_pos.is_none() || !items[i].attrs_restored {
                    continue;
                }
                let pos = read_position(&view_items, i);
                if let Some(p) = pos {
                    items[i].final_pos = Some(p);
                }
                let saved = targets[i].saved_pos.unwrap_or_default();
                items[i].matches_saved_pos = pos
                    .map(|p| restore_pos_matches(p, saved))
                    .unwrap_or(false);
                if items[i].error.is_none() {
                    if !items[i].seen_in_view {
                        // error already set above
                    } else if !items[i].positioned {
                        items[i].error = Some("item was not positioned".into());
                    } else if items[i].save_view_state_ok != Some(true) {
                        // error already set when SaveViewState failed
                    } else if !items[i].matches_saved_pos {
                        items[i].error = Some(format!(
                            "final position {:?} does not match saved position {:?}",
                            items[i].final_pos, items[i].saved_pos
                        ));
                    }
                }
            }
        }
    } else {
        for i in 0..n {
            if targets[i].saved_pos.is_some() && items[i].error.is_none() {
                items[i].error = Some("desktop view unavailable".into());
                items[i].matches_saved_pos = false;
            }
        }
    }

    // 5) Failure policy: re-hide failed targets so the next start's crash
    //    recovery can place them from `desktopFallback`.
    if policy == RestorePolicy::RehideOnFailure {
        let mut rehide_changed = false;
        for i in 0..n {
            if items[i].ok() || !items[i].attrs_restored {
                continue;
            }
            let h = HSTRING::from(targets[i].path.as_str());
            // SAFETY: plain attribute call on the EasyFolder directory.
            let current = unsafe { GetFileAttributesW(&h) };
            if current == INVALID_FILE_ATTRIBUTES {
                continue;
            }
            let visible_attrs = targets[i]
                .restore_attrs
                .unwrap_or_else(|| current & !HIDDEN_SYSTEM);
            let hidden_attrs = visible_attrs | HIDDEN_SYSTEM;
            match unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(hidden_attrs)) } {
                Ok(()) => {
                    items[i].rehidden = true;
                    items[i].attrs_restored = false;
                    rehide_changed = true;
                }
                Err(e) => {
                    log::warn!(
                        "shell: failed to re-hide '{}' after incomplete restore: {e}",
                        targets[i].path
                    );
                }
            }
        }
        if rehide_changed {
            notify_desktop_updated(desktop_path);
            if let Some((fv, _sv, _hwnd)) = &view {
                for item in items.iter().filter(|it| it.rehidden) {
                    let _ = wait_for_view_item_gone(fv, &item.path);
                }
            }
        }
    }

    if redraw_off {
        if let Some((fv, _sv, _hwnd)) = &view {
            // SAFETY: always re-enable redraw.
            let _ = unsafe { fv.SetRedraw(true) };
        }
    }

    outcome.items = items;
    outcome
}

// =====================================================================================
// Drag write-back (S-B3)
// =====================================================================================

#[derive(Debug, Clone, PartialEq)]
pub enum MoveOutcome {
    Moved {
        final_pos: (i32, i32),
    },
    Degraded {
        reason: String,
        final_pos: Option<(i32, i32)>,
    },
    Failed(String),
}

/// Writes a new desktop position for one EasyFolder folder:
/// `SelectAndPositionItems(SVSI_POSITIONITEM)` + `SaveViewState()`.
///
/// Hidden items must be visible in the Shell view to be positioned, so a hidden
/// folder is briefly un-hidden inside `SetRedraw(false)` and hidden again right
/// after the write-back. Auto-arrange / sorted views skip the write-back.
pub fn move_item(desktop_path: &str, path: String, target_pos: (i32, i32)) -> MoveOutcome {
    let (fv, sv, view_hwnd) = match desktop_view() {
        Ok(v) => v,
        Err(e) => return MoveOutcome::Failed(format!("desktop view unavailable: {e}")),
    };
    let view_origin = client_origin(view_hwnd);
    let flags = unsafe { fv.GetCurrentFolderFlags() }.unwrap_or(0);
    let sort_columns = unsafe { fv.GetSortColumnCount() }.unwrap_or(0).max(0);
    let degraded = if (flags & FWF_AUTOARRANGE) != 0 {
        Some("auto-arrange")
    } else if sort_columns > 0 {
        Some("sort")
    } else {
        None
    };
    let h = HSTRING::from(path.as_str());
    let current_attrs = unsafe { GetFileAttributesW(&h) };
    if current_attrs == INVALID_FILE_ATTRIBUTES {
        return MoveOutcome::Failed("folder not found".into());
    }
    let was_hidden = (current_attrs & HIDDEN_SYSTEM) == HIDDEN_SYSTEM;
    if let Some(reason) = degraded {
        // Degrade: never write a position while Explorer owns the layout.
        let final_pos = if was_hidden {
            None
        } else {
            find_view_item(&fv, &path)
                .and_then(|it| it.pos)
                .map(|(x, y)| (x + view_origin.0, y + view_origin.1))
        };
        return MoveOutcome::Degraded {
            reason: reason.to_string(),
            final_pos,
        };
    }

    // SAFETY: IFolderView2::SetRedraw(false) suppresses flicker of the temporary
    // unhide/hide while writing the position.
    let _ = unsafe { fv.SetRedraw(false) };
    let result = (|| -> MoveOutcome {
        if was_hidden {
            let visible = current_attrs & !HIDDEN_SYSTEM;
            if unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(visible)) }.is_err() {
                return MoveOutcome::Failed("failed to unhide item for positioning".into());
            }
            notify_desktop_updated(desktop_path);
            if !wait_for_view_item(&fv, &path) {
                return MoveOutcome::Failed("item did not reappear in desktop view".into());
            }
        }
        let Some(item) = find_view_item(&fv, &path) else {
            return MoveOutcome::Failed("item not found in desktop view".into());
        };
        // Positions in the folder view use client coordinates.
        let pt = POINT {
            x: target_pos.0 - view_origin.0,
            y: target_pos.1 - view_origin.1,
        };
        let ptrs: [*const ITEMIDLIST; 1] = [item.pidl.as_ptr() as *const ITEMIDLIST];
        // SAFETY: SelectAndPositionItems with a copied child pidl + target point.
        if let Err(e) = unsafe {
            fv.SelectAndPositionItems(
                1,
                ptrs.as_ptr(),
                Some(&pt as *const POINT),
                SVSI_POSITIONITEM.0 as u32,
            )
        } {
            return MoveOutcome::Failed(format!("SelectAndPositionItems failed: {e}"));
        }
        if let Err(e) = unsafe { sv.SaveViewState() } {
            log::warn!("shell: SaveViewState failed after move: {e}");
        }
        let final_pos = wait_for_item_position(&fv, &item.pidl, (pt.x, pt.y))
            .map(|(x, y)| (x + view_origin.0, y + view_origin.1))
            .unwrap_or(target_pos);
        MoveOutcome::Moved { final_pos }
    })();

    if was_hidden {
        // Restore the hidden attributes (best effort); the icon leaves the view again.
        let _ = unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(current_attrs)) };
        notify_desktop_updated(desktop_path);
        // Keep redraw suppressed until the re-filter removed the item; otherwise
        // Explorer can paint the native folder icon for a frame (ghost image).
        if !wait_for_view_item_gone(&fv, &path) {
            log::debug!("shell: re-hidden item still in view after wait; restoring redraw");
        }
    }
    let _ = unsafe { fv.SetRedraw(true) };
    result
}

// =====================================================================================
// Icon extraction (S-B6)
// =====================================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct IconRequest {
    /// Cache key returned back to the caller.
    pub key: String,
    pub path: String,
    /// Physical icon size in pixels (`round(imageSize × scale)`).
    pub px: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Extracts folder icons at the exact physical pixel size (S-B6). Must run on
/// the COM STA pool.
pub fn extract_icons(requests: Vec<IconRequest>) -> Vec<(String, Option<IconBitmap>)> {
    requests
        .into_iter()
        .map(|req| {
            let bitmap = extract_one_icon(&req.path, req.px.max(1) as u32);
            (req.key, bitmap)
        })
        .collect()
}

fn extract_one_icon(path: &str, px: u32) -> Option<IconBitmap> {
    // SAFETY: COM STA thread; GDI objects are released before returning.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(
            &HSTRING::from(path),
            None::<&windows::Win32::System::Com::IBindCtx>,
        )
        .ok()?;
        let hbitmap = factory
            .GetImage(
                SIZE {
                    cx: px as i32,
                    cy: px as i32,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        if hbitmap.is_invalid() {
            return None;
        }
        let result = (|| -> Option<IconBitmap> {
            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbitmap.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut c_void),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                return None;
            }
            let width = bmp.bmWidth as u32;
            let height = bmp.bmHeight as u32;
            let hdc = GetDC(None);
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bmp.bmWidth,
                biHeight: -bmp.bmHeight, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = GetDIBits(
                hdc,
                hbitmap,
                0,
                height,
                Some(pixels.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, hdc);
            if lines == 0 {
                return None;
            }
            let mut rgba = Vec::with_capacity(pixels.len());
            for p in pixels.chunks_exact(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
            if width == px && height == px {
                return Some(IconBitmap {
                    width: px,
                    height: px,
                    rgba,
                });
            }
            let img = image::RgbaImage::from_raw(width, height, rgba)?;
            let resized =
                image::imageops::resize(&img, px, px, image::imageops::FilterType::Lanczos3);
            Some(IconBitmap {
                width: px,
                height: px,
                rgba: resized.into_raw(),
            })
        })();
        let _ = DeleteObject(HGDIOBJ(hbitmap.0));
        result
    }
}

// =====================================================================================
// Helpers shared with the overlay thread
// =====================================================================================

/// Builds a `GridGeom` for a monitor from a layout's icon size + spacing.
pub fn grid_geom_for_monitor(
    layout: &DesktopLayout,
    scale: f64,
    monitor_origin: (i32, i32),
) -> GridGeom {
    GridGeom::new(
        icon_px_for(layout.image_size_dip, scale),
        layout.spacing,
        scale,
        monitor_origin,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_path_ignores_case_and_trailing_separators() {
        assert!(same_path(r"C:\Users\A\Desktop\工具", r"c:\users\a\desktop\工具\"));
        assert!(same_path(r"C:\Users\A\Desktop\工具\\", r"C:\Users\A\Desktop\工具"));
        assert!(!same_path(r"C:\Users\A\Desktop\工具", r"C:\Users\A\Desktop\工具2"));
        assert!(same_path(r"c:\USERS\a\desktop\App", r"C:\Users\A\Desktop\app"));
        assert!(!same_path(r"C:\Users\A\Desktop\App", r"C:\Users\B\Desktop\app"));
    }

    #[test]
    fn layout_helpers_expose_geometry_and_degradation() {
        let layout = DesktopLayout {
            view_hwnd: 1,
            view_origin: (0, 0),
            image_size_dip: 33,
            spacing: (150, 166),
            flags: FWF_SNAPTOGRID,
            sort_columns: 0,
            items: vec![
                DesktopItem {
                    name: "A".into(),
                    path: Some(r"C:\Users\A\Desktop\A".into()),
                    pos: (42, 2),
                },
                DesktopItem {
                    name: "B".into(),
                    path: None,
                    pos: (192, 2),
                },
            ],
        };
        assert!(!layout.auto_arrange());
        assert!(!layout.sorted());
        assert_eq!(layout.writeback_degraded(), None);
        assert_eq!(layout.abs_pos(&layout.items[0]), (42, 2));
        assert_eq!(layout.occupied_abs_positions().len(), 2);
        assert!(layout.item_by_path(r"c:\users\a\desktop\a").is_some());
        assert!(layout.item_by_path(r"C:\Users\A\Desktop\missing").is_none());

        let degraded = DesktopLayout {
            flags: FWF_AUTOARRANGE,
            ..layout.clone()
        };
        assert_eq!(degraded.writeback_degraded(), Some("auto-arrange"));
        let sorted = DesktopLayout {
            sort_columns: 1,
            ..layout.clone()
        };
        assert_eq!(sorted.writeback_degraded(), Some("sort"));

        let geom = grid_geom_for_monitor(&layout, 2.0, (0, 0));
        assert_eq!(geom.icon_px, 66);
        assert_eq!(geom.spacing, (150, 166));
        assert_eq!(geom.cell_to_abs(0, 0), (42, 2));
    }

    #[test]
    fn restore_outcome_only_counts_verified_positions_as_ok() {
        let good = RestoreItemOutcome {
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
        };
        assert!(good.ok());

        // Attributes restored but the item was never seen: not a success.
        let unseen = RestoreItemOutcome {
            seen_in_view: false,
            positioned: false,
            save_view_state_ok: None,
            matches_saved_pos: false,
            error: Some("item did not appear in desktop view".into()),
            ..good.clone()
        };
        assert!(!unseen.ok());

        // Positioned but SaveViewState failed: not a success.
        let unsaved = RestoreItemOutcome {
            save_view_state_ok: Some(false),
            error: Some("SaveViewState failed".into()),
            ..good.clone()
        };
        assert!(!unsaved.ok());

        // Final position differs from the saved one: not a success.
        let drifted = RestoreItemOutcome {
            final_pos: Some((192, 832)),
            matches_saved_pos: false,
            error: Some("final position differs".into()),
            ..good.clone()
        };
        assert!(!drifted.ok());

        // No saved_pos: attribute restore alone is enough.
        let attrs_only = RestoreItemOutcome {
            saved_pos: None,
            seen_in_view: false,
            positioned: false,
            save_view_state_ok: None,
            final_pos: None,
            matches_saved_pos: true,
            ..good.clone()
        };
        assert!(attrs_only.ok());

        let outcome = RestoreOutcome {
            items: vec![good.clone(), drifted],
            view_available: true,
            save_attempted: true,
            save_view_state_ok: Some(false),
        };
        assert!(!outcome.all_ok());
        assert_eq!(outcome.total(), 2);
        assert_eq!(outcome.attrs_restored(), 2);
        assert_eq!(outcome.seen_count(), 2);
        assert_eq!(outcome.positioned(), 2);
        assert_eq!(outcome.needs_position(), 2);
        assert_eq!(outcome.matched(), 1);
        assert_eq!(outcome.failed_count(), 1);
        let summary = outcome.summary();
        assert!(summary.contains("positioned=2/2"), "{summary}");
        assert!(summary.contains("saveViewState=failed"), "{summary}");
        assert!(summary.contains("matched=1/2"), "{summary}");
        assert!(summary.contains("failed=1"), "{summary}");

        // Re-hidden failures are reported but not counted as restored.
        let rehidden = RestoreItemOutcome {
            attrs_restored: false,
            rehidden: true,
            seen_in_view: false,
            positioned: false,
            save_view_state_ok: Some(true),
            matches_saved_pos: false,
            error: Some("item did not appear in desktop view".into()),
            ..good
        };
        assert!(rehidden.rehidden);
        assert!(!rehidden.attrs_restored);
        assert!(!rehidden.ok());

        assert!(restore_pos_matches((2442, 500), (2444, 501)));
        assert!(!restore_pos_matches((2442, 500), (2445, 500)));
    }

    #[test]
    fn show_super_hidden_query_does_not_panic() {
        // Read-only registry probe: value depends on the user's Explorer settings.
        let _ = show_super_hidden_enabled();
    }

    #[test]
    fn read_layout_is_read_only_and_tolerates_missing_view() {
        // SAFETY: initialise COM on this test thread before querying Shell views.
        let inited = unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            )
        };
        let _ = inited;
        match read_layout() {
            Ok(layout) => {
                assert!(layout.image_size_dip > 0);
                assert!(layout.spacing.0 > 0 && layout.spacing.1 > 0);
                // The desktop view itself is a live Explorer window.
                assert_ne!(layout.view_hwnd, 0);
            }
            Err(e) => {
                // Headless / no Explorer session: graceful error is acceptable.
                assert!(!e.is_empty());
            }
        }
    }
}
