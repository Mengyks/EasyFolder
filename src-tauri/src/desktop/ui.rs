//! Desktop overlay UI thread: real desktop-icon layout (Shell view via the COM
//! STA pool), real-icon hide/restore, desktop-icon-level painting, drag with
//! grid snap + position write-back, and show/hide lifecycle (docs/05 §4–§8,
//! docs/02 §4.5).

use crate::core::model::FolderEntry;
use crate::core::model::{
    AddRejectCode, AddResult, DesktopFallback, ItemOrigin, Rect, ToastPayload, ToastTone,
};
use crate::desktop::drop::{extract_hdrop_paths, TileDropTarget};
use crate::desktop::layout::{self, GridGeom};
use crate::desktop::monitor::{self, MonitorInfo};
use crate::desktop::render::{render_overlay, IconStore, RenderResources, TileDraw, PH_FOLDER};
use crate::desktop::restore_state::{self, MismatchCandidate, StartupDecision};
use crate::desktop::shell::{
    self, DesktopLayout, IconRequest, MoveOutcome, RestoreOutcome, RestorePolicy, RestoreTarget,
};
use crate::desktop::surface::OverlaySurface;
use crate::desktop::zorder;
use crate::desktop::{
    post_to_controller, HiddenSnapshot, Registry, WM_APP_DROP_DONE, WM_APP_REFRESH, WM_APP_SHUTDOWN,
    WM_APP_ZORDER,
};
use crate::state::AppState;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HWND, HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CombineRgn, CreateRectRgn, DeleteObject, EndPaint, SetWindowRgn, HGDIOBJ, HRGN,
    PAINTSTRUCT, RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    IDropTarget, OleInitialize, RegisterDragDrop, RevokeDragDrop, DROPEFFECT, DROPEFFECT_COPY,
    DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, IsWindow, KillTimer, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TrackPopupMenuEx, TranslateMessage, IDC_ARROW, MA_NOACTIVATE, MF_STRING, MSG, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WINDOW_EX_STYLE, WNDCLASSEXW, WM_CAPTURECHANGED, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NULL, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WS_POPUP,
};
use windows::Win32::UI::Accessibility::{UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_THEMECHANGED: u32 = 0x001F;

const TIMER_ZORDER: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_RETRY: usize = 3;
const TIMER_REFRESH: usize = 4;
const TIMER_SYNC: usize = 5;
const TIMER_DRAG: usize = 6;

const MENU_OPEN: usize = 1;
const MENU_RENAME: usize = 2;
const MENU_DELETE: usize = 3;

const ZORDER_DEBOUNCE_MS: u32 = 80;
const REFRESH_DEBOUNCE_MS: u32 = 80;
const ANIM_FRAME_MS: u32 = 30;
const NEW_TILE_HIGHLIGHT_MS: u64 = 600;
const DRAG_THRESHOLD_DIP: f64 = 5.0;
const DRAG_TIMER_MS: u32 = 40;
const SYNC_RETRY_MS: u32 = 220;
const MAX_SYNC_RETRIES: u32 = 20;

const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;

thread_local! {
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

fn current_ui<R>(f: impl FnOnce(&mut UiState) -> R) -> Option<R> {
    UI.with(|cell| {
        match cell.try_borrow_mut() {
            Ok(mut borrow) => borrow.as_mut().map(f),
            Err(_) => {
                log::warn!("desktop UI state re-entrant borrow skipped");
                None
            }
        }
    })
}

pub struct Overlay {
    pub hwnd: HWND,
    pub monitor: MonitorInfo,
    pub surface: OverlaySurface,
    pub drop_target: Option<IDropTarget>,
    pub visible: bool,
}

/// One EasyFolder overlay icon mapped to its real desktop icon geometry.
#[derive(Clone)]
struct IconTile {
    folder_id: String,
    name: String,
    path: PathBuf,
    monitor_id: String,
    /// Icon top-left in DIP relative to the monitor work area.
    x: f64,
    y: f64,
    /// Icon size in DIP (`imageSize`).
    size_dip: f64,
    /// Grid pitch in DIP (for the tile's monitor scale).
    pitch_dip: (f64, f64),
    icon_px: i32,
    icon_key: String,
    /// Absolute (virtual-screen) icon top-left in physical px.
    abs_pos: (i32, i32),
    /// Screen hit rect (left, top, width, height) in physical px.
    hit_abs: (i32, i32, i32, i32),
    /// Degraded `ShowSuperHidden=1`: real icon visible; overlay draws nothing.
    hit_only: bool,
}

impl IconTile {
    fn rect(&self) -> Rect {
        Rect {
            monitor_id: self.monitor_id.clone(),
            x: self.x,
            y: self.y,
            width: self.size_dip,
            height: self.size_dip,
        }
    }
}

#[derive(Clone)]
struct HiddenRecord {
    path: PathBuf,
    /// Attributes with `HIDDEN|SYSTEM` cleared, restored on show/exit.
    restore_attrs: Option<u32>,
}

#[derive(Clone)]
struct DragState {
    folder_id: String,
    press_monitor: String,
    start_screen: (i32, i32),
    /// Cursor offset from the icon top-left when pressed.
    grab_offset: (i32, i32),
    dragging: bool,
    /// Floating icon top-left (screen physical px) while dragging.
    float_abs: (i32, i32),
    orig_abs: (i32, i32),
    /// Per-drag move handling stats (logged once on drop, never per frame).
    move_count: u32,
    move_ns: u64,
}

/// Small layered window that shows the floating drag icon. Dedicating a tiny
/// window to the ghost keeps each mouse-move frame down to a `SetWindowPos`
/// instead of a full-surface redraw + full-screen `UpdateLayeredWindow`.
struct DragGhost {
    hwnd: HWND,
    surface: OverlaySurface,
    /// Screen position of the ghost cell's top-left corner.
    pos: (i32, i32),
    folder_id: String,
    icon_px: i32,
    scale: f64,
    visible: bool,
}

/// Layout parameters returned by a drop job's fresh Shell read.
#[derive(Clone)]
struct DropLayoutMeta {
    view_hwnd: isize,
    image_size_dip: i32,
    spacing: (i32, i32),
    flags: u32,
    sort_columns: u32,
}

impl DropLayoutMeta {
    fn from_layout(layout: &DesktopLayout) -> Self {
        Self {
            view_hwnd: layout.view_hwnd,
            image_size_dip: layout.image_size_dip,
            spacing: layout.spacing,
            flags: layout.flags,
            sort_columns: layout.sort_columns,
        }
    }
}

/// Data captured on the UI thread and handed to an STA drop job.
#[derive(Clone)]
struct DropJobInput {
    folder_id: String,
    path: String,
    desktop_path: String,
    orig_abs: (i32, i32),
    preview_pos: (i32, i32),
    release_float: (i32, i32),
    monitor_scale: f64,
    monitor_work_rect: (i32, i32, i32, i32),
    monitor_origin: (i32, i32),
    folder_paths: Vec<String>,
    other_occupied: Vec<(i32, i32)>,
}

#[derive(Clone)]
enum DropResult {
    Moved { final_pos: (i32, i32) },
    SnapBack,
    NoCell,
    Degraded {
        reason: String,
        final_pos: Option<(i32, i32)>,
    },
    Failed {
        reason: String,
        layout_pos: Option<(i32, i32)>,
    },
    Cancelled { reason: String },
}

/// Result of an async drop write-back, queued for the UI thread.
struct DropCompletion {
    folder_id: String,
    orig_pos: (i32, i32),
    preview_pos: (i32, i32),
    layout: Option<DropLayoutMeta>,
    result: DropResult,
}

/// Last read desktop layout parameters (used to place icons & snap drags).
#[derive(Clone)]
struct LayoutState {
    view_hwnd: isize,
    image_size_dip: i32,
    spacing: (i32, i32),
    flags: u32,
    sort_columns: u32,
}

impl LayoutState {
    fn grid_for(&self, monitor: &MonitorInfo) -> GridGeom {
        let scale = monitor.work_area.scale;
        GridGeom::new(
            layout::icon_px_for(self.image_size_dip, scale),
            self.spacing,
            scale,
            (monitor.monitor_rect_phys.0, monitor.monitor_rect_phys.1),
        )
    }
}

pub struct UiState {
    state: Arc<AppState>,
    registry: Arc<RwLock<Registry>>,
    controller: HWND,
    hinstance: HINSTANCE,
    monitors: Vec<MonitorInfo>,
    overlays: HashMap<String, Overlay>,
    tiles: Vec<IconTile>,
    /// Known icon screen positions by folder id (survives hiding/renames).
    positions: HashMap<String, (i32, i32)>,
    /// Real desktop icons currently hidden by us.
    hidden: HashMap<String, HiddenRecord>,
    layout: Option<LayoutState>,
    /// Folder snapshot from the last full refresh (for lightweight rebuilds).
    folders: Vec<FolderEntry>,
    /// Non-EasyFolder desktop item positions from the last layout read.
    desktop_item_abs: Vec<(i32, i32)>,
    hover: Option<String>,
    drag: Option<DragState>,
    /// Floating drag icon window (separate from the base overlays).
    ghost: Option<DragGhost>,
    /// Reusable hidden window backing `ghost`.
    ghost_window: Option<HWND>,
    /// Layout sync requested while dragging; replayed when the drag ends.
    layout_sync_pending: bool,
    /// Full refresh requested while dragging; replayed when the drag ends.
    refresh_pending: bool,
    /// Number of async drop write-back jobs queued on the STA pool.
    drop_in_flight: usize,
    /// Completions posted by async drop write-back jobs.
    drop_results: Arc<Mutex<Vec<DropCompletion>>>,
    drop_target: Option<String>,
    new_highlight: Option<(String, Instant)>,
    highlights: HashSet<String>,
    initialized: bool,
    startup_recovery_done: bool,
    show_super_hidden: bool,
    /// ShowSuperHidden=1 or auto-arrange/sort active: real icons stay visible
    /// and the overlay only supplies transparent hit areas.
    degrade_visible: bool,
    theme_light: bool,
    render: RenderResources,
    mouse_tracked: bool,
    last_known_folders: HashSet<String>,
    retry_count: u32,
    sync_retries: u32,
    last_written_fallback: HashMap<String, (String, u32, u32)>,
    /// Folders whose persisted `desktopFallback` must not be overwritten by a
    /// suspicious startup position (unresolved reflow / failed correction).
    /// Cleared when the user explicitly drags the icon.
    fallback_frozen: HashSet<String>,
}

// =====================================================================================
// Thread entry
// =====================================================================================

pub fn desktop_thread_main(state: Arc<AppState>, registry: Arc<RwLock<Registry>>) {
    // SAFETY: the whole desktop UI runs on this dedicated STA thread with its own
    // message loop; OLE drag-drop requires OLE initialization here.
    unsafe {
        let _ = OleInitialize(None);
        let hmodule = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(e) => {
                log::error!("desktop: GetModuleHandleW failed: {e}");
                return;
            }
        };
        let hinstance = HINSTANCE(hmodule.0);
        register_classes(hinstance);

        let controller = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EasyFolder.DesktopController"),
            w!("EasyFolder Desktop Controller"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                log::error!("desktop: failed to create controller window: {e}");
                return;
            }
        };
        crate::desktop::CONTROLLER_HWND.store(controller.0 as isize, Ordering::SeqCst);

        let hook: Option<HWINEVENTHOOK> =
            zorder::install_foreground_hook(controller, WM_APP_ZORDER);

        let theme_light = is_light_theme();
        UI.with(|cell| {
            *cell.borrow_mut() = Some(UiState {
                state,
                registry,
                controller,
                hinstance,
                monitors: Vec::new(),
                overlays: HashMap::new(),
                tiles: Vec::new(),
                positions: HashMap::new(),
                hidden: HashMap::new(),
                layout: None,
                folders: Vec::new(),
                desktop_item_abs: Vec::new(),
                hover: None,
                drag: None,
                ghost: None,
                ghost_window: None,
                layout_sync_pending: false,
                refresh_pending: false,
                drop_in_flight: 0,
                drop_results: Arc::new(Mutex::new(Vec::new())),
                drop_target: None,
                new_highlight: None,
                highlights: HashSet::new(),
                initialized: false,
                startup_recovery_done: false,
                show_super_hidden: false,
                degrade_visible: false,
                theme_light,
                render: RenderResources::new(),
                mouse_tracked: false,
                last_known_folders: HashSet::new(),
                retry_count: 0,
                sync_retries: 0,
                last_written_fallback: HashMap::new(),
                fallback_frozen: HashSet::new(),
            });
        });

        log::info!("desktop overlay thread started (phase 2: real desktop icon layer)");
        ui_refresh();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UI.with(|cell| {
            *cell.borrow_mut() = None;
        });
        crate::desktop::CONTROLLER_HWND.store(0, Ordering::SeqCst);
        if let Some(hook) = hook {
            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }
        }
        log::info!("desktop overlay thread exited");
    }
}

unsafe fn register_classes(hinstance: HINSTANCE) {
    let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
    let controller_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(controller_wndproc),
        hInstance: hinstance,
        lpszClassName: w!("EasyFolder.DesktopController"),
        ..Default::default()
    };
    let _ = RegisterClassExW(&controller_wc);
    let overlay_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(overlay_wndproc),
        hInstance: hinstance,
        hCursor: cursor,
        lpszClassName: w!("EasyFolder.TileOverlay"),
        ..Default::default()
    };
    let _ = RegisterClassExW(&overlay_wc);
}

// =====================================================================================
// Theme
// =====================================================================================

fn is_light_theme() -> bool {
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: read-only registry query with valid wide strings and buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    status.0 == 0 && value != 0
}

// =====================================================================================
// Refresh / reconcile
// =====================================================================================

fn is_hidden_system_dir(path: &std::path::Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::metadata(path)
        .map(|m| (m.file_attributes() & (ATTR_HIDDEN | ATTR_SYSTEM)) == (ATTR_HIDDEN | ATTR_SYSTEM))
        .unwrap_or(false)
}

fn update_positions_from_layout(ui: &mut UiState, folders: &[FolderEntry], layout: &DesktopLayout) {
    for folder in folders {
        let path_str = folder.path.to_string_lossy();
        if let Some(item) = layout.item_by_path(&path_str) {
            ui.positions.insert(folder.id.clone(), layout.abs_pos(item));
        }
    }
}

fn schedule_sync_retry(ui: &mut UiState) {
    if ui.sync_retries >= MAX_SYNC_RETRIES {
        return;
    }
    ui.sync_retries += 1;
    // SAFETY: one-shot retry timer on our controller window.
    unsafe {
        let _ = SetTimer(Some(ui.controller), TIMER_SYNC, SYNC_RETRY_MS, None);
    }
}

fn fallback_abs_pos(
    fb: &DesktopFallback,
    layout: &DesktopLayout,
    monitors: &[MonitorInfo],
) -> Option<(i32, i32)> {
    let mon = fb
        .monitor_id
        .as_deref()
        .and_then(|id| monitor::monitor_by_id(monitors, id))
        .or_else(|| monitor::primary_monitor(monitors))?;
    let scale = mon.work_area.scale;
    let geom = GridGeom::new(
        layout::icon_px_for(layout.image_size_dip, scale),
        layout.spacing,
        scale,
        (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
    );
    Some(layout::abs_from_fallback(fb.col, fb.row, &geom))
}

fn persist_fallback_for(
    ui: &mut UiState,
    state: &AppState,
    folder_id: &str,
    abs_pos: (i32, i32),
    geom: &GridGeom,
    monitor: &MonitorInfo,
) {
    if ui.fallback_frozen.contains(folder_id) {
        return;
    }
    let (col, row) = layout::fallback_from_abs(abs_pos, geom);
    let key = (monitor.monitor_id.clone(), col, row);
    if ui.last_written_fallback.get(folder_id) == Some(&key) {
        return;
    }
    // Skip the disk write when meta.json already carries this grid cell.
    if let Some(entry) = state.folder_cache_get(folder_id) {
        if let Some(fb) = &entry.meta.desktop_fallback {
            if fb.monitor_id.as_deref() == Some(monitor.monitor_id.as_str())
                && fb.col == col
                && fb.row == row
            {
                ui.last_written_fallback.insert(folder_id.to_string(), key);
                return;
            }
        }
    }
    let fallback = DesktopFallback {
        monitor_id: Some(monitor.monitor_id.clone()),
        col,
        row,
    };
    match crate::core::folders::update_desktop_fallback(state, folder_id, fallback) {
        Ok(()) => {
            ui.last_written_fallback.insert(folder_id.to_string(), key);
        }
        Err(e) => log::debug!("desktop: fallback write failed for {folder_id}: {e}"),
    }
}

fn persist_fallbacks(
    ui: &mut UiState,
    state: &AppState,
    folders: &[FolderEntry],
    layout: &DesktopLayout,
    monitors: &[MonitorInfo],
) {
    for folder in folders {
        let Some(&abs) = ui.positions.get(&folder.id) else {
            continue;
        };
        let Some(mon) = monitor::monitor_at_point(monitors, abs.0, abs.1) else {
            continue;
        };
        let scale = mon.work_area.scale;
        let geom = GridGeom::new(
            layout::icon_px_for(layout.image_size_dip, scale),
            layout.spacing,
            scale,
            (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
        );
        persist_fallback_for(ui, state, &folder.id, abs, &geom, mon);
    }
}

fn hidden_snapshots(ui: &UiState) -> Vec<HiddenSnapshot> {
    ui.hidden
        .iter()
        .map(|(id, rec)| HiddenSnapshot {
            folder_id: id.clone(),
            path: rec.path.to_string_lossy().into_owned(),
            restore_attrs: rec.restore_attrs,
            saved_pos: ui.positions.get(id).copied(),
        })
        .collect()
}

fn update_registry_hidden(ui: &UiState) {
    let snapshots = hidden_snapshots(ui);
    if let Ok(mut reg) = ui.registry.write() {
        reg.hidden_icons = snapshots;
    }
}

/// Persists restore markers for a finished restore run (verified positions
/// recorded, failed targets cleared).
fn save_restore_markers(
    state: &AppState,
    id_by_path: &HashMap<String, (String, String)>,
    outcome: &RestoreOutcome,
) {
    let mut markers = restore_state::load(&state.data_dir);
    let before = markers.clone();
    restore_state::apply_outcome(&mut markers, id_by_path, outcome);
    if markers != before {
        if let Err(e) = restore_state::save(&state.data_dir, &markers) {
            log::warn!("desktop: {e}");
        }
    }
}

/// Updates (or adds) an EasyFolder's position inside the layout snapshot so
/// subsequent hide/reconcile steps use the verified restore result even when
/// the following `read_layout` fails.
fn patch_layout_item(layout: &mut DesktopLayout, folder: &FolderEntry, final_pos: Option<(i32, i32)>) {
    let Some(abs) = final_pos else {
        return;
    };
    let rel = (abs.0 - layout.view_origin.0, abs.1 - layout.view_origin.1);
    let path_str = folder.path.to_string_lossy().into_owned();
    if let Some(item) = layout
        .items
        .iter_mut()
        .find(|it| it.path.as_deref().map(|p| shell::same_path(p, &path_str)).unwrap_or(false))
    {
        item.pos = rel;
        item.name = folder.name.clone();
    } else {
        layout.items.push(shell::DesktopItem {
            name: folder.name.clone(),
            path: Some(path_str),
            pos: rel,
        });
    }
}

/// Restores all real icons currently hidden by the overlay (attributes + saved
/// positions) and clears the hidden set. Used for explicit "show real icons"
/// paths (tiles hidden / degraded modes), so failures stay visible.
fn restore_hidden_icons(ui: &mut UiState, state: &AppState, desktop_path: &str) {
    if ui.hidden.is_empty() {
        return;
    }
    let mut id_by_path: HashMap<String, (String, String)> = HashMap::new();
    let targets: Vec<RestoreTarget> = ui
        .hidden
        .iter()
        .map(|(id, rec)| {
            let path = rec.path.to_string_lossy().into_owned();
            id_by_path.insert(path.clone(), (id.clone(), path.clone()));
            RestoreTarget {
                path,
                restore_attrs: rec.restore_attrs,
                saved_pos: ui.positions.get(id).copied(),
            }
        })
        .collect();
    let count = targets.len();
    let dp = desktop_path.to_string();
    log::info!("desktop: restoring {count} hidden real icon(s)");
    match crate::desktop::run_on_sta(state, move || {
        shell::restore_and_reposition(&dp, targets, RestorePolicy::KeepVisibleOnFailure)
    }) {
        Some(outcome) => {
            outcome.log_summary("restore real icons");
            save_restore_markers(state, &id_by_path, &outcome);
            for item in &outcome.items {
                if !item.ok() {
                    if let Some((id, _)) = id_by_path.get(&item.path) {
                        ui.fallback_frozen.insert(id.clone());
                    }
                }
            }
        }
        None => log::warn!("desktop: STA pool unavailable for icon restore"),
    }
    ui.hidden.clear();
    update_registry_hidden(ui);
}

/// Real-desktop reconcile: read Shell layout, perform crash recovery, hide or
/// restore real icons according to `tiles_visible`/`ShowSuperHidden`. Returns
/// `true` when some folders still have no known position (retry needed).
fn reconcile_real(
    ui: &mut UiState,
    folders: &[FolderEntry],
    monitors: &[MonitorInfo],
    tiles_visible: bool,
    show_super_hidden: bool,
) -> bool {
    let state = Arc::clone(&ui.state);
    let desktop_path = state.desktop_dir.to_string_lossy().into_owned();
    let mut layout = match crate::desktop::run_on_sta(&state, shell::read_layout) {
        Some(Ok(layout)) => layout,
        Some(Err(e)) => {
            log::warn!("desktop: read_layout failed: {e}");
            schedule_sync_retry(ui);
            return true;
        }
        None => {
            log::warn!("desktop: STA pool unavailable for read_layout");
            return true;
        }
    };
    if let Some(prev) = ui.layout.as_ref().map(|l| l.view_hwnd) {
        if prev != 0 && prev != layout.view_hwnd && !ui.hidden.is_empty() {
            log::info!(
                "desktop: desktop view changed ({prev:#x} -> {:#x}); re-syncing hidden icons",
                layout.view_hwnd
            );
        }
    }

    update_positions_from_layout(ui, folders, &layout);

    // ---- Startup recovery (once): crash leftovers + fallback reconciliation ----
    if !ui.startup_recovery_done {
        ui.startup_recovery_done = true;
        let mut markers = restore_state::load(&state.data_dir);
        let markers_before = markers.clone();

        // 1) Crash recovery: restore leftovers hidden by a previous run using
        //    `desktopFallback` (failures are re-hidden for the next start).
        let leftovers: Vec<FolderEntry> = folders
            .iter()
            .filter(|f| is_hidden_system_dir(&f.path))
            .cloned()
            .collect();
        if !leftovers.is_empty() {
            log::info!(
                "desktop: crash recovery: restoring {} leftover hidden EasyFolder(s)",
                leftovers.len()
            );
            let mut id_by_path: HashMap<String, (String, String)> = HashMap::new();
            let targets: Vec<RestoreTarget> = leftovers
                .iter()
                .map(|f| {
                    let path = f.path.to_string_lossy().into_owned();
                    id_by_path.insert(path.clone(), (f.id.clone(), path.clone()));
                    RestoreTarget {
                        path,
                        restore_attrs: None,
                        saved_pos: f
                            .meta
                            .desktop_fallback
                            .as_ref()
                            .and_then(|fb| fallback_abs_pos(fb, &layout, monitors)),
                    }
                })
                .collect();
            let dp = desktop_path.clone();
            match crate::desktop::run_on_sta(&state, move || {
                shell::restore_and_reposition(&dp, targets, RestorePolicy::RehideOnFailure)
            }) {
                Some(outcome) => {
                    outcome.log_summary("crash recovery");
                    restore_state::apply_outcome(&mut markers, &id_by_path, &outcome);
                    for item in &outcome.items {
                        let Some((id, _)) = id_by_path.get(&item.path) else {
                            continue;
                        };
                        let Some(folder) = leftovers.iter().find(|f| &f.id == id) else {
                            continue;
                        };
                        if item.ok() {
                            patch_layout_item(
                                &mut layout,
                                folder,
                                item.final_pos.or(item.saved_pos),
                            );
                        } else if item.rehidden || !item.attrs_restored {
                            // Still hidden on disk: keep tracking it at its
                            // fallback position so the overlay stays usable and
                            // the next start retries crash recovery.
                            if let Some(fb_abs) = folder
                                .meta
                                .desktop_fallback
                                .as_ref()
                                .and_then(|fb| fallback_abs_pos(fb, &layout, monitors))
                            {
                                ui.positions.insert(folder.id.clone(), fb_abs);
                            }
                            ui.hidden.insert(
                                folder.id.clone(),
                                HiddenRecord {
                                    path: folder.path.clone(),
                                    restore_attrs: None,
                                },
                            );
                        }
                    }
                }
                None => log::error!("desktop: STA pool unavailable for crash recovery"),
            }
        }

        // 2) Startup fallback reconciliation (skipped while auto-arrange/sort
        //    owns the layout — position write-back is disabled there).
        if layout.writeback_degraded().is_none() {
        // A visible EasyFolder whose live
        //    position differs from `desktopFallback` is normally a user move
        //    while the app was not running; it can also be the post-restart
        //    Explorer reflow (reappeared icons assigned to the earliest free
        //    cells). Only correct reflow; never let `persist_fallbacks`
        //    overwrite the historical fallback for unresolved mismatches.
        let folder_paths: Vec<String> = folders
            .iter()
            .map(|f| f.path.to_string_lossy().into_owned())
            .collect();
        let occupied: Vec<(i32, i32)> = layout
            .items
            .iter()
            .filter(|it| {
                !it.path
                    .as_deref()
                    .map(|p| folder_paths.iter().any(|fp| shell::same_path(p, fp)))
                    .unwrap_or(false)
            })
            .map(|it| layout.abs_pos(it))
            .collect();
        let mut candidates: Vec<MismatchCandidate> = Vec::new();
        let mut stable_visible_folder = false;
        for folder in folders {
            if is_hidden_system_dir(&folder.path) {
                continue;
            }
            let path_str = folder.path.to_string_lossy();
            let Some(item) = layout.item_by_path(&path_str) else {
                continue;
            };
            let Some(fb) = folder.meta.desktop_fallback.as_ref() else {
                continue;
            };
            let Some(fb_abs) = fallback_abs_pos(fb, &layout, monitors) else {
                continue;
            };
            let live_abs = layout.abs_pos(item);
            if restore_state::pos_matches(live_abs, fb_abs) {
                stable_visible_folder = true;
                continue;
            }
            let target_blocked = occupied.iter().any(|&(ox, oy)| {
                (fb_abs.0 - ox).abs() < layout.spacing.0
                    && (fb_abs.1 - oy).abs() < layout.spacing.1
            });
            candidates.push(MismatchCandidate {
                folder_id: folder.id.clone(),
                live_pos: live_abs,
                fallback_pos: fb_abs,
                marker_pos: markers.marker_pos(&folder.id),
                target_blocked,
            });
        }
        if !candidates.is_empty() {
            let eligible_live: Vec<(i32, i32)> = candidates
                .iter()
                .filter(|c| {
                    c.marker_pos
                        .map(|m| restore_state::pos_matches(m, c.fallback_pos))
                        .unwrap_or(false)
                })
                .map(|c| c.live_pos)
                .collect();
            let fits_reflow = restore_state::live_positions_fit_first_free_cells(
                &eligible_live,
                &layout,
                monitors,
                &occupied,
            );
            let decisions = restore_state::decide_startup_corrections(
                &candidates,
                stable_visible_folder,
                fits_reflow,
            );
            let mut restore_ids: HashMap<String, (String, String)> = HashMap::new();
            let mut restore_targets: Vec<RestoreTarget> = Vec::new();
            for candidate in &candidates {
                let decision = decisions
                    .get(&candidate.folder_id)
                    .copied()
                    .unwrap_or(StartupDecision::AdoptLive);
                let Some(folder) = folders.iter().find(|f| f.id == candidate.folder_id) else {
                    continue;
                };
                let path = folder.path.to_string_lossy().into_owned();
                match decision {
                    StartupDecision::RestoreFallback => {
                        log::info!(
                            "desktop: startup: folder {} at {:?} matches restart-reflow (fallback {:?}) — restoring fallback",
                            candidate.folder_id,
                            candidate.live_pos,
                            candidate.fallback_pos
                        );
                        restore_ids.insert(path.clone(), (folder.id.clone(), path.clone()));
                        restore_targets.push(RestoreTarget {
                            path,
                            restore_attrs: None,
                            saved_pos: Some(candidate.fallback_pos),
                        });
                    }
                    StartupDecision::FreezeFallback => {
                        log::warn!(
                            "desktop: startup: folder {} differs from fallback {:?} but the fallback cell is occupied — keeping fallback frozen",
                            candidate.folder_id,
                            candidate.fallback_pos
                        );
                        ui.fallback_frozen.insert(candidate.folder_id.clone());
                    }
                    StartupDecision::AdoptLive => {
                        log::info!(
                            "desktop: startup: adopting live position {:?} for folder {} (fallback was {:?})",
                            candidate.live_pos,
                            candidate.folder_id,
                            candidate.fallback_pos
                        );
                        ui.fallback_frozen.remove(&candidate.folder_id);
                    }
                }
            }
            if !restore_targets.is_empty() {
                let dp = desktop_path.clone();
                match crate::desktop::run_on_sta(&state, move || {
                    shell::restore_and_reposition(
                        &dp,
                        restore_targets,
                        RestorePolicy::KeepVisibleOnFailure,
                    )
                }) {
                    Some(outcome) => {
                        outcome.log_summary("startup fallback correction");
                        restore_state::apply_outcome(&mut markers, &restore_ids, &outcome);
                        for item in &outcome.items {
                            let Some((id, _)) = restore_ids.get(&item.path) else {
                                continue;
                            };
                            if item.ok() {
                                if let Some(folder) = folders.iter().find(|f| &f.id == id) {
                                    patch_layout_item(
                                        &mut layout,
                                        folder,
                                        item.final_pos.or(item.saved_pos),
                                    );
                                }
                            } else {
                                // Keep the historical fallback untouched for
                                // this session instead of overwriting it with
                                // the suspicious live position.
                                ui.fallback_frozen.insert(id.clone());
                            }
                        }
                    }
                    None => {
                        log::error!(
                            "desktop: STA pool unavailable for startup fallback correction"
                        );
                        for (id, _) in restore_ids.values() {
                            ui.fallback_frozen.insert(id.clone());
                        }
                    }
                }
            }
        }

        } // end startup fallback reconciliation (writeback not degraded)

        // Re-read the authoritative layout after any restore/correction and
        // refresh tracked positions (failed hidden leftovers keep their
        // fallback position because they are absent from the layout).
        match crate::desktop::run_on_sta(&state, shell::read_layout) {
            Some(Ok(refreshed)) => {
                layout = refreshed;
            }
            Some(Err(e)) => log::debug!("desktop: post-recovery read_layout failed: {e}"),
            None => {}
        }
        update_positions_from_layout(ui, folders, &layout);

        // Drop markers of removed folders; persist any marker changes.
        let current_ids: HashSet<String> = folders.iter().map(|f| f.id.clone()).collect();
        let pruned = markers.retain_ids(&current_ids);
        if pruned || markers != markers_before {
            if let Err(e) = restore_state::save(&state.data_dir, &markers) {
                log::warn!("desktop: {e}");
            }
        }
    }

    let prev_degrade = ui.degrade_visible;
    if !tiles_visible {
        // Hidden mode: real icons must be visible at their saved positions.
        ui.degrade_visible = false;
        if !ui.hidden.is_empty() {
            restore_hidden_icons(ui, &state, &desktop_path);
            if let Some(Ok(refreshed)) = crate::desktop::run_on_sta(&state, shell::read_layout) {
                layout = refreshed;
                update_positions_from_layout(ui, folders, &layout);
            }
        }
    } else if show_super_hidden {
        // Degraded: `HIDDEN|SYSTEM` cannot hide icons; keep real icons visible
        // and render only transparent hit areas.
        ui.degrade_visible = true;
        if !ui.hidden.is_empty() {
            log::info!(
                "desktop: ShowSuperHidden=1 — restoring hidden icons and degrading to transparent hit areas"
            );
            restore_hidden_icons(ui, &state, &desktop_path);
            if let Some(Ok(refreshed)) = crate::desktop::run_on_sta(&state, shell::read_layout) {
                layout = refreshed;
                update_positions_from_layout(ui, folders, &layout);
            }
        }
    } else if let Some(reason) = layout.writeback_degraded() {
        // Auto-arrange / sorted views own the layout: Explorer reflows visible
        // icons, and hidden icons have no readable real position. Keep the real
        // icons visible and let the overlay follow them as transparent hit areas
        // (position write-back stays disabled).
        ui.degrade_visible = true;
        if !ui.hidden.is_empty() {
            log::info!(
                "desktop: {reason} active — restoring hidden icons and following real positions (write-back disabled)"
            );
            restore_hidden_icons(ui, &state, &desktop_path);
            if let Some(Ok(refreshed)) = crate::desktop::run_on_sta(&state, shell::read_layout) {
                layout = refreshed;
                update_positions_from_layout(ui, folders, &layout);
            }
        } else if !prev_degrade {
            log::info!(
                "desktop: {reason} active — position write-back disabled; overlay follows real positions"
            );
        }
    } else {
        ui.degrade_visible = false;
        // Visible mode: hide every EasyFolder icon that is currently in the view.
        let mut to_hide: Vec<(String, String, (i32, i32))> = Vec::new();
        for folder in folders {
            let path_str = folder.path.to_string_lossy().into_owned();
            if let Some(item) = layout.item_by_path(&path_str) {
                let abs = layout.abs_pos(item);
                ui.positions.insert(folder.id.clone(), abs);
                to_hide.push((folder.id.clone(), path_str, abs));
            }
        }
        // Persist the crash-recovery fallback position (grid cell) BEFORE hiding,
        // so a crash right after hiding still knows where each icon belongs.
        persist_fallbacks(ui, &state, folders, &layout, monitors);
        if !to_hide.is_empty() {
            let paths: Vec<String> = to_hide.iter().map(|(_, p, _)| p.clone()).collect();
            let dp = desktop_path.clone();
            if let Some(outcomes) =
                crate::desktop::run_on_sta(&state, move || shell::hide_paths(&dp, paths))
            {
                for (i, outcome) in outcomes.into_iter().enumerate() {
                    let Some((folder_id, _, abs)) = to_hide.get(i) else {
                        continue;
                    };
                    if let Some(err) = &outcome.error {
                        log::warn!("desktop: failed to hide '{}': {err}", outcome.path);
                    } else {
                        if !ui.hidden.contains_key(folder_id) {
                            log::debug!(
                                "desktop: hid real icon for folder {folder_id} at {abs:?}"
                            );
                        }
                        ui.hidden.insert(
                            folder_id.clone(),
                            HiddenRecord {
                                path: PathBuf::from(&outcome.path),
                                restore_attrs: outcome.restore_attrs,
                            },
                        );
                        ui.positions.insert(folder_id.clone(), *abs);
                    }
                }
            }
        }
        // A hidden EasyFolder whose tracked cell is now occupied by a visible
        // desktop item (e.g. Explorer re-flowed the layout after auto-arrange was
        // turned off) is re-homed to the nearest free grid cell.
        repair_hidden_conflicts(ui, &state, folders, &layout, monitors, &desktop_path);
    }

    // Keep `desktopFallback` in sync with positions read from Explorer in every
    // mode (hidden/degraded included; `persist_fallback_for` skips unchanged).
    persist_fallbacks(ui, &state, folders, &layout, monitors);

    // Remember non-EasyFolder item positions for immediate drag-drop previews
    // (the async write-back job re-reads the live layout before committing).
    let folder_paths: Vec<String> = folders
        .iter()
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    ui.desktop_item_abs = layout
        .items
        .iter()
        .filter(|it| {
            !it.path
                .as_deref()
                .map(|p| folder_paths.iter().any(|fp| shell::same_path(p, fp)))
                .unwrap_or(false)
        })
        .map(|it| layout.abs_pos(it))
        .collect();

    // Store layout parameters for tile building & drag snapping.
    ui.layout = Some(LayoutState {
        view_hwnd: layout.view_hwnd,
        image_size_dip: layout.image_size_dip,
        spacing: layout.spacing,
        flags: layout.flags,
        sort_columns: layout.sort_columns,
    });
    update_registry_hidden(ui);

    let pending = folders.iter().any(|f| !ui.positions.contains_key(&f.id));
    if pending {
        schedule_sync_retry(ui);
    }
    pending
}

/// Isolated `--fixtures` mode: never touches the real Shell desktop. Uses a
/// protocol-like simulated grid on the primary monitor (33 DIP icons, 75×83 DIP
/// pitch) and keeps positions in memory.
fn refresh_fixtures(ui: &mut UiState, folders: &[FolderEntry], monitors: &[MonitorInfo]) {
    let Some(primary) = monitor::primary_monitor(monitors).cloned() else {
        return;
    };
    let scale = primary.work_area.scale;
    let spacing = (
        (layout::SIM_PITCH_X_DIP * scale).round().max(1.0) as i32,
        (layout::SIM_PITCH_Y_DIP * scale).round().max(1.0) as i32,
    );
    let layout_state = LayoutState {
        view_hwnd: 0,
        image_size_dip: layout::SIM_ICON_SIZE_DIP,
        spacing,
        flags: shell::FWF_SNAPTOGRID,
        sort_columns: 0,
    };
    let geom = layout_state.grid_for(&primary);
    let mut occupied: Vec<(i32, i32)> = folders
        .iter()
        .filter_map(|f| ui.positions.get(&f.id).copied())
        .collect();
    for folder in folders {
        if ui.positions.contains_key(&folder.id) {
            continue;
        }
        let pos = fixture_first_free(&primary, &geom, &occupied);
        occupied.push(pos);
        ui.positions.insert(folder.id.clone(), pos);
    }
    ui.hidden.clear();
    ui.degrade_visible = false;
    ui.desktop_item_abs.clear();
    ui.layout = Some(layout_state);
}

fn fixture_first_free(mon: &MonitorInfo, geom: &GridGeom, occupied: &[(i32, i32)]) -> (i32, i32) {
    let (wl, wt, wr, wb) = mon.work_rect_phys;
    for col in 0..64i64 {
        for row in 0..128i64 {
            let pos = geom.cell_to_abs(col, row);
            if pos.0 < wl
                || pos.1 < wt
                || pos.0 + geom.icon_px > wr
                || pos.1 + geom.icon_px > wb
            {
                continue;
            }
            let blocked = occupied
                .iter()
                .any(|&(ox, oy)| (pos.0 - ox).abs() < geom.spacing.0 && (pos.1 - oy).abs() < geom.spacing.1);
            if !blocked {
                return pos;
            }
        }
    }
    geom.cell_to_abs(0, 0)
}

/// Re-homes hidden EasyFolders whose tracked position collides with a visible
/// desktop item's cell (keeps overlay icons from overlapping real icons when
/// Explorer re-flows the grid, e.g. after auto-arrange is switched off).
fn repair_hidden_conflicts(
    ui: &mut UiState,
    state: &AppState,
    folders: &[FolderEntry],
    layout: &DesktopLayout,
    monitors: &[MonitorInfo],
    desktop_path: &str,
) {
    if ui.hidden.is_empty() {
        return;
    }
    let mut occupied: Vec<(i32, i32)> = layout
        .items
        .iter()
        .filter(|it| {
            !it.path
                .as_deref()
                .map(|p| folders.iter().any(|f| shell::same_path(p, &f.path.to_string_lossy())))
                .unwrap_or(false)
        })
        .map(|it| layout.abs_pos(it))
        .collect();
    let spacing = layout.spacing;
    let hidden_ids: Vec<String> = ui.hidden.keys().cloned().collect();
    for id in hidden_ids {
        let Some(&pos) = ui.positions.get(&id) else {
            continue;
        };
        let conflict = occupied
            .iter()
            .any(|&(ox, oy)| (pos.0 - ox).abs() < spacing.0 && (pos.1 - oy).abs() < spacing.1);
        if !conflict {
            continue;
        }
        let Some(folder) = folders.iter().find(|f| f.id == id) else {
            continue;
        };
        let Some(mon) = monitor::monitor_at_point(monitors, pos.0, pos.1) else {
            continue;
        };
        let geom = GridGeom::new(
            layout::icon_px_for(layout.image_size_dip, mon.work_area.scale),
            spacing,
            mon.work_area.scale,
            (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
        );
        let mut occ = occupied.clone();
        for (other_id, &other_pos) in ui.positions.iter() {
            if other_id != &id && !occ.contains(&other_pos) {
                occ.push(other_pos);
            }
        }
        let Some((_cell, target)) = layout::nearest_free_cell(pos, &geom, mon.work_rect_phys, &occ)
        else {
            log::warn!("desktop: hidden folder {id} conflicts at {pos:?} but no free cell exists");
            continue;
        };
        log::info!(
            "desktop: hidden folder {id} conflicts with a visible item at {pos:?}; re-homing to {target:?}"
        );
        let path = folder.path.to_string_lossy().into_owned();
        let dp = desktop_path.to_string();
        match crate::desktop::run_on_sta(state, move || shell::move_item(&dp, path, target)) {
            Some(MoveOutcome::Moved { final_pos }) => {
                ui.positions.insert(id.clone(), final_pos);
                occupied.push(final_pos);
                log::info!("desktop: re-homed hidden folder {id} to {final_pos:?}");
            }
            Some(MoveOutcome::Failed(e)) => {
                log::warn!("desktop: re-home failed for {id}: {e}");
            }
            Some(MoveOutcome::Degraded { reason, .. }) => {
                log::debug!("desktop: re-home skipped for {id} ({reason})");
            }
            None => log::warn!("desktop: STA pool unavailable for re-home"),
        }
    }
}

fn build_tiles_from(
    folders: &[FolderEntry],
    positions: &HashMap<String, (i32, i32)>,
    layout_state: Option<&LayoutState>,
    monitors: &[MonitorInfo],
    hit_only: bool,
    icon_variant: &str,
) -> Vec<IconTile> {
    let Some(layout_state) = layout_state else {
        return Vec::new();
    };
    let mut tiles = Vec::with_capacity(folders.len());
    for folder in folders {
        let Some(&abs) = positions.get(&folder.id) else {
            continue;
        };
        let Some(mon) = monitor::monitor_at_point(monitors, abs.0, abs.1) else {
            continue;
        };
        let scale = mon.work_area.scale;
        let geom = layout_state.grid_for(mon);
        let (x_dip, y_dip) = layout::abs_to_work_dip(
            abs,
            (mon.work_rect_phys.0, mon.work_rect_phys.1),
            scale,
        );
        let size_dip = layout_state.image_size_dip as f64;
        let pitch_dip = (
            layout_state.spacing.0 as f64 / scale,
            layout_state.spacing.1 as f64 / scale,
        );
        tiles.push(IconTile {
            folder_id: folder.id.clone(),
            name: folder.name.clone(),
            path: folder.path.clone(),
            monitor_id: mon.monitor_id.clone(),
            x: x_dip,
            y: y_dip,
            size_dip,
            pitch_dip,
            icon_px: geom.icon_px,
            icon_key: format!(
                "ef:{icon_variant}:{}",
                folder.path.to_string_lossy().to_lowercase()
            ),
            abs_pos: abs,
            hit_abs: layout::hit_rect_px(abs, &geom),
            hit_only,
        });
    }
    tiles
}

pub fn ui_refresh() {
    current_ui(|ui| {
        if let Err(e) = refresh_inner(ui) {
            log::error!("desktop overlay refresh failed: {e}");
        }
    });
}

fn ensure_overlay(ui: &mut UiState, monitor: &MonitorInfo) -> Result<(), String> {
    if ui.overlays.contains_key(&monitor.monitor_id) {
        return Ok(());
    }
    let (left, top, right, bottom) = monitor.work_rect_phys;
    let width = (right - left).max(1) as u32;
    let height = (bottom - top).max(1) as u32;
    // SAFETY: standard top-level layered popup creation on the desktop STA thread.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("EasyFolder.TileOverlay"),
            w!("EasyFolder Tiles"),
            WS_POPUP,
            left,
            top,
            width as i32,
            height as i32,
            None,
            None,
            Some(ui.hinstance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW overlay failed: {e}"))?;

    let surface = OverlaySurface::new(width, height).map_err(|e| e.to_string())?;
    let drop_target: IDropTarget = TileDropTarget.into();
    // SAFETY: hwnd is a valid window owned by this STA thread.
    unsafe {
        if let Err(e) = RegisterDragDrop(hwnd, &drop_target) {
            log::warn!(
                "RegisterDragDrop failed for monitor {}: {e}",
                monitor.monitor_id
            );
        }
    }
    log::debug!(
        "overlay window created for monitor {} ({}x{} px at {},{} scale {})",
        monitor.monitor_id,
        width,
        height,
        left,
        top,
        monitor.work_area.scale
    );
    ui.overlays.insert(
        monitor.monitor_id.clone(),
        Overlay {
            hwnd,
            monitor: monitor.clone(),
            surface,
            drop_target: Some(drop_target),
            visible: false,
        },
    );
    Ok(())
}

fn refresh_inner(ui: &mut UiState) -> Result<(), String> {
    let snapshot = ui.state.store.snapshot();
    let tiles_visible = snapshot.settings.tiles_visible;
    let shutting_down = ui.state.is_shutting_down();
    let monitors = monitor::enumerate_monitors();
    if monitors.is_empty() {
        log::warn!("desktop: no monitors enumerated; refresh skipped");
        return Ok(());
    }
    let primary_id = monitor::primary_monitor(&monitors)
        .map(|m| m.monitor_id.clone())
        .unwrap_or_default();

    let folders = crate::core::folders::list_folders(&ui.state);
    ui.folders = folders.clone();
    let current_ids: HashSet<String> = folders.iter().map(|f| f.id.clone()).collect();
    ui.positions.retain(|id, _| current_ids.contains(id));
    ui.hidden.retain(|id, _| current_ids.contains(id));
    ui.last_written_fallback
        .retain(|id, _| current_ids.contains(id));
    // Keep hidden records pointing at the current directory (rename keeps id/attrs).
    for folder in &folders {
        if let Some(rec) = ui.hidden.get_mut(&folder.id) {
            if !shell::same_path(&rec.path.to_string_lossy(), &folder.path.to_string_lossy()) {
                log::debug!(
                    "desktop: hidden record path updated for renamed folder {}",
                    folder.id
                );
                rec.path = folder.path.clone();
            }
        }
    }

    let fixtures = ui.state.fixtures;
    let show_super_hidden = if fixtures {
        false
    } else {
        shell::show_super_hidden_enabled()
    };
    if show_super_hidden != ui.show_super_hidden {
        if show_super_hidden {
            log::info!(
                "desktop: ShowSuperHidden=1 detected — degrading to transparent hit areas (real icons stay visible)"
            );
        } else {
            log::info!("desktop: ShowSuperHidden=0 — real-icon hiding available again");
        }
    }
    ui.show_super_hidden = show_super_hidden;

    if !shutting_down {
        if fixtures {
            refresh_fixtures(ui, &folders, &monitors);
        } else {
            let pending = reconcile_real(ui, &folders, &monitors, tiles_visible, show_super_hidden);
            if !pending {
                ui.sync_retries = 0;
            }
        }
    }

    let hit_only = if fixtures { false } else { ui.degrade_visible };
    let icon_variant = if snapshot.settings.custom_folder_icon {
        "ico"
    } else {
        "std"
    };
    let tiles = build_tiles_from(
        &folders,
        &ui.positions,
        ui.layout.as_ref(),
        &monitors,
        hit_only,
        icon_variant,
    );
    ui.tiles = tiles;

    // Registry update for M1/M3/M4.
    let (highlights, pulse_request) = match ui.registry.write() {
        Ok(mut reg) => {
            reg.monitors = monitors.clone();
            reg.primary_monitor_id = primary_id.clone();
            reg.display_tiles = ui
                .tiles
                .iter()
                .map(|t| (t.folder_id.clone(), t.rect()))
                .collect();
            reg.hidden_icons = ui
                .hidden
                .iter()
                .map(|(id, rec)| HiddenSnapshot {
                    folder_id: id.clone(),
                    path: rec.path.to_string_lossy().into_owned(),
                    restore_attrs: rec.restore_attrs,
                    saved_pos: ui.positions.get(id).copied(),
                })
                .collect();
            (reg.highlights.clone(), reg.pulse_request.take())
        }
        Err(_) => (HashSet::new(), None),
    };
    ui.highlights = highlights;

    // New folder pulse (0.6 s) after the initial refresh, plus explicit pulses.
    let current_tile_ids: HashSet<String> = ui.tiles.iter().map(|t| t.folder_id.clone()).collect();
    if ui.initialized {
        let mut new_ids: Vec<String> = current_tile_ids
            .difference(&ui.last_known_folders)
            .cloned()
            .collect();
        new_ids.sort();
        if let Some(id) = new_ids.last() {
            ui.new_highlight = Some((id.clone(), Instant::now()));
        }
    }
    if let Some(id) = pulse_request {
        if current_tile_ids.contains(&id) {
            ui.new_highlight = Some((id, Instant::now()));
        }
    }
    ui.last_known_folders = current_tile_ids;
    ui.initialized = true;
    ui.monitors = monitors.clone();
    ui.theme_light = is_light_theme();

    log::debug!(
        "desktop refresh: tiles_visible={tiles_visible} monitors={} tiles={:?} hidden={} super_hidden={} degrade={}",
        monitors.len(),
        ui.tiles
            .iter()
            .map(|t| (
                t.folder_id.chars().take(8).collect::<String>(),
                t.monitor_id.clone(),
                t.x,
                t.y,
                t.hit_only
            ))
            .collect::<Vec<_>>(),
        ui.hidden.len(),
        show_super_hidden,
        ui.degrade_visible
    );

    // Validate transient interaction state against the fresh tile set.
    let exists = |id: &str, tiles: &[IconTile]| tiles.iter().any(|t| t.folder_id == id);
    if let Some(h) = &ui.hover {
        if !exists(h, &ui.tiles) {
            ui.hover = None;
        }
    }
    let drag_missing = ui
        .drag
        .as_ref()
        .map(|p| !exists(&p.folder_id, &ui.tiles))
        .unwrap_or(false);
    if drag_missing {
        ui.drag = None;
        hide_drag_ghost(ui);
    }
    if let Some(d) = ui.drop_target.take() {
        if exists(&d, &ui.tiles) {
            ui.drop_target = Some(d);
        }
    }
    if !tiles_visible {
        ui.hover = None;
        ui.drop_target = None;
        if ui.drag.as_ref().map(|d| !d.dragging).unwrap_or(false) {
            ui.drag = None;
        }
        if ui.drag.is_none() {
            hide_drag_ghost(ui);
        }
    }

    // Extract missing folder icons on the COM STA pool.
    ensure_icons(ui);

    // ---- Overlay lifecycle ----
    if tiles_visible || !ui.overlays.is_empty() {
        for m in &monitors {
            if !ui.overlays.contains_key(&m.monitor_id) {
                if let Err(e) = ensure_overlay(ui, m) {
                    log::error!("desktop: {e}");
                }
            }
        }
    }

    // Update monitor geometry / recreate surfaces when the desktop layout changes.
    let overlay_ids: Vec<String> = ui.overlays.keys().cloned().collect();
    for mid in &overlay_ids {
        let Some(m) = monitor::monitor_by_id(&monitors, mid).cloned() else {
            continue;
        };
        let Some(overlay) = ui.overlays.get_mut(mid) else {
            continue;
        };
        let (l, t, r, b) = m.work_rect_phys;
        let w = (r - l).max(1) as u32;
        let h = (b - t).max(1) as u32;
        if overlay.surface.width != w || overlay.surface.height != h {
            match OverlaySurface::new(w, h) {
                Ok(surface) => overlay.surface = surface,
                Err(e) => {
                    log::error!("failed to resize overlay surface for {mid}: {e}");
                }
            }
            unsafe {
                let _ = SetWindowPos(
                    overlay.hwnd,
                    None,
                    l,
                    t,
                    w as i32,
                    h as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        } else if overlay.monitor.work_rect_phys != m.work_rect_phys {
            unsafe {
                let _ = SetWindowPos(
                    overlay.hwnd,
                    None,
                    l,
                    t,
                    w as i32,
                    h as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        overlay.monitor = m;
    }

    // Remove overlays whose monitor disappeared.
    let current_monitor_ids: HashSet<String> =
        monitors.iter().map(|m| m.monitor_id.clone()).collect();
    let removed: Vec<String> = ui
        .overlays
        .keys()
        .filter(|id| !current_monitor_ids.contains(*id))
        .cloned()
        .collect();
    for mid in removed {
        if let Some(overlay) = ui.overlays.remove(&mid) {
            unsafe {
                if overlay.drop_target.is_some() {
                    let _ = RevokeDragDrop(overlay.hwnd);
                }
                let _ = DestroyWindow(overlay.hwnd);
            }
            log::debug!("overlay removed for disconnected monitor {mid}");
        }
    }

    sync_overlays_visibility(ui);
    paint_all_visible(ui);

    // Animation timer for the new-tile pulse.
    if ui.new_highlight.is_some() {
        unsafe {
            let _ = SetTimer(Some(ui.controller), TIMER_ANIM, ANIM_FRAME_MS, None);
        }
    }

    do_zorder_fix(ui);
    Ok(())
}

fn ensure_icons(ui: &mut UiState) {
    let mut needed: Vec<IconRequest> = Vec::new();
    for tile in &ui.tiles {
        if tile.hit_only {
            continue;
        }
        let px = tile.icon_px.max(1) as u32;
        if !ui.render.icons.has(&tile.icon_key, px) {
            needed.push(IconRequest {
                key: tile.icon_key.clone(),
                path: tile.path.to_string_lossy().into_owned(),
                px: tile.icon_px,
            });
        }
    }
    if needed.is_empty() {
        return;
    }
    let state = Arc::clone(&ui.state);
    if !state.fixtures {
        if let Some(list) = crate::desktop::run_on_sta(&state, move || shell::extract_icons(needed)) {
            for (key, bitmap) in list {
                if let Some(b) = bitmap {
                    if b.width == b.height {
                        let size = b.width;
                        ui.render.icons.insert_rgba(&key, size, b.rgba);
                    }
                }
            }
        }
    }
    // Cache a placeholder under the real key for anything still missing so a
    // failed extraction does not trigger a Shell call on every refresh.
    for tile in &ui.tiles {
        if tile.hit_only {
            continue;
        }
        let px = tile.icon_px.max(1) as u32;
        if !ui.render.icons.has(&tile.icon_key, px) {
            insert_folder_placeholder(&mut ui.render.icons, &tile.icon_key, px);
        }
    }
}

fn insert_folder_placeholder(icons: &mut IconStore, key: &str, px: u32) {
    if let Some(ph) = icons.get_scaled(PH_FOLDER, px) {
        let data = (*ph).clone();
        icons.insert_rgba(key, px, data);
    }
}

// =====================================================================================
// Overlay visibility / regions / painting
// =====================================================================================

fn ghost_monitor_for(ui: &UiState, drag: &DragState) -> Option<String> {
    let icon_px = ui
        .tiles
        .iter()
        .find(|t| t.folder_id == drag.folder_id)
        .map(|t| t.icon_px)
        .unwrap_or(33);
    let cx = drag.float_abs.0 + icon_px / 2;
    let cy = drag.float_abs.1 + icon_px / 2;
    monitor::monitor_at_point(&ui.monitors, cx, cy).map(|m| m.monitor_id.clone())
}

fn region_local_for_monitor(ui: &UiState, monitor_id: &str) -> Option<HRGN> {
    let overlay = ui.overlays.get(monitor_id)?;
    let (wl, wt) = (
        overlay.monitor.work_rect_phys.0,
        overlay.monitor.work_rect_phys.1,
    );
    let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
    for tile in ui.tiles.iter().filter(|t| t.monitor_id == monitor_id) {
        let (l, t, w, h) = tile.hit_abs;
        rects.push((l - wl, t - wt, w, h));
    }
    // The drag ghost lives in its own small layered window, so the base overlay
    // region only needs the stationary tile hit rects (no per-frame SetWindowRgn).
    if rects.is_empty() {
        return None;
    }
    // SAFETY: region handles are created locally; ownership is transferred to
    // SetWindowRgn by the caller (or deleted on failure).
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_invalid() {
            return None;
        }
        for (l, t, w, h) in rects {
            let r = CreateRectRgn(l, t, l + w, t + h);
            if !r.is_invalid() {
                let _ = CombineRgn(Some(region), Some(region), Some(r), RGN_OR);
                let _ = DeleteObject(HGDIOBJ(r.0));
            }
        }
        Some(region)
    }
}

fn sync_overlays_visibility(ui: &mut UiState) {
    let tiles_visible = ui.state.store.snapshot().settings.tiles_visible;
    let ids: Vec<String> = ui.overlays.keys().cloned().collect();
    for mid in ids {
        let region = if tiles_visible {
            region_local_for_monitor(ui, &mid)
        } else {
            None
        };
        let Some(overlay) = ui.overlays.get_mut(&mid) else {
            continue;
        };
        let hwnd = overlay.hwnd;
        match region {
            Some(hrgn) => {
                // SAFETY: hrgn is a fresh region owned by this thread; SetWindowRgn takes ownership.
                unsafe {
                    if SetWindowRgn(hwnd, Some(hrgn), true) == 0 {
                        let _ = DeleteObject(HGDIOBJ(hrgn.0));
                    }
                    if !overlay.visible {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        overlay.visible = true;
                        log::debug!("overlay shown for monitor {mid}");
                    }
                }
            }
            None => {
                if overlay.visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    overlay.visible = false;
                    log::debug!("overlay hidden for monitor {mid}");
                }
            }
        }
    }
}

fn tile_to_draw(ui: &UiState, tile: &IconTile) -> TileDraw {
    let rename = ui.highlights.contains(&tile.folder_id);
    let mut highlight = 0.0f32;
    if let Some((id, start)) = &ui.new_highlight {
        if id == &tile.folder_id {
            let progress = start.elapsed().as_secs_f64() / (NEW_TILE_HIGHLIGHT_MS as f64 / 1000.0);
            if progress < 1.0 {
                let pulse = 0.5 + 0.5 * (progress * std::f64::consts::PI * 4.0).sin();
                highlight = ((1.0 - progress) * 0.85 * pulse + 0.15) as f32;
            }
        }
    }
    let pressed = ui
        .drag
        .as_ref()
        .map(|d| d.folder_id == tile.folder_id && !d.dragging)
        .unwrap_or(false);
    let hovered = ui.hover.as_deref() == Some(tile.folder_id.as_str());
    TileDraw {
        folder_id: tile.folder_id.clone(),
        name: tile.name.clone(),
        x: tile.x,
        y: tile.y,
        size_dip: tile.size_dip,
        pitch_x_dip: tile.pitch_dip.0,
        pitch_y_dip: tile.pitch_dip.1,
        icon_key: tile.icon_key.clone(),
        hovered,
        pressed,
        drop_target: ui.drop_target.as_deref() == Some(tile.folder_id.as_str()),
        highlight,
        rename_highlight: rename,
        floating: false,
        hit_only: tile.hit_only,
    }
}

fn build_tile_draws(ui: &UiState, monitor_id: &str) -> Vec<TileDraw> {
    if !ui.overlays.contains_key(monitor_id) {
        return Vec::new();
    }
    let drag = ui.drag.as_ref().filter(|d| d.dragging);
    let mut draws = Vec::new();
    for tile in ui.tiles.iter().filter(|t| t.monitor_id == monitor_id) {
        if let Some(d) = drag {
            if d.folder_id == tile.folder_id {
                continue;
            }
        }
        draws.push(tile_to_draw(ui, tile));
    }
    draws
}

fn paint_overlay(ui: &mut UiState, monitor_id: &str) -> bool {
    let Some((hwnd, scale, work_left, work_top, visible)) = ui.overlays.get(monitor_id).map(|o| {
        (
            o.hwnd,
            o.monitor.work_area.scale,
            o.monitor.work_rect_phys.0,
            o.monitor.work_rect_phys.1,
            o.visible,
        )
    }) else {
        return false;
    };
    if !visible {
        return false;
    }
    let draws = build_tile_draws(ui, monitor_id);
    let theme = ui.theme_light;
    let UiState {
        overlays, render, ..
    } = ui;
    let Some(overlay) = overlays.get_mut(monitor_id) else {
        return false;
    };
    let width = overlay.surface.width;
    let height = overlay.surface.height;
    render_overlay(
        render,
        overlay.surface.buffer_mut(),
        width,
        height,
        scale,
        &draws,
        theme,
    );
    if let Err(e) = overlay.surface.present(hwnd, work_left, work_top) {
        log::warn!("overlay present failed for {monitor_id}: {e}");
        return false;
    }
    true
}

fn paint_all_visible(ui: &mut UiState) {
    let ids: Vec<String> = ui
        .overlays
        .iter()
        .filter(|(_, o)| o.visible)
        .map(|(id, _)| id.clone())
        .collect();
    for mid in ids {
        paint_overlay(ui, &mid);
    }
}

// =====================================================================================
// Drag ghost window
// =====================================================================================

fn release_float_for(cursor: (i32, i32), grab_offset: (i32, i32)) -> (i32, i32) {
    (cursor.0 - grab_offset.0, cursor.1 - grab_offset.1)
}

fn hide_drag_ghost(ui: &mut UiState) {
    if let Some(ghost) = ui.ghost.take() {
        if ghost.visible {
            // SAFETY: ghost.hwnd is our layered window on this thread.
            unsafe {
                let _ = ShowWindow(ghost.hwnd, SW_HIDE);
            }
        }
    }
}

fn ensure_ghost_window(ui: &mut UiState) -> Option<HWND> {
    if let Some(hwnd) = ui.ghost_window {
        // SAFETY: plain handle validity check.
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Some(hwnd);
        }
        ui.ghost_window = None;
    }
    // SAFETY: top-level layered popup on the desktop STA thread, created hidden
    // and placed in the overlay band before it is ever shown.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("EasyFolder.TileOverlay"),
            w!("EasyFolder Drag Ghost"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(ui.hinstance),
            None,
        )
    }
    .ok()?;
    ui.ghost_window = Some(hwnd);
    log::debug!("desktop: drag ghost window created");
    Some(hwnd)
}

/// Renders (or moves) the floating drag icon for `drag`. Moving within the
/// same monitor geometry only repositions the ghost window; a geometry change
/// re-renders the tiny cell surface.
fn sync_drag_ghost(ui: &mut UiState, drag: &DragState) {
    let Some(tile) = ui.tiles.iter().find(|t| t.folder_id == drag.folder_id).cloned() else {
        hide_drag_ghost(ui);
        return;
    };
    let Some(layout_state) = ui.layout.clone() else {
        hide_drag_ghost(ui);
        return;
    };
    let Some(monitor_id) = ghost_monitor_for(ui, drag) else {
        hide_drag_ghost(ui);
        return;
    };
    let Some(mon) = monitor::monitor_by_id(&ui.monitors, &monitor_id).cloned() else {
        hide_drag_ghost(ui);
        return;
    };
    let geom = layout_state.grid_for(&mon);
    let scale = mon.work_area.scale;
    let pitch_x = geom.spacing.0.max(1);
    let cell_h = layout::cell_height_px(geom.icon_px, geom.spacing.1, scale);
    let pos = (drag.float_abs.0 - geom.x0(), drag.float_abs.1);
    let reusable = ui
        .ghost
        .as_ref()
        .map(|g| {
            g.folder_id == drag.folder_id
                && g.icon_px == geom.icon_px
                && g.scale == scale
                && g.surface.width as i32 == pitch_x
                && g.surface.height as i32 == cell_h
        })
        .unwrap_or(false);
    if reusable {
        if let Some(g) = ui.ghost.as_mut() {
            if g.pos != pos {
                if g.visible {
                    // SAFETY: moves our own live layered window without changing Z order.
                    unsafe {
                        let _ = SetWindowPos(
                            g.hwnd,
                            None,
                            pos.0,
                            pos.1,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                g.pos = pos;
            }
        }
        return;
    }
    let Some(hwnd) = ensure_ghost_window(ui) else {
        return;
    };
    let mut draw = tile_to_draw(ui, &tile);
    draw.x = geom.x0() as f64 / scale;
    draw.y = 0.0;
    draw.size_dip = layout_state.image_size_dip as f64;
    draw.pitch_x_dip = pitch_x as f64 / scale;
    draw.pitch_y_dip = geom.spacing.1 as f64 / scale;
    draw.floating = true;
    draw.hovered = false;
    draw.pressed = false;
    // In ShowSuperHidden degradation the real icon stays visible; the ghost is
    // still shown as drag feedback.
    draw.hit_only = false;
    let Ok(mut surface) = OverlaySurface::new(pitch_x as u32, cell_h as u32) else {
        return;
    };
    render_overlay(
        &mut ui.render,
        surface.buffer_mut(),
        pitch_x as u32,
        cell_h as u32,
        scale,
        &[draw],
        ui.theme_light,
    );
    if let Some(host) = zorder::find_desktop_host() {
        if let Err(e) = zorder::place_window_above_overlays(hwnd, host) {
            log::debug!("z-order: drag ghost placement failed: {e}");
        }
    }
    if let Err(e) = surface.present(hwnd, pos.0, pos.1) {
        log::warn!("drag ghost present failed: {e}");
        return;
    }
    // SAFETY: showing our own no-activate layered window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    log::debug!(
        "desktop: drag ghost {} on {monitor_id} at {pos:?} ({pitch_x}×{cell_h} px, scale {scale})",
        drag.folder_id
    );
    ui.ghost = Some(DragGhost {
        hwnd,
        surface,
        pos,
        folder_id: drag.folder_id.clone(),
        icon_px: geom.icon_px,
        scale,
        visible: true,
    });
}

/// Rebuilds tiles from `ui.positions` without re-reading the Shell layout,
/// refreshes the registry/regions and repaints visible overlays. Used for the
/// immediate drag-drop preview and lightweight snap corrections.
fn rebuild_tiles_light(ui: &mut UiState) {
    let hit_only = if ui.state.fixtures {
        false
    } else {
        ui.degrade_visible
    };
    let custom_icon = ui.state.store.snapshot().settings.custom_folder_icon;
    let tiles = build_tiles_from(
        &ui.folders,
        &ui.positions,
        ui.layout.as_ref(),
        &ui.monitors,
        hit_only,
        if custom_icon { "ico" } else { "std" },
    );
    ui.tiles = tiles;
    let exists = |id: &str, tiles: &[IconTile]| tiles.iter().any(|t| t.folder_id == id);
    if let Some(h) = &ui.hover {
        if !exists(h, &ui.tiles) {
            ui.hover = None;
        }
    }
    let drop_missing = ui
        .drop_target
        .as_ref()
        .map(|d| !exists(d, &ui.tiles))
        .unwrap_or(false);
    if drop_missing {
        ui.drop_target = None;
    }
    let snapshots = hidden_snapshots(ui);
    if let Ok(mut reg) = ui.registry.write() {
        reg.display_tiles = ui.tiles.iter().map(|t| (t.folder_id.clone(), t.rect())).collect();
        reg.hidden_icons = snapshots;
    }
    sync_overlays_visibility(ui);
    paint_all_visible(ui);
}

/// Applies state deferred while a drag / drop write-back was in progress:
/// pending layout sync, full refresh and queued drop results.
fn resume_deferred_work(ui: &mut UiState) {
    if ui.drag.is_some() {
        return;
    }
    let has_results = ui
        .drop_results
        .lock()
        .map(|q| !q.is_empty())
        .unwrap_or(false);
    if has_results {
        // Drained by WM_APP_DROP_DONE; it re-invokes this helper afterwards.
        post_to_controller(WM_APP_DROP_DONE);
        return;
    }
    if ui.drop_in_flight > 0 {
        return;
    }
    if std::mem::take(&mut ui.layout_sync_pending) {
        // SAFETY: one-shot debounce timer on our controller window.
        unsafe {
            let _ = SetTimer(Some(ui.controller), TIMER_ZORDER, ZORDER_DEBOUNCE_MS, None);
        }
    }
    if std::mem::take(&mut ui.refresh_pending) {
        // SAFETY: one-shot debounce timer on our controller window.
        unsafe {
            let _ = SetTimer(Some(ui.controller), TIMER_REFRESH, REFRESH_DEBOUNCE_MS, None);
        }
    }
}

fn after_drag_ended(ui: &mut UiState) {
    resume_deferred_work(ui);
}

// =====================================================================================
// Z-order / animation / sync timers
// =====================================================================================

fn do_zorder_fix(ui: &mut UiState) {
    let host = zorder::find_desktop_host();
    let Some(host) = host else {
        if ui.retry_count < 20 {
            ui.retry_count += 1;
            log::debug!(
                "z-order: desktop host not found, scheduling retry {}",
                ui.retry_count
            );
            // SAFETY: one-shot retry timer on our controller window.
            unsafe {
                let _ = SetTimer(Some(ui.controller), TIMER_RETRY, 500, None);
            }
        }
        return;
    };
    ui.retry_count = 0;
    for overlay in ui.overlays.values() {
        if !overlay.visible {
            continue;
        }
        match zorder::place_overlay_above_host(overlay.hwnd, host) {
            Ok(true) => log::debug!(
                "z-order: overlay for {} placed above desktop host {} ({})",
                overlay.monitor.monitor_id,
                host.0 as isize,
                zorder::class_name(host)
            ),
            Ok(false) => {}
            Err(e) => log::warn!(
                "z-order: failed for overlay {}: {e}",
                overlay.monitor.monitor_id
            ),
        }
    }
    if let Some(ghost) = ui.ghost.as_ref() {
        if ghost.visible {
            match zorder::place_window_above_overlays(ghost.hwnd, host) {
                Ok(true) => log::debug!("z-order: drag ghost placed above overlay band"),
                Ok(false) => {}
                Err(e) => log::warn!("z-order: failed for drag ghost: {e}"),
            }
        }
    }
}

fn tick_animation() -> bool {
    current_ui(|ui| {
        let Some((folder_id, start)) = ui.new_highlight.clone() else {
            return false;
        };
        let finished = start.elapsed() >= Duration::from_millis(NEW_TILE_HIGHLIGHT_MS);
        let monitor_id = ui
            .tiles
            .iter()
            .find(|t| t.folder_id == folder_id)
            .map(|t| t.monitor_id.clone());
        if finished {
            ui.new_highlight = None;
        }
        // Do not commit full-screen overlay frames while a drag is in progress;
        // the drag ghost is drawn in its own window.
        if ui.drag.is_none() {
            if let Some(mid) = monitor_id {
                if ui
                    .overlays
                    .get(&mid)
                    .map(|o| o.visible)
                    .unwrap_or(false)
                {
                    paint_overlay(ui, &mid);
                }
            }
        }
        !finished
    })
    .unwrap_or(false)
}

/// Light-weight background re-sync (foreground/Win+D events): re-reads the Shell
/// layout and triggers a full refresh when anything relevant changed (view
/// handle / DPI / icon size / spacing / flags / EasyFolder positions /
/// ShowSuperHidden). Handles Explorer restarts and external icon moves.
fn sync_layout_if_changed() {
    let changed = current_ui(|ui| {
        if ui.state.is_shutting_down() || ui.state.fixtures {
            return false;
        }
        if ui.drag.is_some() || ui.drop_in_flight > 0 {
            // Never block the UI thread with a layout read while dragging or
            // while a drop write-back is in flight; replay once it settles.
            ui.layout_sync_pending = true;
            return false;
        }
        let state = Arc::clone(&ui.state);
        let layout = match crate::desktop::run_on_sta(&state, shell::read_layout) {
            Some(Ok(l)) => l,
            _ => return false,
        };
        let show_super = shell::show_super_hidden_enabled();
        if show_super != ui.show_super_hidden {
            return true;
        }
        match &ui.layout {
            None => return true,
            Some(prev) => {
                if prev.view_hwnd != 0
                    && (prev.view_hwnd != layout.view_hwnd
                        || prev.image_size_dip != layout.image_size_dip
                        || prev.spacing != layout.spacing
                        || prev.flags != layout.flags
                        || prev.sort_columns != layout.sort_columns)
                {
                    return true;
                }
            }
        }
        let folders = crate::core::folders::list_folders(&ui.state);
        let tiles_visible = ui.state.store.snapshot().settings.tiles_visible;
        for f in &folders {
            let path_str = f.path.to_string_lossy();
            match layout.item_by_path(&path_str) {
                Some(item) => {
                    let abs = layout.abs_pos(item);
                    if ui.positions.get(&f.id) != Some(&abs) {
                        return true;
                    }
                    // A visible EasyFolder item in hide mode means hiding got lost.
                    if tiles_visible && !ui.degrade_visible && !ui.hidden.contains_key(&f.id) {
                        return true;
                    }
                }
                None => {
                    if !ui.positions.contains_key(&f.id) {
                        return true;
                    }
                }
            }
        }
        false
    })
    .unwrap_or(false);
    if changed {
        ui_refresh();
    }
}

// =====================================================================================
// Input helpers
// =====================================================================================

fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    // SAFETY: plain query.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn escape_pressed() -> bool {
    // SAFETY: plain async key state query (no hook, no ownership).
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

fn overlay_monitor_for_hwnd(ui: &UiState, hwnd: HWND) -> Option<String> {
    ui.overlays
        .values()
        .find(|o| o.hwnd == hwnd)
        .map(|o| o.monitor.monitor_id.clone())
}

fn tile_at_screen(ui: &UiState, monitor_id: &str, sx: i32, sy: i32) -> Option<String> {
    for tile in ui.tiles.iter().filter(|t| t.monitor_id == monitor_id) {
        let (l, t, w, h) = tile.hit_abs;
        if sx >= l && sx < l + w && sy >= t && sy < t + h {
            return Some(tile.folder_id.clone());
        }
    }
    None
}

fn tile_at_screen_any(ui: &UiState, sx: i32, sy: i32) -> Option<(String, String, Rect)> {
    for tile in &ui.tiles {
        let (l, t, w, h) = tile.hit_abs;
        if sx >= l && sx < l + w && sy >= t && sy < t + h {
            return Some((tile.folder_id.clone(), tile.monitor_id.clone(), tile.rect()));
        }
    }
    None
}

fn handle_tile_click(state: &AppState, folder_id: &str) {
    if let Some(coordinator) = state.popup_coordinator() {
        match coordinator.visible_folder() {
            Some(current) if current == folder_id => coordinator.close_popup(),
            _ => coordinator.open_popup(folder_id),
        }
    } else {
        log::debug!("tile clicked: {folder_id} (M3 popup coordinator not registered yet)");
    }
}

/// Computes the nearest free desktop grid cell for a release position from
/// explicit layout metrics (pure; shared by the overlay preview and the STA job).
#[allow(clippy::too_many_arguments)]
fn compute_drop_target_in(
    release_float: (i32, i32),
    image_size_dip: i32,
    spacing: (i32, i32),
    scale: f64,
    monitor_origin: (i32, i32),
    work_rect_phys: (i32, i32, i32, i32),
    occupied: &[(i32, i32)],
) -> Option<(i32, i32)> {
    let geom = GridGeom::new(
        layout::icon_px_for(image_size_dip, scale),
        spacing,
        scale,
        monitor_origin,
    );
    layout::nearest_free_cell(release_float, &geom, work_rect_phys, occupied).map(|(_, pos)| pos)
}

/// STA job for a drop: reads the live layout, recomputes the target from the
/// release position and writes the position back via `shell::move_item`.
/// Runs off the UI thread; the result is queued for `apply_drop_results`.
fn run_drop_job(input: &DropJobInput) -> DropCompletion {
    let completion = |layout: Option<DropLayoutMeta>, result: DropResult| DropCompletion {
        folder_id: input.folder_id.clone(),
        orig_pos: input.orig_abs,
        preview_pos: input.preview_pos,
        layout,
        result,
    };
    let layout = match shell::read_layout() {
        Ok(layout) => layout,
        Err(e) => {
            return completion(
                None,
                DropResult::Cancelled {
                    reason: format!("cannot read desktop layout: {e}"),
                },
            );
        }
    };
    let meta = DropLayoutMeta::from_layout(&layout);
    if let Some(reason) = layout.writeback_degraded() {
        let final_pos = layout.item_by_path(&input.path).map(|it| layout.abs_pos(it));
        return completion(
            Some(meta),
            DropResult::Degraded {
                reason: reason.to_string(),
                final_pos,
            },
        );
    }
    let mut occupied: Vec<(i32, i32)> = layout
        .items
        .iter()
        .filter(|it| {
            !it.path
                .as_deref()
                .map(|p| input.folder_paths.iter().any(|fp| shell::same_path(p, fp)))
                .unwrap_or(false)
        })
        .map(|it| layout.abs_pos(it))
        .collect();
    occupied.extend(input.other_occupied.iter().copied());
    let Some(target_pos) = compute_drop_target_in(
        input.release_float,
        layout.image_size_dip,
        layout.spacing,
        input.monitor_scale,
        input.monitor_origin,
        input.monitor_work_rect,
        &occupied,
    ) else {
        return completion(Some(meta), DropResult::NoCell);
    };
    if target_pos == input.orig_abs {
        return completion(Some(meta), DropResult::SnapBack);
    }
    log::debug!(
        "desktop: drag folder {} → target {:?} (release float {:?})",
        input.folder_id,
        target_pos,
        input.release_float
    );
    match shell::move_item(&input.desktop_path, input.path.clone(), target_pos) {
        MoveOutcome::Moved { final_pos } => {
            completion(Some(meta), DropResult::Moved { final_pos })
        }
        MoveOutcome::Degraded { reason, final_pos } => completion(
            Some(meta),
            DropResult::Degraded {
                reason,
                final_pos,
            },
        ),
        MoveOutcome::Failed(e) => {
            let layout_pos = layout.item_by_path(&input.path).map(|it| layout.abs_pos(it));
            completion(
                Some(meta),
                DropResult::Failed {
                    reason: e,
                    layout_pos,
                },
            )
        }
    }
}

fn apply_drop_results(ui: &mut UiState) {
    let results: Vec<DropCompletion> = match ui.drop_results.lock() {
        Ok(mut queue) => queue.drain(..).collect(),
        Err(e) => e.into_inner().drain(..).collect(),
    };
    if results.is_empty() {
        return;
    }
    ui.drop_in_flight = ui.drop_in_flight.saturating_sub(results.len());
    for completion in results {
        apply_drop_completion(ui, completion);
    }
    resume_deferred_work(ui);
}

fn apply_drop_completion(ui: &mut UiState, completion: DropCompletion) {
    let state = Arc::clone(&ui.state);
    let folder_id = completion.folder_id.clone();
    let current = ui.positions.get(&folder_id).copied();
    let expected = current.is_none()
        || current == Some(completion.preview_pos)
        || current == Some(completion.orig_pos);

    // Keep layout parameters in sync with the fresh Shell read when available.
    let mut layout_changed = false;
    if let Some(meta) = &completion.layout {
        if !matches!(&completion.result, DropResult::Degraded { .. }) {
            layout_changed = ui
                .layout
                .as_ref()
                .map(|l| {
                    l.view_hwnd != meta.view_hwnd
                        || l.image_size_dip != meta.image_size_dip
                        || l.spacing != meta.spacing
                        || l.flags != meta.flags
                        || l.sort_columns != meta.sort_columns
                })
                .unwrap_or(true);
            ui.layout = Some(LayoutState {
                view_hwnd: meta.view_hwnd,
                image_size_dip: meta.image_size_dip,
                spacing: meta.spacing,
                flags: meta.flags,
                sort_columns: meta.sort_columns,
            });
        }
    }

    match completion.result {
        DropResult::Moved { final_pos } => {
            if !expected {
                log::debug!("desktop: ignoring stale drop result for {folder_id}");
                return;
            }
            log::info!("desktop: moved desktop icon for {folder_id} to {final_pos:?}");
            if current != Some(final_pos) || layout_changed {
                ui.positions.insert(folder_id.clone(), final_pos);
                rebuild_tiles_light(ui);
            }
            if let Some(meta) = &completion.layout {
                if let Some(mon) =
                    monitor::monitor_at_point(&ui.monitors, final_pos.0, final_pos.1).cloned()
                {
                    let geom = GridGeom::new(
                        layout::icon_px_for(meta.image_size_dip, mon.work_area.scale),
                        meta.spacing,
                        mon.work_area.scale,
                        (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
                    );
                    // An explicit user drag is authoritative: lift any startup
                    // freeze so the new position is persisted to desktopFallback.
                    ui.fallback_frozen.remove(&folder_id);
                    persist_fallback_for(ui, &state, &folder_id, final_pos, &geom, &mon);
                }
            }
            // Quit/restore uses the registry snapshot; keep its saved_pos current
            // even when the confirmed cell matches the already-painted preview.
            update_registry_hidden(ui);
        }
        DropResult::SnapBack => {
            log::debug!(
                "desktop: drag for {folder_id} snapped back to its original cell {:?}; no write-back",
                completion.orig_pos
            );
            if expected && (current != Some(completion.orig_pos) || layout_changed) {
                ui.positions.insert(folder_id, completion.orig_pos);
                rebuild_tiles_light(ui);
            }
        }
        DropResult::NoCell => {
            log::info!(
                "desktop: no free grid cell; snapping {folder_id} back to {:?}",
                completion.orig_pos
            );
            if expected && (current != Some(completion.orig_pos) || layout_changed) {
                ui.positions.insert(folder_id, completion.orig_pos);
                rebuild_tiles_light(ui);
            }
        }
        DropResult::Cancelled { reason } => {
            log::warn!("desktop: drop cancelled — {reason}");
            if expected && (current != Some(completion.orig_pos) || layout_changed) {
                ui.positions.insert(folder_id, completion.orig_pos);
                rebuild_tiles_light(ui);
            }
        }
        DropResult::Failed { reason, layout_pos } => {
            log::warn!("desktop: move write-back failed: {reason}");
            if expected {
                let pos = layout_pos.unwrap_or(completion.orig_pos);
                ui.positions.insert(folder_id, pos);
                rebuild_tiles_light(ui);
            }
        }
        DropResult::Degraded { reason, final_pos } => {
            log::info!("desktop: move write-back degraded ({reason})");
            if let Some(pos) = final_pos {
                ui.positions.insert(folder_id, pos);
            }
            // Resync degrade state (restore hidden icons when auto-arrange/sort is on).
            let _ = refresh_inner(ui);
        }
    }
}

/// Applies a completed drag: shows the snapped icon immediately (from cached
/// geometry, no Shell calls on the UI thread) and hands the actual layout read
/// + position write-back to the STA pool; the completion is queued back here.
fn drop_drag_at(ui: &mut UiState, state: &Arc<AppState>, drag: &DragState, cursor: (i32, i32)) {
    hide_drag_ghost(ui);
    let Some(tile) = ui.tiles.iter().find(|t| t.folder_id == drag.folder_id).cloned() else {
        log::debug!("desktop: drag finished for vanished folder {}", drag.folder_id);
        let _ = refresh_inner(ui);
        return;
    };
    let Some(mon) = monitor::monitor_at_point(&ui.monitors, cursor.0, cursor.1).cloned() else {
        let _ = refresh_inner(ui);
        return;
    };
    let scale = mon.work_area.scale;
    // Recompute the floating position from the release cursor: the last
    // processed WM_MOUSEMOVE may lag behind where the user actually let go.
    let release_float = release_float_for(cursor, drag.grab_offset);
    let target_abs = release_float;
    let avg_move_us = if drag.move_count > 0 {
        (drag.move_ns / drag.move_count as u64) / 1_000
    } else {
        0
    };
    log::debug!(
        "desktop: drop {} cursor={:?} last_float={:?} release_float={:?} moves={} avg_move_us={avg_move_us}",
        tile.folder_id,
        cursor,
        drag.float_abs,
        release_float,
        drag.move_count
    );

    if state.fixtures {
        // Fixture mode: local simulated snap, no real Shell write-back.
        if let Some(layout_state) = ui.layout.clone() {
            let mut occupied: Vec<(i32, i32)> = ui
                .tiles
                .iter()
                .filter(|t| t.folder_id != tile.folder_id)
                .map(|t| t.abs_pos)
                .collect();
            for (id, pos) in &ui.positions {
                if id != &tile.folder_id && !ui.tiles.iter().any(|t| &t.folder_id == id) {
                    occupied.push(*pos);
                }
            }
            if let Some(pos) = compute_drop_target_in(
                target_abs,
                layout_state.image_size_dip,
                layout_state.spacing,
                scale,
                (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
                mon.work_rect_phys,
                &occupied,
            ) {
                ui.positions.insert(tile.folder_id.clone(), pos);
                log::debug!(
                    "fixture drag: moved folder {} locally to {:?}",
                    tile.folder_id,
                    pos
                );
            }
        }
        let _ = refresh_inner(ui);
        return;
    }

    // ---- Immediate visual snap from cached layout data (no Shell calls) ----
    let folder_paths: Vec<String> = state
        .folder_cache_snapshot()
        .iter()
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    let other_tiles: Vec<(i32, i32)> = ui
        .tiles
        .iter()
        .filter(|t| t.folder_id != tile.folder_id)
        .map(|t| t.abs_pos)
        .collect();
    let positions_only: Vec<(i32, i32)> = ui
        .positions
        .iter()
        .filter(|(id, _)| *id != &tile.folder_id && !ui.tiles.iter().any(|t| &t.folder_id == *id))
        .map(|(_, pos)| *pos)
        .collect();
    let mut other_occupied = other_tiles;
    other_occupied.extend(positions_only);

    let current_pos = ui
        .positions
        .get(&tile.folder_id)
        .copied()
        .unwrap_or(drag.orig_abs);
    let preview_target = if !ui.degrade_visible {
        ui.layout.as_ref().and_then(|layout_state| {
            let mut occupied = ui.desktop_item_abs.clone();
            occupied.extend(other_occupied.iter().copied());
            compute_drop_target_in(
                target_abs,
                layout_state.image_size_dip,
                layout_state.spacing,
                scale,
                (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
                mon.work_rect_phys,
                &occupied,
            )
        })
    } else {
        None
    };
    let preview_pos = preview_target.unwrap_or(current_pos);
    if let Some(pos) = preview_target {
        ui.positions.insert(tile.folder_id.clone(), pos);
    }
    if preview_target.map(|pos| pos != current_pos).unwrap_or(false) {
        rebuild_tiles_light(ui);
    } else {
        // The dragged tile was hidden from the base overlay while dragging;
        // bring it back (region + paint) now that the ghost is gone.
        sync_overlays_visibility(ui);
        paint_all_visible(ui);
    }

    let input = Arc::new(DropJobInput {
        folder_id: tile.folder_id.clone(),
        path: tile.path.to_string_lossy().into_owned(),
        desktop_path: state.desktop_dir.to_string_lossy().into_owned(),
        orig_abs: drag.orig_abs,
        preview_pos,
        release_float,
        monitor_scale: scale,
        monitor_work_rect: mon.work_rect_phys,
        monitor_origin: (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1),
        folder_paths,
        other_occupied,
    });
    let queue = Arc::clone(&ui.drop_results);
    let job_input = Arc::clone(&input);
    let queued = state.com.spawn(move || {
        let started = Instant::now();
        let completion = run_drop_job(&job_input);
        log::debug!(
            "desktop: drop write-back job finished in {} ms",
            started.elapsed().as_millis()
        );
        if let Ok(mut q) = queue.lock() {
            q.push(completion);
        }
        post_to_controller(WM_APP_DROP_DONE);
    });
    if queued {
        ui.drop_in_flight += 1;
        return;
    }
    // No usable STA pool (edge case): run inline like the previous sync path.
    let completion = run_drop_job(&input);
    apply_drop_completion(ui, completion);
}

fn cancel_active_drag(ui: &mut UiState, reason: &str) {
    if ui.drag.take().is_none() {
        return;
    }
    log::debug!("desktop: drag cancelled ({reason})");
    // SAFETY: one-shot drag timer on our controller window.
    unsafe {
        let _ = KillTimer(Some(ui.controller), TIMER_DRAG);
    }
    hide_drag_ghost(ui);
    ui.hover = None;
    sync_overlays_visibility(ui);
    paint_all_visible(ui);
    after_drag_ended(ui);
}

// =====================================================================================
// Drop target helpers (called from drop.rs on the desktop STA thread)
// =====================================================================================

pub fn drop_drag_over(screen_x: i32, screen_y: i32, effect: *mut DROPEFFECT) {
    current_ui(|ui| {
        let hit = tile_at_screen_any(ui, screen_x, screen_y);
        let new_target = hit.as_ref().map(|(fid, _, _)| fid.clone());
        if ui.drop_target != new_target {
            let old_monitor = ui.drop_target.as_ref().and_then(|id| {
                ui.tiles
                    .iter()
                    .find(|t| &t.folder_id == id)
                    .map(|t| t.monitor_id.clone())
            });
            let new_monitor = hit.as_ref().map(|(_, mid, _)| mid.clone());
            ui.drop_target = new_target.clone();
            if let Some(mid) = old_monitor {
                if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                    paint_overlay(ui, &mid);
                }
            }
            if let Some(mid) = new_monitor {
                if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                    paint_overlay(ui, &mid);
                }
            }
        }
        // SAFETY: OLE supplies a valid effect pointer for the duration of the call.
        unsafe {
            if !effect.is_null() {
                let allowed = *effect;
                let chosen = if (allowed.0 & DROPEFFECT_COPY.0) != 0 {
                    DROPEFFECT_COPY
                } else if (allowed.0 & DROPEFFECT_LINK.0) != 0 {
                    DROPEFFECT_LINK
                } else {
                    DROPEFFECT_NONE
                };
                *effect = if new_target.is_some() {
                    chosen
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
    });
}

pub fn drop_leave() {
    current_ui(|ui| {
        if let Some(target) = ui.drop_target.take() {
            if let Some(tile) = ui.tiles.iter().find(|t| t.folder_id == target) {
                let mid = tile.monitor_id.clone();
                if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                    paint_overlay(ui, &mid);
                }
            }
        }
    });
}

fn publish_toast(state: &AppState, payload: ToastPayload, anchor: Option<Rect>) {
    log::debug!(
        "tile toast requested: {:?} (anchor {:?})",
        payload.message,
        anchor
    );
    state
        .events
        .publish(crate::core::events::DomainEvent::ToastRequested { payload, anchor });
}

fn make_toast(message: String, tone: ToastTone, duration_ms: u64) -> ToastPayload {
    crate::windows::toast::single_payload(message, tone, duration_ms)
}

fn publish_add_result_toast(state: &AppState, result: AddResult, anchor: Option<Rect>) {
    let payload = if !result.added.is_empty() {
        make_toast(
            crate::copy::added_to_tile(result.added.len()),
            ToastTone::Info,
            5000,
        )
    } else if result.rejected.is_empty() && !result.skipped_duplicates.is_empty() {
        make_toast(
            crate::copy::TOAST_DUPLICATE_ONLY.to_string(),
            ToastTone::Info,
            4000,
        )
    } else if let Some(rejection) = result.rejected.first() {
        let message = match rejection.code {
            AddRejectCode::UnsupportedItem => crate::copy::TOAST_UNSUPPORTED_ITEM,
            AddRejectCode::NestedFolder => crate::copy::TOAST_NESTED_FOLDER,
            AddRejectCode::ShortcutCopyFailed => crate::copy::TOAST_SHORTCUT_ADD_FAILED,
            AddRejectCode::AccessDenied | AddRejectCode::NotFound => crate::copy::TOAST_ACCESS_DENIED,
            _ => crate::copy::TOAST_ACCESS_DENIED,
        };
        make_toast(message.to_string(), ToastTone::Error, 4000)
    } else {
        return;
    };
    publish_toast(state, payload, anchor);
}

pub fn drop_drop(
    data: Option<&windows::Win32::System::Com::IDataObject>,
    screen_x: i32,
    screen_y: i32,
    effect: *mut DROPEFFECT,
) {
    let info = current_ui(|ui| {
        let hit = tile_at_screen_any(ui, screen_x, screen_y);
        let result = hit.map(|(folder_id, monitor_id, rect)| {
            let state = Arc::clone(&ui.state);
            let old_target = ui.drop_target.take();
            if let Some(old) = old_target {
                if let Some(tile) = ui.tiles.iter().find(|t| t.folder_id == old) {
                    let mid = tile.monitor_id.clone();
                    if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                        paint_overlay(ui, &mid);
                    }
                }
            }
            if ui.overlays.get(&monitor_id).map(|o| o.visible).unwrap_or(false) {
                paint_overlay(ui, &monitor_id);
            }
            (folder_id, rect, state)
        });
        if result.is_none() {
            ui.drop_target = None;
        }
        // SAFETY: OLE supplies a valid effect pointer for the duration of Drop.
        unsafe {
            if !effect.is_null() {
                let allowed = *effect;
                let chosen = if (allowed.0 & DROPEFFECT_COPY.0) != 0 {
                    DROPEFFECT_COPY
                } else if (allowed.0 & DROPEFFECT_LINK.0) != 0 {
                    DROPEFFECT_LINK
                } else {
                    DROPEFFECT_NONE
                };
                *effect = if result.is_some() {
                    chosen
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        result
    })
    .flatten();

    let Some((folder_id, anchor, state)) = info else {
        return;
    };

    let paths = data.map(extract_hdrop_paths).unwrap_or_default();
    if paths.is_empty() {
        // Virtual Shell item without filesystem paths (This PC / Recycle Bin).
        let payload = make_toast(
            crate::copy::TOAST_UNSUPPORTED_ITEM.to_string(),
            ToastTone::Error,
            4000,
        );
        publish_toast(&state, payload, Some(anchor));
        return;
    }

    match crate::core::references::add_paths(
        &state,
        &folder_id,
        paths,
        ItemOrigin::DesktopDrop,
    ) {
        Ok(result) => publish_add_result_toast(&state, result, Some(anchor)),
        Err(e) => log::warn!("tile drop add_paths failed for {folder_id}: {e}"),
    }
}

// =====================================================================================
// Window procedures
// =====================================================================================

unsafe fn show_context_menu(hwnd: HWND, screen_x: i32, screen_y: i32) -> usize {
    // SAFETY: standard Win32 popup menu lifecycle; caller does not hold the UI borrow.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("打开"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_RENAME, w!("重命名"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_DELETE, w!("删除简易文件夹"));
        let _ = SetForegroundWindow(hwnd);
        let flags = (TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0) as u32;
        let result = TrackPopupMenuEx(menu, flags, screen_x, screen_y, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        result.0 as usize
    }
}

/// Restores every hidden real icon when the Windows session is ending
/// (`WM_QUERYENDSESSION` / `WM_ENDSESSION`). Runs while Explorer is still alive,
/// before Tauri's `RunEvent::Exit` teardown. Failed targets are re-hidden so the
/// next start's crash recovery applies `desktopFallback`; entries that remain
/// hidden stay tracked for the `RunEvent::Exit` safety-net retry.
fn restore_for_session_end() {
    current_ui(|ui| {
        if ui.hidden.is_empty() {
            return;
        }
        let state = Arc::clone(&ui.state);
        let desktop_path = state.desktop_dir.to_string_lossy().into_owned();
        let mut id_by_path: HashMap<String, (String, String)> = HashMap::new();
        let targets: Vec<RestoreTarget> = ui
            .hidden
            .iter()
            .map(|(id, rec)| {
                let path = rec.path.to_string_lossy().into_owned();
                id_by_path.insert(path.clone(), (id.clone(), path.clone()));
                RestoreTarget {
                    path,
                    restore_attrs: rec.restore_attrs,
                    saved_pos: ui.positions.get(id).copied(),
                }
            })
            .collect();
        let count = targets.len();
        log::info!("desktop: session ending — restoring {count} hidden real icon(s)");
        let started = Instant::now();
        match crate::desktop::run_on_sta(&state, move || {
            shell::restore_and_reposition(&desktop_path, targets, RestorePolicy::RehideOnFailure)
        }) {
            Some(outcome) => {
                log::info!(
                    "desktop: session-end restore of {count} real icon(s) took {}ms",
                    started.elapsed().as_millis()
                );
                outcome.log_summary("session-end restore");
                save_restore_markers(&state, &id_by_path, &outcome);
                let still_hidden: HashSet<String> = outcome
                    .items
                    .iter()
                    .filter(|it| !it.ok() && (it.rehidden || !it.attrs_restored))
                    .filter_map(|it| id_by_path.get(&it.path).map(|(id, _)| id.clone()))
                    .collect();
                ui.hidden.retain(|id, _| still_hidden.contains(id));
                update_registry_hidden(ui);
                log::info!(
                    "desktop: session-end restore finished ({count} target(s), {} still hidden)",
                    ui.hidden.len()
                );
            }
            None => {
                log::error!("desktop: STA pool unavailable for session-end restore");
                update_registry_hidden(ui);
            }
        }
    });
}

fn hide_all_overlays_for_shutdown() {
    current_ui(|ui| {
        let ids: Vec<String> = ui.overlays.keys().cloned().collect();
        for mid in ids {
            if let Some(overlay) = ui.overlays.get_mut(&mid) {
                if overlay.visible {
                    // SAFETY: overlay.hwnd is our live layered window on this thread.
                    unsafe {
                        let _ = ShowWindow(overlay.hwnd, SW_HIDE);
                    }
                    overlay.visible = false;
                }
            }
        }
        ui.hover = None;
        ui.drop_target = None;
        ui.drag = None;
        hide_drag_ghost(ui);
        log::debug!("desktop: overlays hidden for shutdown");
    });
}

unsafe extern "system" fn controller_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_REFRESH | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
            // SAFETY: debounce timer on our controller window.
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_DEBOUNCE_MS, None);
            }
            LRESULT(0)
        }
        WM_APP_ZORDER => {
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_ZORDER, ZORDER_DEBOUNCE_MS, None);
            }
            LRESULT(0)
        }
        WM_APP_DROP_DONE => {
            current_ui(|ui| {
                if ui.drag.is_none() {
                    apply_drop_results(ui);
                }
            });
            LRESULT(0)
        }
        WM_APP_SHUTDOWN => {
            hide_all_overlays_for_shutdown();
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            // Restore early while Explorer is still available; Windows waits for
            // every top-level window's reply before proceeding with session end.
            restore_for_session_end();
            LRESULT(1)
        }
        WM_ENDSESSION => {
            // If shutdown proceeds (wparam != 0), make sure nothing is left
            // hidden (no-op when WM_QUERYENDSESSION already restored cleanly).
            if wparam.0 != 0 {
                restore_for_session_end();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let timer_id = wparam.0;
            match timer_id {
                TIMER_REFRESH => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
                    }
                    let deferred = current_ui(|ui| {
                        if ui.drag.is_some() || ui.drop_in_flight > 0 {
                            ui.refresh_pending = true;
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                    if !deferred {
                        ui_refresh();
                    }
                }
                TIMER_ZORDER => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_ZORDER);
                    }
                    current_ui(|ui| do_zorder_fix(ui));
                    sync_layout_if_changed();
                }
                TIMER_ANIM => {
                    let still_animating = tick_animation();
                    if !still_animating {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                        }
                    }
                }
                TIMER_RETRY => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_RETRY);
                    }
                    current_ui(|ui| do_zorder_fix(ui));
                    // Explorer restarts recreate the desktop view; re-sync the
                    // Shell layout once the host is back (view HWND may change).
                    sync_layout_if_changed();
                }
                TIMER_SYNC => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_SYNC);
                    }
                    let deferred = current_ui(|ui| {
                        if ui.drag.is_some() || ui.drop_in_flight > 0 {
                            ui.refresh_pending = true;
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                    if !deferred {
                        ui_refresh();
                    }
                }
                TIMER_DRAG => {
                    let release_capture = current_ui(|ui| {
                        let dragging = ui.drag.as_ref().map(|d| d.dragging).unwrap_or(false);
                        if !dragging {
                            unsafe {
                                let _ = KillTimer(Some(ui.controller), TIMER_DRAG);
                            }
                            return false;
                        }
                        if escape_pressed() {
                            cancel_active_drag(ui, "escape");
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                    if release_capture {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // Layered window content is pushed via UpdateLayeredWindow; just validate.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED | WM_THEMECHANGED => {
            post_to_controller(WM_APP_REFRESH);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let cursor = cursor_pos();
            current_ui(|ui| {
                let Some(monitor_id) = overlay_monitor_for_hwnd(ui, hwnd) else {
                    return;
                };
                if !ui.mouse_tracked {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: registers WM_MOUSELEAVE for this window.
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        ui.mouse_tracked = true;
                    }
                }
                if let Some(drag) = ui.drag.clone() {
                    if !drag.dragging {
                        let scale = monitor::monitor_by_id(&ui.monitors, &drag.press_monitor)
                            .map(|m| m.work_area.scale)
                            .unwrap_or(1.0);
                        let dx = (cursor.0 - drag.start_screen.0) as f64;
                        let dy = (cursor.1 - drag.start_screen.1) as f64;
                        if (dx * dx + dy * dy).sqrt() / scale >= DRAG_THRESHOLD_DIP {
                            let mut d = drag.clone();
                            d.dragging = true;
                            d.float_abs = release_float_for(cursor, d.grab_offset);
                            ui.drag = Some(d.clone());
                            ui.hover = None;
                            // Drag start closes a visible popup (docs/05 §5.1).
                            let state = Arc::clone(&ui.state);
                            if let Some(coord) = state.popup_coordinator() {
                                if coord.visible_folder().is_some() {
                                    coord.close_popup();
                                }
                            }
                            unsafe {
                                let _ = SetTimer(Some(ui.controller), TIMER_DRAG, DRAG_TIMER_MS, None);
                            }
                            // Show the floating ghost in its own small layered window;
                            // the base overlay only repaints once to remove the origin tile.
                            sync_drag_ghost(ui, &d);
                            let tile_monitor = ui
                                .tiles
                                .iter()
                                .find(|t| t.folder_id == d.folder_id)
                                .map(|t| t.monitor_id.clone());
                            if let Some(mid) = tile_monitor {
                                if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                                    paint_overlay(ui, &mid);
                                }
                            }
                        }
                    } else {
                        let mut d = drag.clone();
                        let new_float = release_float_for(cursor, d.grab_offset);
                        if new_float != d.float_abs {
                            d.float_abs = new_float;
                            ui.drag = Some(d.clone());
                            // Only the tiny ghost window moves; the base overlay and
                            // its window region stay untouched for the whole drag.
                            let started = Instant::now();
                            sync_drag_ghost(ui, &d);
                            d.move_ns = d
                                .move_ns
                                .saturating_add(started.elapsed().as_nanos() as u64);
                            d.move_count = d.move_count.saturating_add(1);
                            ui.drag = Some(d);
                        }
                    }
                } else {
                    let hit = tile_at_screen(ui, &monitor_id, cursor.0, cursor.1);
                    if ui.hover != hit {
                        ui.hover = hit;
                        if ui.overlays.get(&monitor_id).map(|o| o.visible).unwrap_or(false) {
                            paint_overlay(ui, &monitor_id);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            current_ui(|ui| {
                ui.mouse_tracked = false;
                if ui.drag.is_none() && ui.hover.is_some() {
                    ui.hover = None;
                    if let Some(mid) = overlay_monitor_for_hwnd(ui, hwnd) {
                        if ui.overlays.get(&mid).map(|o| o.visible).unwrap_or(false) {
                            paint_overlay(ui, &mid);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let cursor = cursor_pos();
            let mut captured = false;
            current_ui(|ui| {
                let Some(monitor_id) = overlay_monitor_for_hwnd(ui, hwnd) else {
                    return;
                };
                let Some(folder_id) = tile_at_screen(ui, &monitor_id, cursor.0, cursor.1) else {
                    return;
                };
                let Some(tile) = ui.tiles.iter().find(|t| t.folder_id == folder_id) else {
                    return;
                };
                let abs_pos = tile.abs_pos;
                ui.drag = Some(DragState {
                    folder_id: folder_id.clone(),
                    press_monitor: monitor_id.clone(),
                    start_screen: cursor,
                    grab_offset: (cursor.0 - abs_pos.0, cursor.1 - abs_pos.1),
                    dragging: false,
                    float_abs: abs_pos,
                    orig_abs: abs_pos,
                    move_count: 0,
                    move_ns: 0,
                });
                ui.hover = Some(folder_id);
                if ui.overlays.get(&monitor_id).map(|o| o.visible).unwrap_or(false) {
                    paint_overlay(ui, &monitor_id);
                }
                captured = true;
            });
            if captured {
                unsafe {
                    SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let cursor = cursor_pos();
            let mut click: Option<(Arc<AppState>, String)> = None;
            let mut release_capture = false;
            current_ui(|ui| {
                let Some(drag) = ui.drag.take() else {
                    return;
                };
                unsafe {
                    let _ = KillTimer(Some(ui.controller), TIMER_DRAG);
                }
                release_capture = true;
                if drag.dragging {
                    let state = Arc::clone(&ui.state);
                    drop_drag_at(ui, &state, &drag, cursor);
                } else {
                    if let Some(hit) = tile_at_screen(ui, &drag.press_monitor, cursor.0, cursor.1) {
                        if hit == drag.folder_id {
                            click = Some((Arc::clone(&ui.state), drag.folder_id.clone()));
                        }
                    }
                    ui.hover = None;
                    sync_overlays_visibility(ui);
                    paint_all_visible(ui);
                }
                after_drag_ended(ui);
            });
            if release_capture {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if let Some((state, folder_id)) = click {
                handle_tile_click(&state, &folder_id);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            let mut was_dragging = false;
            current_ui(|ui| {
                if let Some(drag) = ui.drag.take() {
                    was_dragging = drag.dragging;
                    ui.hover = None;
                    log::debug!("desktop: drag cancelled (capture lost)");
                    unsafe {
                        let _ = KillTimer(Some(ui.controller), TIMER_DRAG);
                    }
                    hide_drag_ghost(ui);
                    sync_overlays_visibility(ui);
                    paint_all_visible(ui);
                    after_drag_ended(ui);
                }
            });
            let _ = was_dragging;
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let cursor = cursor_pos();
            let hit = current_ui(|ui| {
                let monitor_id = overlay_monitor_for_hwnd(ui, hwnd)?;
                let folder_id = tile_at_screen(ui, &monitor_id, cursor.0, cursor.1)?;
                let state = Arc::clone(&ui.state);
                Some((folder_id, state))
            })
            .flatten();
            if let Some((folder_id, state)) = hit {
                let cmd = unsafe { show_context_menu(hwnd, cursor.0, cursor.1) };
                match cmd {
                    MENU_OPEN => handle_tile_click(&state, &folder_id),
                    MENU_RENAME => state.request_rename(&folder_id),
                    MENU_DELETE => state.request_delete(&folder_id),
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{FolderMeta, PopupSize};
    use crate::state::PopupCoordinator;
    use std::sync::Mutex;

    struct FakeCoordinator {
        inner: Mutex<(Option<String>, Vec<String>)>,
    }

    impl FakeCoordinator {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                inner: Mutex::new((None, Vec::new())),
            })
        }
        fn set_visible(&self, folder: Option<&str>) {
            self.inner.lock().unwrap().0 = folder.map(|s| s.to_string());
        }
        fn calls(&self) -> Vec<String> {
            self.inner.lock().unwrap().1.clone()
        }
    }

    impl PopupCoordinator for FakeCoordinator {
        fn visible_folder(&self) -> Option<String> {
            self.inner.lock().unwrap().0.clone()
        }
        fn open_popup(&self, folder_id: &str) {
            self.inner
                .lock()
                .unwrap()
                .1
                .push(format!("open:{folder_id}"));
        }
        fn close_popup(&self) {
            self.inner.lock().unwrap().1.push("close".to_string());
        }
    }

    #[test]
    fn tile_click_opens_switches_and_closes_via_coordinator() {
        let (_dir, state) = crate::core::test_support::temp_state();
        let coordinator = FakeCoordinator::new();
        state.set_popup_coordinator(coordinator.clone());

        // Popup hidden -> open the clicked folder.
        handle_tile_click(&state, "f1");
        // Popup showing f1 -> clicking f1 closes it.
        coordinator.set_visible(Some("f1"));
        handle_tile_click(&state, "f1");
        // Popup showing f1 -> clicking another folder switches (open f2).
        coordinator.set_visible(Some("f1"));
        handle_tile_click(&state, "f2");

        assert_eq!(coordinator.calls(), vec!["open:f1", "close", "open:f2"]);
    }

    fn fake_monitor(id: &str, origin: (i32, i32), size: (i32, i32), scale: f64, primary: bool) -> MonitorInfo {
        MonitorInfo {
            monitor_id: id.to_string(),
            device_name: id.to_string(),
            work_area: crate::core::model::MonitorWorkArea {
                monitor_id: id.to_string(),
                x: origin.0,
                y: origin.1,
                width: size.0 as f64 / scale,
                height: size.1 as f64 / scale,
                scale,
            },
            monitor_rect_phys: (origin.0, origin.1, origin.0 + size.0, origin.1 + size.1),
            work_rect_phys: (origin.0, origin.1, origin.0 + size.0, origin.1 + size.1),
            is_primary: primary,
            hmonitor: 0,
        }
    }

    fn fake_folder(id: &str, name: &str, path: &str) -> FolderEntry {
        FolderEntry {
            id: id.to_string(),
            name: name.to_string(),
            path: PathBuf::from(path),
            meta: FolderMeta {
                schema_version: 1,
                id: id.to_string(),
                created_at: String::new(),
                updated_at: String::new(),
                popup: PopupSize::default(),
                item_order: None,
                desktop_fallback: None,
                extra: serde_json::Map::new(),
            },
        }
    }

    #[test]
    fn build_tiles_maps_real_positions_to_monitor_dip_and_hit_rect() {
        let monitors = vec![fake_monitor("M1", (0, 0), (2560, 1504), 2.0, true)];
        let layout_state = LayoutState {
            view_hwnd: 1,
            image_size_dip: 33,
            spacing: (150, 166),
            flags: shell::FWF_SNAPTOGRID,
            sort_columns: 0,
        };
        let folders = vec![
            fake_folder("f1", "开发工具", r"C:\Users\A\Desktop\开发工具"),
            fake_folder("f2", "学习资料", r"C:\Users\A\Desktop\学习资料"),
            fake_folder("f3", "未定位", r"C:\Users\A\Desktop\未定位"),
        ];
        let mut positions = HashMap::new();
        positions.insert("f1".to_string(), (42, 2));
        positions.insert("f2".to_string(), (642, 500));
        let tiles = build_tiles_from(
            &folders,
            &positions,
            Some(&layout_state),
            &monitors,
            false,
            "ico",
        );
        assert_eq!(tiles.len(), 2, "folder without position is not rendered yet");
        let t1 = &tiles[0];
        assert_eq!(t1.folder_id, "f1");
        assert_eq!(t1.monitor_id, "M1");
        assert_eq!((t1.x, t1.y), (21.0, 1.0)); // (42,2) px @200% → DIP
        assert_eq!(t1.size_dip, 33.0);
        assert_eq!(t1.pitch_dip, (75.0, 83.0));
        assert_eq!(t1.icon_px, 66);
        assert_eq!(t1.abs_pos, (42, 2));
        // Hit rect: cell left = 42 - 42 = 0, width 150, height 66+8+66=140.
        assert_eq!(t1.hit_abs, (0, 2, 150, 140));
        let rect = t1.rect();
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (21.0, 1.0, 33.0, 33.0));
        let t2 = &tiles[1];
        assert_eq!(t2.abs_pos, (642, 500));
        assert_eq!(t2.hit_abs, (600, 500, 150, 140));
    }

    #[test]
    fn build_tiles_marks_degraded_hit_only_tiles() {
        let monitors = vec![fake_monitor("M1", (0, 0), (1920, 1040), 1.0, true)];
        let layout_state = LayoutState {
            view_hwnd: 1,
            image_size_dip: 48,
            spacing: (150, 206),
            flags: 0,
            sort_columns: 0,
        };
        let folders = vec![fake_folder("f1", "A", r"C:\Users\A\Desktop\A")];
        let mut positions = HashMap::new();
        positions.insert("f1".to_string(), (27, 2));
        let tiles = build_tiles_from(
            &folders,
            &positions,
            Some(&layout_state),
            &monitors,
            true,
            "ico",
        );
        assert_eq!(tiles.len(), 1);
        assert!(tiles[0].hit_only);
        assert_eq!(tiles[0].icon_px, 48);
        assert_eq!(tiles[0].pitch_dip, (150.0, 206.0));
    }

    #[test]
    fn build_tiles_places_icons_on_secondary_monitor_with_its_scale() {
        let monitors = vec![
            fake_monitor("M1", (0, 0), (2560, 1504), 2.0, true),
            fake_monitor("M2", (2560, 0), (1920, 1040), 1.0, false),
        ];
        let layout_state = LayoutState {
            view_hwnd: 1,
            image_size_dip: 33,
            spacing: (150, 166),
            flags: 0,
            sort_columns: 0,
        };
        let folders = vec![fake_folder("f1", "B", r"C:\Users\A\Desktop\B")];
        let mut positions = HashMap::new();
        positions.insert("f1".to_string(), (2560 + 58, 2));
        let tiles = build_tiles_from(
            &folders,
            &positions,
            Some(&layout_state),
            &monitors,
            false,
            "ico",
        );
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].monitor_id, "M2");
        assert_eq!(tiles[0].icon_px, 33);
        assert_eq!((tiles[0].x, tiles[0].y), (58.0, 2.0));
        assert_eq!(tiles[0].pitch_dip, (150.0, 166.0));
    }

    #[test]
    fn fallback_position_maps_grid_cell_back_to_pixels() {
        let monitors = vec![fake_monitor("M1", (0, 0), (2560, 1504), 2.0, true)];
        let layout = DesktopLayout {
            view_hwnd: 1,
            view_origin: (0, 0),
            image_size_dip: 33,
            spacing: (150, 166),
            flags: 0,
            sort_columns: 0,
            items: Vec::new(),
        };
        let fb = DesktopFallback {
            monitor_id: Some("M1".into()),
            col: 4,
            row: 3,
        };
        assert_eq!(fallback_abs_pos(&fb, &layout, &monitors), Some((642, 500)));
        let fb_primary = DesktopFallback {
            monitor_id: None,
            col: 0,
            row: 0,
        };
        assert_eq!(fallback_abs_pos(&fb_primary, &layout, &monitors), Some((42, 2)));
    }

    #[test]
    fn fixture_first_free_follows_column_major_desktop_order() {
        let mon = fake_monitor("M1", (0, 0), (2560, 1504), 2.0, true);
        let geom = GridGeom::new(66, (150, 166), 2.0, (0, 0));
        let first = fixture_first_free(&mon, &geom, &[]);
        assert_eq!(first, (42, 2));
        let second = fixture_first_free(&mon, &geom, &[first]);
        assert_eq!(second, (42, 168));
        // 8 rows fit (2 + row×166 + 66 <= 1504 → row ≤ 8): next goes to column 1.
        let mut occupied = Vec::new();
        for row in 0..9 {
            occupied.push(geom.cell_to_abs(0, row));
        }
        let next = fixture_first_free(&mon, &geom, &occupied);
        assert_eq!(next, (192, 2));
    }

    #[test]
    fn release_float_uses_release_cursor_and_not_stale_move() {
        // Stale float_abs from an earlier WM_MOUSEMOVE is ignored; the release
        // position is rebuilt from the cursor at button-up.
        let cursor = (500, 400);
        let grab_offset = (10, 20);
        assert_eq!(release_float_for(cursor, grab_offset), (490, 380));
    }

    #[test]
    fn drop_target_snaps_release_point_to_nearest_free_grid_cell() {
        let mon = fake_monitor("M1", (0, 0), (2560, 1504), 2.0, true);
        let origin = (mon.monitor_rect_phys.0, mon.monitor_rect_phys.1);
        // Empty desktop: nearest cell to (700, 200) is (642, 168).
        assert_eq!(
            compute_drop_target_in(
                (700, 200),
                33,
                (150, 166),
                2.0,
                origin,
                mon.work_rect_phys,
                &[]
            ),
            Some((642, 168))
        );
        // Occupied target cell → adjacent grid cell, never the occupied one.
        let pos = compute_drop_target_in(
            (700, 200),
            33,
            (150, 166),
            2.0,
            origin,
            mon.work_rect_phys,
            &[(642, 168)],
        )
        .unwrap();
        assert_ne!(pos, (642, 168));
        assert_eq!((pos.0 - 42) % 150, 0);
        assert_eq!((pos.1 - 2) % 166, 0);
        // Clamped to the work area (no icon or part of it over the taskbar).
        let clamped = compute_drop_target_in(
            (600, 5000),
            33,
            (150, 166),
            2.0,
            origin,
            mon.work_rect_phys,
            &[],
        )
        .unwrap();
        assert_eq!(clamped, (642, 1330));
        assert!(clamped.1 + 66 <= 1504);
    }
}
