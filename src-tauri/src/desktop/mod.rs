//! Desktop native overlay layer (docs/05-desktop-tile-layer.md).
//!
//! Phase 2: desktop-icon-level overlay driven by the real Explorer desktop
//! layout (`desktop/shell.rs` via the COM STA pool): real icon positions/size
//! from `IFolderView2`, temporary hiding of EasyFolder real icons with restore
//! on hide/exit/crash recovery, and drag write-back (`SelectAndPositionItems`
//! + `SaveViewState`).

pub mod drop;
pub mod layout;
pub mod monitor;
pub mod render;
pub mod restore_state;
pub mod shell;
pub mod surface;
pub mod ui;
pub mod zorder;

use crate::core::events::DomainEvent;
use crate::core::model::{MonitorWorkArea, Rect};
use crate::state::AppState;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const WM_APP: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP;
/// Posted by the event bridge / other threads: re-read registry & repaint.
pub const WM_APP_REFRESH: u32 = WM_APP + 10;
/// Posted by the foreground WinEvent hook: debounce & check Z-order.
pub const WM_APP_ZORDER: u32 = WM_APP + 11;
/// Posted on quit: hide all tile overlays immediately.
pub const WM_APP_SHUTDOWN: u32 = WM_APP + 12;
/// Posted by an async drag-writeback job when its result is queued.
pub const WM_APP_DROP_DONE: u32 = WM_APP + 13;

/// Controller window handle (read by event-bridge / WinEvent / service threads).
pub static CONTROLLER_HWND: AtomicIsize = AtomicIsize::new(0);

/// Snapshot of one real desktop icon currently hidden by the overlay, used by the
/// quit path to restore attributes + positions synchronously (docs/02 §4.5).
#[derive(Debug, Clone, PartialEq)]
pub struct HiddenSnapshot {
    pub folder_id: String,
    pub path: String,
    /// Attributes with `HIDDEN|SYSTEM` already cleared.
    pub restore_attrs: Option<u32>,
    /// Last known icon top-left (virtual-screen physical px).
    pub saved_pos: Option<(i32, i32)>,
}

/// Shared, lock-protected view of monitors & display geometry for M1/M3/M4.
#[derive(Default)]
pub struct Registry {
    pub monitors: Vec<monitor::MonitorInfo>,
    pub primary_monitor_id: String,
    pub display_tiles: HashMap<String, Rect>,
    pub highlights: HashSet<String>,
    pub pulse_request: Option<String>,
    /// Real desktop icons currently hidden by the overlay (maintained by ui.rs).
    pub hidden_icons: Vec<HiddenSnapshot>,
}

/// Public Desktop handle. Owns the shared registry and talks to the desktop
/// thread through posted messages.
pub struct DesktopService {
    state: Arc<AppState>,
    registry: Arc<RwLock<Registry>>,
}

/// Runs a job on the COM STA pool (inline when already on a worker or when the
/// pool has no workers, to avoid self-deadlock).
pub fn run_on_sta<R: Send + 'static>(
    state: &AppState,
    job: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    if crate::util::com::in_sta_worker() || state.com.worker_count() == 0 {
        Some(job())
    } else {
        state.com.execute(job)
    }
}

impl DesktopService {
    /// Starts the desktop overlay thread + event bridge.
    pub fn start(state: Arc<AppState>) -> Arc<Self> {
        let _ = monitor::ensure_dpi_awareness();

        let monitors = monitor::enumerate_monitors();
        let primary_monitor_id = monitor::primary_monitor(&monitors)
            .map(|m| m.monitor_id.clone())
            .unwrap_or_else(|| "primary".to_string());

        let registry = Arc::new(RwLock::new(Registry {
            monitors,
            primary_monitor_id,
            display_tiles: HashMap::new(),
            highlights: HashSet::new(),
            pulse_request: None,
            hidden_icons: Vec::new(),
        }));

        let service = Arc::new(Self {
            state: Arc::clone(&state),
            registry: Arc::clone(&registry),
        });

        // Event bridge: wake the desktop thread after committed domain changes.
        let mut receiver = state.events.subscribe();
        let bridge = thread::Builder::new()
            .name("ef-tile-events".to_string())
            .spawn(move || loop {
                match receiver.blocking_recv() {
                    Ok(event) => match event {
                        DomainEvent::ToastRequested { .. }
                        | DomainEvent::PopupSwitchRequested { .. } => {}
                        _ => post_to_controller(WM_APP_REFRESH),
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        post_to_controller(WM_APP_REFRESH)
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            });
        if let Err(e) = bridge {
            log::error!("failed to spawn desktop event bridge: {e}");
        }

        let state_for_thread = Arc::clone(&state);
        let registry_for_thread = Arc::clone(&registry);
        let desktop = thread::Builder::new()
            .name("ef-desktop-tiles".to_string())
            .spawn(move || ui::desktop_thread_main(state_for_thread, registry_for_thread));
        if let Err(e) = desktop {
            log::error!("failed to spawn desktop tile thread: {e}");
        }

        service
    }

    pub fn primary_monitor_id(&self) -> String {
        self.registry
            .read()
            .map(|r| r.primary_monitor_id.clone())
            .unwrap_or_else(|_| "primary".to_string())
    }

    pub fn monitor_work_area(&self, monitor_id: &str) -> Option<MonitorWorkArea> {
        let r = self.registry.read().ok()?;
        monitor::monitor_by_id(&r.monitors, monitor_id).map(|m| m.work_area.clone())
    }

    pub fn monitor_at_point(&self, physical_x: i32, physical_y: i32) -> Option<String> {
        let r = self.registry.read().ok()?;
        monitor::monitor_at_point(&r.monitors, physical_x, physical_y)
            .map(|m| m.monitor_id.clone())
    }

    /// Anchor rect of an overlay icon (DIP, relative to its monitor work area) for M3/M4.
    pub fn tile_rect(&self, folder_id: &str) -> Option<Rect> {
        self.registry
            .read()
            .ok()?
            .display_tiles
            .get(folder_id)
            .cloned()
    }

    /// M4 rename highlight: persistent outline until cleared.
    pub fn set_tile_highlight(&self, folder_id: &str, on: bool) {
        if let Ok(mut r) = self.registry.write() {
            if on {
                r.highlights.insert(folder_id.to_string());
            } else {
                r.highlights.remove(folder_id);
            }
        }
        post_to_controller(WM_APP_REFRESH);
    }

    /// Brief 0.6 s accent pulse (new folder / first-run default folder).
    pub fn pulse_tile(&self, folder_id: &str) {
        if let Ok(mut r) = self.registry.write() {
            r.pulse_request = Some(folder_id.to_string());
        }
        post_to_controller(WM_APP_REFRESH);
    }

    /// Requests a full refresh/repaint on the desktop thread.
    pub fn request_refresh(&self) {
        post_to_controller(WM_APP_REFRESH);
    }

    /// Synchronously restores every real desktop icon hidden by the overlay
    /// (attributes + saved positions) and verifies the result. Safe to call from
    /// the quit path.
    ///
    /// Failed targets are re-hidden by `restore_and_reposition`
    /// (`RestorePolicy::RehideOnFailure`) so the next start's crash recovery can
    /// place them from `desktopFallback`; they stay in the hidden registry so a
    /// later safety-net call (e.g. `RunEvent::Exit`) can retry.
    pub fn restore_real_icons(&self) {
        let hidden = match self.registry.read() {
            Ok(r) => r.hidden_icons.clone(),
            Err(_) => return,
        };
        if hidden.is_empty() {
            return;
        }
        let desktop_path = self.state.desktop_dir.to_string_lossy().into_owned();
        let mut id_by_path: HashMap<String, (String, String)> = HashMap::new();
        let targets: Vec<shell::RestoreTarget> = hidden
            .iter()
            .map(|h| {
                id_by_path.insert(h.path.clone(), (h.folder_id.clone(), h.path.clone()));
                shell::RestoreTarget {
                    path: h.path.clone(),
                    restore_attrs: h.restore_attrs,
                    saved_pos: h.saved_pos,
                }
            })
            .collect();
        let count = targets.len();
        let started = std::time::Instant::now();
        match run_on_sta(&self.state, move || {
            shell::restore_and_reposition(&desktop_path, targets, shell::RestorePolicy::RehideOnFailure)
        }) {
            Some(outcome) => {
                log::info!(
                    "desktop: exit restore of {count} real icon(s) took {}ms",
                    started.elapsed().as_millis()
                );
                outcome.log_summary("exit restore");
                let mut markers = restore_state::load(&self.state.data_dir);
                let before = markers.clone();
                restore_state::apply_outcome(&mut markers, &id_by_path, &outcome);
                if markers != before {
                    if let Err(e) = restore_state::save(&self.state.data_dir, &markers) {
                        log::warn!("desktop: {e}");
                    }
                }
                // Keep only entries that are still hidden on disk (failed and
                // re-hidden, or never made visible). Verified restores are gone.
                let still_hidden: HashSet<String> = outcome
                    .items
                    .iter()
                    .filter(|it| !it.ok() && (it.rehidden || !it.attrs_restored))
                    .filter_map(|it| id_by_path.get(&it.path).map(|(id, _)| id.clone()))
                    .collect();
                if let Ok(mut r) = self.registry.write() {
                    r.hidden_icons
                        .retain(|h| still_hidden.contains(&h.folder_id));
                }
            }
            None => {
                log::error!("desktop: STA pool unavailable for real-icon restore");
                // Leave the hidden registry intact so a later call can retry.
            }
        }
    }

    /// Quit path: restores real desktop icons & positions synchronously, then
    /// hides all overlay windows without persisting any setting.
    pub fn shutdown(&self) {
        self.restore_real_icons();
        post_to_controller(WM_APP_SHUTDOWN);
    }

    /// Convenience for M3: register the popup coordinator used by tile clicks.
    pub fn set_popup_coordinator(&self, coordinator: Arc<dyn crate::state::PopupCoordinator>) {
        self.state.set_popup_coordinator(coordinator);
    }
}

/// Posts a message to the desktop controller window (no-op before it exists).
pub fn post_to_controller(msg: u32) {
    let raw = CONTROLLER_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    // SAFETY: posts to our own controller window; safe from any thread.
    unsafe {
        let _ = PostMessageW(
            Some(HWND(raw as *mut std::ffi::c_void)),
            msg,
            WPARAM(0),
            LPARAM(0),
        );
    }
}
