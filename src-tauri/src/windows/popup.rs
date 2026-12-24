//! M3 popup window manager (docs/06 §2).
//!
//! Owns the single reusable `popup` Tauri window state machine:
//! `HIDDEN ⇄ OPENING → OPEN ⇄ MAXIMIZED → CLOSING → HIDDEN`.
//! Position is always recomputed from the tile anchor; custom size is persisted
//! per folder; focus loss follows the deferred-close / modal-suppression rules.

use crate::core::errors::AppError;
use crate::core::events::DomainEvent;
use crate::core::folders;
use crate::core::model::{
    ToggleMaximizeResult, DEFAULT_POPUP_HEIGHT, DEFAULT_POPUP_WIDTH, MIN_POPUP_HEIGHT,
    MIN_POPUP_WIDTH,
};
use crate::state::{AppState, PopupCoordinator};
use crate::windows::labels;
use crate::windows::popup_geometry::{
    self, TileAnchor, WorkArea,
};
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, WebviewWindow, WindowEvent};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SC_MINIMIZE, WM_SYSCOMMAND};

const DEFERRED_POLL: Duration = Duration::from_millis(25);
const GRACE_DELAY: Duration = Duration::from_millis(140);
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(200);
const SUBCLASS_ID: usize = 0xEF01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupState {
    Hidden,
    Opening,
    Open,
    Maximized,
    Closing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeferredClose {
    Polling { next_poll: Instant },
    Grace { deadline: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowMetrics {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Thin abstraction over the real Tauri window so the state machine can be
/// unit-tested with a fake backend.
pub trait PopupBackend: Send + Sync {
    fn set_size(&self, width_px: u32, height_px: u32);
    fn set_position(&self, x: i32, y: i32);
    fn set_always_on_top(&self, on: bool);
    fn show(&self);
    fn hide(&self);
    fn focus(&self);
    fn work_area_current_monitor(&self) -> Option<WorkArea>;
    fn work_area_primary(&self) -> Option<WorkArea>;
    fn metrics(&self) -> Option<WindowMetrics>;
    fn left_button_down(&self) -> bool;
    fn emit(&self, event: &str, payload: Value);
}

struct TauriPopupBackend {
    window: WebviewWindow,
}

fn monitor_to_work(monitor: &tauri::Monitor) -> WorkArea {
    let wa = monitor.work_area();
    WorkArea {
        left: wa.position.x,
        top: wa.position.y,
        width_px: wa.size.width,
        height_px: wa.size.height,
        scale: monitor.scale_factor(),
    }
}

impl TauriPopupBackend {
    /// Tauri re-applies some window styles during show/always-on-top; enforce the
    /// contract tool-window traits (WS_EX_TOOLWINDOW, no WS_EX_APPWINDOW) again.
    fn fix_tool_styles(&self) {
        if let Ok(hwnd) = self.window.hwnd() {
            if let Err(e) = crate::windows::apply_tool_window_styles(hwnd) {
                log::debug!("popup: reapply tool styles failed: {e}");
            }
        }
    }
}

impl PopupBackend for TauriPopupBackend {
    fn set_size(&self, width_px: u32, height_px: u32) {
        if let Err(e) = self
            .window
            .set_size(tauri::PhysicalSize::new(width_px, height_px))
        {
            log::warn!("popup: set_size failed: {e}");
        }
    }

    fn set_position(&self, x: i32, y: i32) {
        if let Err(e) = self
            .window
            .set_position(tauri::PhysicalPosition::new(x, y))
        {
            log::warn!("popup: set_position failed: {e}");
        }
    }

    fn set_always_on_top(&self, on: bool) {
        if let Err(e) = self.window.set_always_on_top(on) {
            log::warn!("popup: set_always_on_top({on}) failed: {e}");
        }
        self.fix_tool_styles();
    }

    fn show(&self) {
        if let Err(e) = self.window.show() {
            log::warn!("popup: show failed: {e}");
        }
        self.fix_tool_styles();
    }

    fn hide(&self) {
        if let Err(e) = self.window.hide() {
            log::warn!("popup: hide failed: {e}");
        }
    }

    fn focus(&self) {
        if let Ok(hwnd) = self.window.hwnd() {
            // SAFETY: hwnd belongs to our popup window on this process.
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        if let Err(e) = self.window.set_focus() {
            log::warn!("popup: set_focus failed: {e}");
        }
        self.fix_tool_styles();
    }

    fn work_area_current_monitor(&self) -> Option<WorkArea> {
        self.window
            .current_monitor()
            .ok()
            .flatten()
            .map(|m| monitor_to_work(&m))
    }

    fn work_area_primary(&self) -> Option<WorkArea> {
        self.window
            .primary_monitor()
            .ok()
            .flatten()
            .map(|m| monitor_to_work(&m))
    }

    fn metrics(&self) -> Option<WindowMetrics> {
        let pos = self.window.outer_position().ok()?;
        let size = self.window.inner_size().ok()?;
        Some(WindowMetrics {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        })
    }

    fn left_button_down(&self) -> bool {
        // SAFETY: read-only key state query, safe from any thread.
        unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
    }

    fn emit(&self, event: &str, payload: Value) {
        let _ = self
            .window
            .app_handle()
            .emit_to(labels::POPUP, event, payload);
    }
}

#[derive(Debug, Clone)]
struct ResizePending {
    folder_id: String,
    width_dip: f64,
    height_dip: f64,
    work_width: f64,
    work_height: f64,
    deadline: Instant,
}

struct Inner {
    state: PopupState,
    page_loaded: bool,
    pending_open: Option<String>,
    current_folder_id: Option<String>,
    custom_size: (f64, f64),
    pre_max_rect: Option<(i32, i32, u32, u32)>,
    modal_suppression_count: u32,
    deferred_close: Option<DeferredClose>,
    external_drag_active: bool,
    pending_switch_folder_id: Option<String>,
    resize_pending: Option<ResizePending>,
    shutdown: bool,
}

impl Inner {
    fn is_visible(&self) -> bool {
        matches!(self.state, PopupState::Open | PopupState::Maximized)
    }
}

struct Presentation {
    width_dip: f64,
    height_dip: f64,
    width_px: u32,
    height_px: u32,
    x: i32,
    y: i32,
}

pub struct PopupManager {
    state: Arc<AppState>,
    backend: Arc<dyn PopupBackend>,
    inner: Arc<Mutex<Inner>>,
    cond: Arc<Condvar>,
}

impl PopupManager {
    /// Builds the manager around any backend (production: Tauri window; tests: fake).
    pub fn new(state: Arc<AppState>, backend: Arc<dyn PopupBackend>) -> Arc<Self> {
        let manager = Arc::new(Self {
            state,
            backend,
            inner: Arc::new(Mutex::new(Inner {
                state: PopupState::Hidden,
                page_loaded: false,
                pending_open: None,
                current_folder_id: None,
                custom_size: (DEFAULT_POPUP_WIDTH, DEFAULT_POPUP_HEIGHT),
                pre_max_rect: None,
                modal_suppression_count: 0,
                deferred_close: None,
                external_drag_active: false,
                pending_switch_folder_id: None,
                resize_pending: None,
                shutdown: false,
            })),
            cond: Arc::new(Condvar::new()),
        });

        let worker = Arc::clone(&manager);
        if let Err(e) = thread::Builder::new()
            .name("ef-popup-worker".to_string())
            .spawn(move || worker.worker_loop())
        {
            log::error!("popup: failed to spawn worker thread: {e}");
        }

        let weak = Arc::downgrade(&manager);
        if let Err(e) = thread::Builder::new()
            .name("ef-popup-events".to_string())
            .spawn(move || folder_event_loop(weak))
        {
            log::error!("popup: failed to spawn folder event thread: {e}");
        }

        manager
    }

    /// Production startup: wires the Tauri window events, Win32 subclass, and
    /// M1/M2 hooks. Call from Tauri `setup` after the popup window exists.
    pub fn start(state: Arc<AppState>, window: WebviewWindow) -> Arc<Self> {
        if let Err(e) = window.set_min_size(Some(tauri::LogicalSize::new(
            MIN_POPUP_WIDTH,
            MIN_POPUP_HEIGHT,
        ))) {
            log::warn!("popup: set_min_size failed: {e}");
        }
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: installs a subclass proc on our popup window to swallow SC_MINIMIZE.
            unsafe {
                let _ = SetWindowSubclass(hwnd, Some(popup_subclass_proc), SUBCLASS_ID, 0);
            }
        }

        let backend: Arc<dyn PopupBackend> = Arc::new(TauriPopupBackend {
            window: window.clone(),
        });
        let manager = Self::new(Arc::clone(&state), backend);

        let event_manager = Arc::clone(&manager);
        window.on_window_event(move |event| match event {
            WindowEvent::Focused(focused) => event_manager.on_focus_changed(*focused),
            WindowEvent::Resized(size) => event_manager.on_window_resized(size.width, size.height),
            WindowEvent::CloseRequested { api, .. } => {
                // Alt+F4 / system close: hide, never destroy the WebView.
                api.prevent_close();
                event_manager.close_popup();
            }
            _ => {}
        });

        // M1 launch success closes the popup.
        let close_manager = Arc::clone(&manager);
        state.set_popup_close_hook(Arc::new(move || close_manager.close_popup()));
        // M2 tile clicks route through the PopupCoordinator implementation below.
        state.set_popup_coordinator(manager.clone());

        manager
    }

    /// Called once the popup WebView finished loading (or from a fallback path).
    pub fn on_page_loaded(&self) {
        let pending = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.page_loaded = true;
            inner.pending_open.take()
        };
        if let Some(folder_id) = pending {
            self.open_popup(&folder_id);
        }
    }

    /// Test / exit helper: stops the background worker.
    pub fn shutdown(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.shutdown = true;
        self.cond.notify_all();
    }

    pub fn modal_suppression_count(&self) -> u32 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .modal_suppression_count
    }

    pub fn state(&self) -> PopupState {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).state
    }

    // ---------- open / switch ----------

    fn presentation(&self, folder_id: &str) -> Result<Presentation, AppError> {
        let entry = folders::find_entry(&self.state, folder_id)?;

        let anchor_and_work = self.anchor_and_work(folder_id);
        let work = anchor_and_work
            .map(|(_, w)| w)
            .or_else(|| self.backend.work_area_primary())
            .or_else(|| self.backend.work_area_current_monitor())
            .ok_or_else(|| AppError::io_error("no monitor work area available"))?;
        let (width_dip, height_dip) = popup_geometry::clamp_popup_size_dip(
            entry.meta.popup.width,
            entry.meta.popup.height,
            &work,
        );
        let (width_px, height_px) = popup_geometry::dip_to_px((width_dip, height_dip), &work);
        let anchor = anchor_and_work.map(|(a, _)| a);
        let (x, y) =
            popup_geometry::compute_popup_position(anchor, (width_px, height_px), &work);
        Ok(Presentation {
            width_dip,
            height_dip,
            width_px,
            height_px,
            x,
            y,
        })
    }

    /// Tile anchor (from M2) + the tile's monitor work area.
    fn anchor_and_work(&self, folder_id: &str) -> Option<(TileAnchor, WorkArea)> {
        let desktop = self.state.desktop_service()?;
        let rect = desktop.tile_rect(folder_id)?;
        let wa = desktop.monitor_work_area(&rect.monitor_id)?;
        let scale = if wa.scale > 0.0 { wa.scale } else { 1.0 };
        let work = WorkArea {
            left: wa.x,
            top: wa.y,
            width_px: (wa.width * scale).round().max(1.0) as u32,
            height_px: (wa.height * scale).round().max(1.0) as u32,
            scale,
        };
        Some((
            TileAnchor {
                x_dip: rect.x,
                y_dip: rect.y,
                height_dip: rect.height,
            },
            work,
        ))
    }

    fn apply_presentation(&self, p: &Presentation, focus: bool, show: bool) {
        self.backend.set_size(p.width_px, p.height_px);
        self.backend.set_position(p.x, p.y);
        self.backend.set_always_on_top(true);
        if show {
            self.backend.show();
        }
        if focus {
            self.backend.focus();
        }
    }

    /// Opens the popup for `folder_id`; toggles closed when it already shows the
    /// same folder, and switches in place for another folder (docs/06 §2.3).
    pub fn open_popup(&self, folder_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.shutdown {
            return;
        }

        if inner.is_visible() {
            if inner.current_folder_id.as_deref() == Some(folder_id) {
                drop(inner);
                self.close_popup();
                return;
            }
            // Switch in place: no hide/show, no flicker.
            self.flush_pending_resize_locked(&mut inner);
            inner.deferred_close = None;
            inner.pending_switch_folder_id = Some(folder_id.to_string());
            match self.presentation(folder_id) {
                Ok(p) => {
                    inner.current_folder_id = Some(folder_id.to_string());
                    inner.custom_size = (p.width_dip, p.height_dip);
                    inner.state = PopupState::Open;
                    inner.pre_max_rect = None;
                    inner.pending_switch_folder_id = None;
                    inner.resize_pending = None;
                    drop(inner);
                    // Switch in place: window is already visible, never hide/show.
                    self.apply_presentation(&p, true, false);
                    self.backend.emit("popup:open", json!({ "folderId": folder_id }));
                    self.backend
                        .emit("popup:state", json!({ "maximized": false }));
                    log::debug!("popup: switched to folder {folder_id}");
                }
                Err(e) => {
                    inner.pending_switch_folder_id = None;
                    log::warn!("popup: switch to {folder_id} failed: {e}");
                }
            }
            return;
        }

        if !inner.page_loaded {
            inner.pending_open = Some(folder_id.to_string());
            log::debug!("popup: WebView not ready; queued open for {folder_id}");
            return;
        }
        if inner.state != PopupState::Hidden {
            return;
        }

        match self.presentation(folder_id) {
            Ok(p) => {
                inner.state = PopupState::Opening;
                inner.current_folder_id = Some(folder_id.to_string());
                inner.custom_size = (p.width_dip, p.height_dip);
                inner.pending_open = None;
                inner.deferred_close = None;
                inner.external_drag_active = false;
                inner.pending_switch_folder_id = None;
                inner.pre_max_rect = None;
                inner.resize_pending = None;
                drop(inner);

                self.apply_presentation(&p, true, true);

                {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if inner.state == PopupState::Opening {
                        inner.state = PopupState::Open;
                    }
                }
                self.backend.emit("popup:open", json!({ "folderId": folder_id }));
                self.backend
                    .emit("popup:state", json!({ "maximized": false }));
                log::debug!(
                    "popup: opened folder {folder_id} at ({}, {}) {}x{} px ({}x{} DIP)",
                    p.x,
                    p.y,
                    p.width_px,
                    p.height_px,
                    p.width_dip,
                    p.height_dip
                );
            }
            Err(e) => log::warn!("popup: cannot open {folder_id}: {e}"),
        }
    }

    /// Hides the popup, cancels topmost and clears transient state; never destroys.
    pub fn close_popup(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(inner.state, PopupState::Hidden | PopupState::Closing) {
            return;
        }
        let was_maximized = inner.state == PopupState::Maximized;
        let previous = inner.state;
        if !was_maximized {
            self.flush_pending_resize_locked(&mut inner);
        } else {
            inner.resize_pending = None;
        }
        inner.state = PopupState::Closing;
        inner.deferred_close = None;
        inner.pending_switch_folder_id = None;
        inner.external_drag_active = false;
        inner.pre_max_rect = None;
        inner.current_folder_id = None;
        inner.pending_open = None;
        self.cond.notify_all();
        drop(inner);

        self.backend.set_always_on_top(false);
        self.backend.hide();

        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.state = PopupState::Hidden;
            self.cond.notify_all();
        }
        log::debug!("popup: closed (was {:?})", previous);
    }

    // ---------- maximize ----------

    pub fn toggle_maximize(&self) -> ToggleMaximizeResult {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match inner.state {
            PopupState::Open => {
                let Some(metrics) = self.backend.metrics() else {
                    log::warn!("popup: maximize failed (no window metrics)");
                    return ToggleMaximizeResult { maximized: false };
                };
                let Some(work) = self
                    .backend
                    .work_area_current_monitor()
                    .or_else(|| self.backend.work_area_primary())
                else {
                    log::warn!("popup: maximize failed (no monitor work area)");
                    return ToggleMaximizeResult { maximized: false };
                };
                self.flush_pending_resize_locked(&mut inner);
                inner.pre_max_rect = Some((metrics.x, metrics.y, metrics.width, metrics.height));
                inner.state = PopupState::Maximized;
                let (x, y, w, h) = popup_geometry::maximized_rect(&work);
                drop(inner);
                self.backend.set_position(x, y);
                self.backend.set_size(w, h);
                self.backend
                    .emit("popup:state", json!({ "maximized": true }));
                log::debug!("popup: maximized to ({x},{y}) {w}x{h}");
                ToggleMaximizeResult { maximized: true }
            }
            PopupState::Maximized => {
                let pre = inner.pre_max_rect.take();
                let work = self
                    .backend
                    .work_area_current_monitor()
                    .or_else(|| self.backend.work_area_primary());
                let custom = inner.custom_size;
                inner.state = PopupState::Open;
                let rect = match (pre, work) {
                    (Some(r), Some(w)) => popup_geometry::clamp_window_rect(r, &w),
                    (Some(r), None) => r,
                    (None, Some(w)) => {
                        let px = popup_geometry::dip_to_px(custom, &w);
                        let (x, y) = popup_geometry::compute_popup_position(None, px, &w);
                        (x, y, px.0, px.1)
                    }
                    (None, None) => return ToggleMaximizeResult { maximized: true },
                };
                drop(inner);
                self.backend.set_position(rect.0, rect.1);
                self.backend.set_size(rect.2, rect.3);
                self.backend
                    .emit("popup:state", json!({ "maximized": false }));
                log::debug!(
                    "popup: restored to ({},{}) {}x{}",
                    rect.0,
                    rect.1,
                    rect.2,
                    rect.3
                );
                ToggleMaximizeResult { maximized: false }
            }
            _ => ToggleMaximizeResult { maximized: false },
        }
    }

    // ---------- resize ----------

    pub fn on_window_resized(&self, width_px: u32, height_px: u32) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.state != PopupState::Open {
            return;
        }
        let Some(folder_id) = inner.current_folder_id.clone() else {
            return;
        };
        let Some(work) = self
            .backend
            .work_area_current_monitor()
            .or_else(|| self.backend.work_area_primary())
        else {
            return;
        };
        let scale = work.scale();
        let w_dip = width_px as f64 / scale;
        let h_dip = height_px as f64 / scale;
        let (clamped_w, clamped_h) = popup_geometry::clamp_popup_size_dip(w_dip, h_dip, &work);
        if (clamped_w - w_dip).abs() > 0.75 || (clamped_h - h_dip).abs() > 0.75 {
            let px = popup_geometry::dip_to_px((clamped_w, clamped_h), &work);
            drop(inner);
            log::debug!("popup: clamping resize to {}x{} px", px.0, px.1);
            self.backend.set_size(px.0, px.1);
            return;
        }
        // Programmatic open / restore uses exactly custom_size -> ignore.
        if (w_dip - inner.custom_size.0).abs() <= 1.0 && (h_dip - inner.custom_size.1).abs() <= 1.0
        {
            return;
        }
        let deadline = Instant::now() + RESIZE_DEBOUNCE;
        inner.resize_pending = Some(ResizePending {
            folder_id,
            width_dip: w_dip,
            height_dip: h_dip,
            work_width: work.width_dip(),
            work_height: work.height_dip(),
            deadline,
        });
        self.cond.notify_all();
        log::debug!("popup: resize pending {:.1}x{:.1} DIP", w_dip, h_dip);
    }

    fn flush_pending_resize_locked(&self, inner: &mut Inner) {
        let Some(pending) = inner.resize_pending.take() else {
            return;
        };
        if inner.state != PopupState::Open
            || inner.current_folder_id.as_deref() != Some(pending.folder_id.as_str())
        {
            return;
        }
        inner.custom_size = (pending.width_dip, pending.height_dip);
        if let Err(e) = folders::set_popup_size(
            &self.state,
            &pending.folder_id,
            pending.width_dip,
            pending.height_dip,
            pending.work_width,
            pending.work_height,
        ) {
            log::warn!("popup: flush pending size failed: {e}");
        }
        if let Err(e) = self.state.store.flush() {
            log::warn!("popup: flush store failed: {e}");
        }
    }

    // ---------- focus / close state machine ----------

    pub fn on_focus_changed(&self, focused: bool) {
        log::debug!(
            "popup: Focused({focused}) event (state={:?}, left_down={})",
            self.state(),
            self.backend.left_button_down()
        );
        if focused {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.deferred_close.is_some() {
                inner.deferred_close = None;
                self.cond.notify_all();
                log::debug!("popup: focus regained; canceled deferred close");
            }
            return;
        }
        self.on_focus_lost();
    }

    fn on_focus_lost(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.is_visible() {
            return;
        }
        if inner.modal_suppression_count > 0 {
            log::debug!(
                "popup: focus lost ignored (modal suppression count={})",
                inner.modal_suppression_count
            );
            return;
        }
        if inner.external_drag_active {
            log::debug!("popup: focus lost ignored (external drag active)");
            return;
        }
        if self.backend.left_button_down() {
            inner.deferred_close = Some(DeferredClose::Polling {
                next_poll: Instant::now() + DEFERRED_POLL,
            });
            self.cond.notify_all();
            log::debug!("popup: focus lost with left button down -> deferred close");
            return;
        }
        drop(inner);
        log::debug!("popup: focus lost -> closing");
        self.close_popup();
    }

    /// `popup_external_drag` IPC: frontend reports OS drag enter/leave.
    pub fn on_external_drag(&self, active: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.external_drag_active = active;
        if active && inner.deferred_close.is_some() {
            inner.deferred_close = None;
            self.cond.notify_all();
            log::debug!("popup: external drag active canceled deferred close");
        }
        log::debug!("popup: external drag active={active}");
    }

    /// Called when the popup performs an add/launch/etc. within the deferred-close
    /// grace period; cancels the pending close.
    pub fn note_popup_activity(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.deferred_close.is_some() {
            inner.deferred_close = None;
            self.cond.notify_all();
            log::debug!("popup: activity canceled deferred close");
        }
    }

    /// M4 / M5: opens a subsystem modal; automatic close is suspended.
    pub fn begin_modal_suppression(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.modal_suppression_count = inner.modal_suppression_count.saturating_add(1);
        inner.deferred_close = None;
        self.cond.notify_all();
        log::debug!(
            "popup: modal suppression begin (count={})",
            inner.modal_suppression_count
        );
    }

    /// M4 / M5: closes the subsystem modal. `focus_popup = true` returns focus to
    /// the popup; `false` (user switched to another app) closes the popup normally.
    pub fn end_modal_suppression(&self, focus_popup: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.modal_suppression_count == 0 {
            log::warn!("popup: end_modal_suppression without matching begin");
            return;
        }
        inner.modal_suppression_count -= 1;
        let count = inner.modal_suppression_count;
        log::debug!("popup: modal suppression end (count={count}, focus_popup={focus_popup})");
        if count > 0 {
            return;
        }
        let visible = inner.is_visible();
        if focus_popup {
            if visible {
                inner.deferred_close = None;
                drop(inner);
                self.refocus_popup();
            }
        } else if visible {
            drop(inner);
            self.close_popup();
        }
    }

    pub fn refocus_popup(&self) {
        let visible = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.is_visible()
        };
        if !visible {
            return;
        }
        self.backend.set_always_on_top(true);
        self.backend.focus();
        log::debug!("popup: refocused");
    }

    // ---------- worker thread ----------

    fn worker_loop(self: Arc<Self>) {
        loop {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.shutdown {
                break;
            }
            let now = Instant::now();
            let mut next_deadline: Option<Instant> = None;

            match inner.deferred_close {
                Some(DeferredClose::Polling { next_poll }) => {
                    if now >= next_poll {
                        drop(inner);
                        let down = self.backend.left_button_down();
                        let mut inner2 = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        if matches!(
                            inner2.deferred_close,
                            Some(DeferredClose::Polling { .. })
                        ) {
                            let active = inner2.is_visible()
                                && inner2.modal_suppression_count == 0
                                && !inner2.external_drag_active;
                            if !active {
                                inner2.deferred_close = None;
                            } else if down {
                                inner2.deferred_close = Some(DeferredClose::Polling {
                                    next_poll: Instant::now() + DEFERRED_POLL,
                                });
                            } else {
                                inner2.deferred_close = Some(DeferredClose::Grace {
                                    deadline: Instant::now() + GRACE_DELAY,
                                });
                                log::debug!(
                                    "popup: left button released -> grace period ({} ms)",
                                    GRACE_DELAY.as_millis()
                                );
                            }
                        }
                        self.cond.notify_all();
                        continue;
                    } else {
                        next_deadline = Some(next_poll);
                    }
                }
                Some(DeferredClose::Grace { deadline }) => {
                    if now >= deadline {
                        inner.deferred_close = None;
                        let should_close = inner.is_visible()
                            && inner.modal_suppression_count == 0
                            && !inner.external_drag_active;
                        if should_close {
                            drop(inner);
                            log::debug!("popup: grace expired -> closing");
                            self.close_popup();
                            continue;
                        }
                        self.cond.notify_all();
                    } else {
                        next_deadline = Some(deadline);
                    }
                }
                None => {}
            }

            if let Some(pending) = &inner.resize_pending {
                if now >= pending.deadline {
                    let p = inner.resize_pending.take().expect("checked");
                    let still = inner.state == PopupState::Open
                        && inner.current_folder_id.as_deref() == Some(p.folder_id.as_str());
                    if still {
                        inner.custom_size = (p.width_dip, p.height_dip);
                    }
                    drop(inner);
                    if still {
                        if let Err(e) = folders::set_popup_size(
                            &self.state,
                            &p.folder_id,
                            p.width_dip,
                            p.height_dip,
                            p.work_width,
                            p.work_height,
                        ) {
                            log::warn!("popup: persist custom size failed: {e}");
                        }
                        log::debug!(
                            "popup: persisted custom size {:.1}x{:.1} DIP for {}",
                            p.width_dip,
                            p.height_dip,
                            p.folder_id
                        );
                    }
                    self.cond.notify_all();
                    continue;
                } else {
                    next_deadline = Some(match next_deadline {
                        Some(d) => d.min(pending.deadline),
                        None => pending.deadline,
                    });
                }
            }

            match next_deadline {
                Some(deadline) => {
                    let wait = deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(1));
                    drop(self.cond.wait_timeout(inner, wait));
                }
                None => {
                    drop(self.cond.wait(inner));
                }
            }
        }
    }
}

impl PopupCoordinator for PopupManager {
    fn visible_folder(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.is_visible() {
            inner.current_folder_id.clone()
        } else {
            None
        }
    }

    fn open_popup(&self, folder_id: &str) {
        PopupManager::open_popup(self, folder_id);
    }

    fn close_popup(&self) {
        PopupManager::close_popup(self);
    }
}

fn folder_event_loop(weak: Weak<PopupManager>) {
    let receiver = match weak.upgrade() {
        Some(manager) => manager.state.events.subscribe(),
        None => return,
    };
    let mut rx = receiver;
    loop {
        match rx.blocking_recv() {
            Ok(DomainEvent::FolderDeleted { folder_id }) => {
                if let Some(manager) = weak.upgrade() {
                    if manager.visible_folder().as_deref() == Some(folder_id.as_str()) {
                        log::debug!("popup: current folder {folder_id} deleted -> closing");
                        manager.close_popup();
                    }
                }
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                if let Some(manager) = weak.upgrade() {
                    if let Some(current) = manager.visible_folder() {
                        if folders::folder_entry(&manager.state, &current).is_none() {
                            log::debug!("popup: current folder {current} missing after lag -> closing");
                            manager.close_popup();
                        }
                    }
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
}

unsafe extern "system" fn popup_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    _refdata: usize,
) -> LRESULT {
    if msg == WM_SYSCOMMAND && ((wparam.0 as u32) & 0xFFF0) == SC_MINIMIZE {
        log::debug!("popup: swallowed SC_MINIMIZE");
        return LRESULT(0);
    }
    // SAFETY: forwards to the original window procedure.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folders;
    use crate::core::test_support::temp_state;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakeBackend {
        ops: Mutex<Vec<String>>,
        emitted: Mutex<Vec<(String, Value)>>,
        work: Mutex<Option<WorkArea>>,
        metrics: Mutex<Option<WindowMetrics>>,
        left_down: AtomicBool,
    }

    impl FakeBackend {
        fn new(scale: f64) -> Arc<Self> {
            Arc::new(Self {
                ops: Mutex::new(Vec::new()),
                emitted: Mutex::new(Vec::new()),
                work: Mutex::new(Some(WorkArea {
                    left: 0,
                    top: 0,
                    width_px: (1920.0 * scale) as u32,
                    height_px: (1040.0 * scale) as u32,
                    scale,
                })),
                metrics: Mutex::new(Some(WindowMetrics {
                    x: 0,
                    y: 0,
                    width: 400,
                    height: 340,
                })),
                left_down: AtomicBool::new(false),
            })
        }
        fn ops(&self) -> Vec<String> {
            self.ops.lock().unwrap().clone()
        }
        fn clear_ops(&self) {
            self.ops.lock().unwrap().clear();
        }
        fn emitted_names(&self) -> Vec<(String, Value)> {
            self.emitted.lock().unwrap().clone()
        }
        fn metrics(&self) -> Option<WindowMetrics> {
            *self.metrics.lock().unwrap()
        }
        fn set_left_down(&self, down: bool) {
            self.left_down.store(down, Ordering::SeqCst);
        }
    }

    impl PopupBackend for FakeBackend {
        fn set_size(&self, width_px: u32, height_px: u32) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("size:{width_px}x{height_px}"));
            if let Some(m) = self.metrics.lock().unwrap().as_mut() {
                m.width = width_px;
                m.height = height_px;
            }
        }
        fn set_position(&self, x: i32, y: i32) {
            self.ops.lock().unwrap().push(format!("pos:{x},{y}"));
            if let Some(m) = self.metrics.lock().unwrap().as_mut() {
                m.x = x;
                m.y = y;
            }
        }
        fn set_always_on_top(&self, on: bool) {
            self.ops.lock().unwrap().push(format!("topmost:{on}"));
        }
        fn show(&self) {
            self.ops.lock().unwrap().push("show".to_string());
        }
        fn hide(&self) {
            self.ops.lock().unwrap().push("hide".to_string());
        }
        fn focus(&self) {
            self.ops.lock().unwrap().push("focus".to_string());
        }
        fn work_area_current_monitor(&self) -> Option<WorkArea> {
            *self.work.lock().unwrap()
        }
        fn work_area_primary(&self) -> Option<WorkArea> {
            *self.work.lock().unwrap()
        }
        fn metrics(&self) -> Option<WindowMetrics> {
            *self.metrics.lock().unwrap()
        }
        fn left_button_down(&self) -> bool {
            self.left_down.load(Ordering::SeqCst)
        }
        fn emit(&self, event: &str, payload: Value) {
            self.emitted
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    fn setup() -> (tempfile::TempDir, Arc<AppState>, Arc<FakeBackend>, Arc<PopupManager>, String) {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        folders::rename_folder(&state, &folder.id, "开发工具").unwrap();
        let backend = FakeBackend::new(1.0);
        let backend_dyn: Arc<dyn PopupBackend> = backend.clone();
        let manager = PopupManager::new(state.clone(), backend_dyn);
        manager.on_page_loaded();
        (dir, state, backend, manager, folder.id)
    }

    #[test]
    fn opens_centered_when_no_anchor_and_emits_events() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_id.as_str()));
        let ops = backend.ops();
        assert!(ops.contains(&"size:400x340".to_string()), "ops={ops:?}");
        // Centered in 1920x1040 work area.
        assert!(ops.contains(&"pos:760,350".to_string()), "ops={ops:?}");
        assert!(ops.contains(&"topmost:true".to_string()));
        assert!(ops.contains(&"show".to_string()));
        assert!(ops.contains(&"focus".to_string()));
        let events = backend.emitted_names();
        assert!(events.iter().any(|(n, p)| n == "popup:open" && p["folderId"] == folder_id));
        assert!(events
            .iter()
            .any(|(n, p)| n == "popup:state" && p["maximized"] == false));
        manager.shutdown();
    }

    #[test]
    fn same_folder_toggles_closed_and_switching_stays_visible() {
        let (_dir, state, backend, manager, folder_a) = setup();
        let folder_b = folders::create_folder(&state).unwrap();
        manager.open_popup(&folder_a);
        backend.clear_ops();
        // Opening another folder switches in place (no hide/show cycle).
        manager.open_popup(&folder_b.id);
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_b.id.as_str()));
        let ops = backend.ops();
        assert!(!ops.contains(&"hide".to_string()));
        assert!(!ops.contains(&"show".to_string()));
        assert!(ops.contains(&"size:400x340".to_string()));
        assert!(ops.iter().any(|o| o.starts_with("pos:")));
        let events = backend.emitted_names();
        assert!(events.iter().any(|(n, p)| n == "popup:open" && p["folderId"] == folder_b.id));
        // Opening the currently shown folder toggles it closed.
        backend.clear_ops();
        manager.open_popup(&folder_b.id);
        assert_eq!(manager.visible_folder(), None);
        assert_eq!(manager.state(), PopupState::Hidden);
        let ops = backend.ops();
        assert!(ops.contains(&"topmost:false".to_string()));
        assert!(ops.contains(&"hide".to_string()));
        manager.shutdown();
    }

    #[test]
    fn page_not_loaded_queues_open_until_ready() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new(1.0);
        let backend_dyn: Arc<dyn PopupBackend> = backend.clone();
        let manager = PopupManager::new(state, backend_dyn);
        manager.open_popup(&folder.id);
        assert_eq!(manager.visible_folder(), None);
        assert!(backend.ops().is_empty());
        manager.on_page_loaded();
        assert_eq!(manager.visible_folder().as_deref(), Some(folder.id.as_str()));
        assert!(backend.ops().contains(&"show".to_string()));
        manager.shutdown();
    }

    #[test]
    fn maximize_fills_work_area_and_restores_custom_rect() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        let before = backend.metrics().unwrap();
        backend.clear_ops();
        let res = manager.toggle_maximize();
        assert!(res.maximized);
        let ops = backend.ops();
        assert!(ops.contains(&"pos:0,0".to_string()), "ops={ops:?}");
        assert!(ops.contains(&"size:1920x1040".to_string()), "ops={ops:?}");
        assert!(backend
            .emitted_names()
            .iter()
            .any(|(n, p)| n == "popup:state" && p["maximized"] == true));
        // Resize events while maximized are ignored (no size persistence).
        manager.on_window_resized(1200, 800);
        backend.clear_ops();
        let res = manager.toggle_maximize();
        assert!(!res.maximized);
        let after = backend.metrics().unwrap();
        assert_eq!((after.x, after.y, after.width, after.height), (before.x, before.y, before.width, before.height));
        assert!(backend
            .emitted_names()
            .iter()
            .any(|(n, p)| n == "popup:state" && p["maximized"] == false));
        manager.shutdown();
    }

    #[test]
    fn focus_loss_without_button_closes_immediately() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        backend.clear_ops();
        backend.set_left_down(false);
        manager.on_focus_changed(false);
        assert_eq!(manager.visible_folder(), None);
        assert_eq!(manager.state(), PopupState::Hidden);
        let ops = backend.ops();
        assert!(ops.contains(&"hide".to_string()));
        assert!(ops.contains(&"topmost:false".to_string()));
        manager.shutdown();
    }

    #[test]
    fn focus_loss_with_button_defers_until_release_plus_grace() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        backend.set_left_down(true);
        manager.on_focus_changed(false);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            manager.visible_folder().as_deref(),
            Some(folder_id.as_str()),
            "must stay open while left button is held"
        );
        backend.set_left_down(false);
        // Grace period (~140ms after release) keeps it open briefly, then closes.
        std::thread::sleep(Duration::from_millis(60));
        assert!(manager.visible_folder().is_some(), "grace period should still be running");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(manager.visible_folder(), None);
        manager.shutdown();
    }

    #[test]
    fn external_drag_cancels_deferred_close_and_waits_for_next_focus_loss() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        backend.set_left_down(true);
        manager.on_focus_changed(false);
        std::thread::sleep(Duration::from_millis(60));
        // Drag enters the popup: cancels deferred close, keeps popup open.
        manager.on_external_drag(true);
        backend.set_left_down(false);
        std::thread::sleep(Duration::from_millis(280));
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_id.as_str()));
        manager.on_external_drag(false);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            manager.visible_folder().as_deref(),
            Some(folder_id.as_str()),
            "active:false must not close because of the earlier focus loss"
        );
        // The next focus loss closes normally.
        manager.on_focus_changed(false);
        assert_eq!(manager.visible_folder(), None);
        manager.shutdown();
    }

    #[test]
    fn activity_during_grace_cancels_close() {
        let (_dir, state, backend, manager, folder_a) = setup();
        let folder_b = folders::create_folder(&state).unwrap();
        manager.open_popup(&folder_a);
        backend.set_left_down(true);
        manager.on_focus_changed(false);
        std::thread::sleep(Duration::from_millis(60));
        backend.set_left_down(false);
        std::thread::sleep(Duration::from_millis(60)); // now in grace period
        manager.open_popup(&folder_b.id); // cancels deferred close and switches
        std::thread::sleep(Duration::from_millis(280));
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_b.id.as_str()));
        manager.shutdown();
    }

    #[test]
    fn modal_suppression_blocks_focus_loss_and_end_resumes_or_closes() {
        let (_dir, _state, backend, manager, folder_id) = setup();
        // Case 1: user switches away -> end(false) closes the popup.
        manager.open_popup(&folder_id);
        manager.begin_modal_suppression();
        manager.on_focus_changed(false);
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_id.as_str()));
        manager.end_modal_suppression(false);
        assert_eq!(manager.visible_folder(), None);

        // Case 2: picker cancelled -> end(true) refocuses and keeps it open.
        manager.open_popup(&folder_id);
        manager.begin_modal_suppression();
        backend.clear_ops();
        manager.on_focus_changed(false);
        manager.end_modal_suppression(true);
        assert_eq!(manager.visible_folder().as_deref(), Some(folder_id.as_str()));
        assert_eq!(manager.modal_suppression_count(), 0);
        assert!(backend.ops().contains(&"focus".to_string()));
        manager.shutdown();
    }

    #[test]
    fn resize_debounced_size_is_persisted_and_restored_after_maximize() {
        let (_dir, state, backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        // User drags the edge to 600x500 px at scale 1.0.
        manager.on_window_resized(600, 500);
        // The real window metrics reflect the resize (fake backend needs the same).
        if let Some(m) = backend.metrics.lock().unwrap().as_mut() {
            m.width = 600;
            m.height = 500;
        }
        std::thread::sleep(Duration::from_millis(450));
        let stored = folders::folder_entry(&state, &folder_id).unwrap();
        assert_eq!(
            (stored.meta.popup.width, stored.meta.popup.height),
            (600.0, 500.0),
            "size should be persisted after the debounce"
        );
        // Maximize then restore -> returns to 600x500 even if resized while maximized.
        manager.toggle_maximize();
        manager.on_window_resized(1920, 1040);
        std::thread::sleep(Duration::from_millis(320));
        assert_eq!(
            folders::folder_entry(&state, &folder_id).unwrap().meta.popup.width,
            600.0
        );
        manager.toggle_maximize();
        let m = backend.metrics().unwrap();
        assert_eq!((m.width, m.height), (600, 500));
        // Close -> reopen uses the persisted custom size (fresh open recomputes position).
        manager.close_popup();
        backend.clear_ops();
        manager.open_popup(&folder_id);
        assert!(backend.ops().contains(&"size:600x500".to_string()));
        manager.shutdown();
    }

    #[test]
    fn deleting_current_folder_closes_popup() {
        let (_dir, state, _backend, manager, folder_id) = setup();
        manager.open_popup(&folder_id);
        folders::delete_folder(&state, &folder_id).unwrap();
        let mut closed = false;
        for _ in 0..50 {
            if manager.visible_folder().is_none() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(closed, "folder deletion event should close the popup");
        manager.shutdown();
    }
}
