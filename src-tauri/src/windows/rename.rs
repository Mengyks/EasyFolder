//! M4 rename window manager (docs/07 §6).
//!
//! Reuses the pre-created hidden `rename` Tauri window: positions it against the
//! tile, highlights the tile, and guarantees the highlight is cleared on every
//! close path (save success, cancel/Esc/close, focus loss, folder deletion).

use crate::core::events::DomainEvent;
use crate::state::AppState;
use crate::windows::labels;
use crate::windows::popup_geometry::WorkArea;
use crate::windows::transient_geometry::{
    compute_rename_box, rect_anchor, work_area_from_monitor, WindowBox,
};
use crate::windows::{apply_tool_window_styles, RENAME_SIZE};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::thread;
use tauri::{Emitter, Manager, Monitor, WebviewWindow};
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

pub const RENAME_EVENT_OPEN: &str = "rename:open";

/// Backend abstraction so the manager can be unit-tested with a fake window.
pub trait RenameBackend: Send + Sync {
    fn primary_work_area(&self) -> Option<WorkArea>;
    fn monitor_work_area(&self, monitor_id: &str) -> Option<WorkArea>;
    /// Sizes/positions the rename window, makes it topmost, shows and focuses it.
    fn present(&self, placement: &WindowBox);
    /// Hides the window and drops topmost.
    fn hide(&self);
    fn emit(&self, event: &str, payload: Value);
}

fn monitor_to_work(monitor: &Monitor) -> WorkArea {
    let wa = monitor.work_area();
    let scale = monitor.scale_factor();
    WorkArea {
        left: wa.position.x,
        top: wa.position.y,
        width_px: wa.size.width,
        height_px: wa.size.height,
        scale: if scale > 0.0 { scale } else { 1.0 },
    }
}

struct TauriRenameBackend {
    window: WebviewWindow,
    state: Arc<AppState>,
}

impl TauriRenameBackend {
    /// Tauri re-applies window styles on show/focus/always-on-top; keep WS_EX_TOOLWINDOW.
    fn fix_tool_styles(&self) {
        if let Ok(hwnd) = self.window.hwnd() {
            if let Err(e) = apply_tool_window_styles(hwnd) {
                log::debug!("rename: reapply tool styles failed: {e}");
            }
        }
    }
}

impl RenameBackend for TauriRenameBackend {
    fn primary_work_area(&self) -> Option<WorkArea> {
        if let Some(desktop) = self.state.desktop_service() {
            let primary = desktop.primary_monitor_id();
            if let Some(wa) = desktop.monitor_work_area(&primary) {
                return Some(work_area_from_monitor(&wa));
            }
        }
        if let Ok(Some(m)) = self.window.primary_monitor() {
            return Some(monitor_to_work(&m));
        }
        if let Ok(Some(m)) = self.window.current_monitor() {
            return Some(monitor_to_work(&m));
        }
        Some(WorkArea {
            left: 0,
            top: 0,
            width_px: 1920,
            height_px: 1080,
            scale: 1.0,
        })
    }

    fn monitor_work_area(&self, monitor_id: &str) -> Option<WorkArea> {
        let desktop = self.state.desktop_service()?;
        desktop
            .monitor_work_area(monitor_id)
            .map(|wa| work_area_from_monitor(&wa))
    }

    fn present(&self, placement: &WindowBox) {
        if let Err(e) = self
            .window
            .set_size(tauri::PhysicalSize::new(placement.width_px, placement.height_px))
        {
            log::warn!("rename: set_size failed: {e}");
        }
        if let Err(e) = self.window.set_position(tauri::PhysicalPosition::new(
            placement.x, placement.y,
        )) {
            log::warn!("rename: set_position failed: {e}");
        }
        if let Err(e) = self.window.set_always_on_top(true) {
            log::warn!("rename: set_always_on_top failed: {e}");
        }
        self.fix_tool_styles();
        if let Err(e) = self.window.show() {
            log::warn!("rename: show failed: {e}");
        }
        self.fix_tool_styles();
        if let Ok(hwnd) = self.window.hwnd() {
            // SAFETY: hwnd belongs to our rename window.
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        if let Err(e) = self.window.set_focus() {
            log::warn!("rename: set_focus failed: {e}");
        }
        self.fix_tool_styles();
        log::debug!(
            "rename: present at ({},{}) {}x{}",
            placement.x,
            placement.y,
            placement.width_px,
            placement.height_px
        );
    }

    fn hide(&self) {
        if let Err(e) = self.window.set_always_on_top(false) {
            log::warn!("rename: cancel always_on_top failed: {e}");
        }
        if let Err(e) = self.window.hide() {
            log::warn!("rename: hide failed: {e}");
        }
        self.fix_tool_styles();
    }

    fn emit(&self, event: &str, payload: Value) {
        let _ = self
            .window
            .app_handle()
            .emit_to(labels::RENAME, event, payload);
    }
}

struct RenameSession {
    folder_id: String,
    current_name: String,
    placement: WindowBox,
    shown: bool,
}

struct RenameInner {
    current: Option<RenameSession>,
    page_loaded: bool,
}

pub struct RenameManager {
    state: Arc<AppState>,
    backend: Arc<dyn RenameBackend>,
    inner: Mutex<RenameInner>,
}

impl RenameManager {
    /// Builds the manager around any backend (production: Tauri window; tests: fake).
    pub fn new(state: Arc<AppState>, backend: Arc<dyn RenameBackend>, page_loaded: bool) -> Arc<Self> {
        Arc::new(Self {
            state,
            backend,
            inner: Mutex::new(RenameInner {
                current: None,
                page_loaded,
            }),
        })
    }

    /// Production startup: wires the Tauri rename window and folder-deletion listener.
    pub fn start(state: Arc<AppState>, window: WebviewWindow) -> Arc<Self> {
        let backend: Arc<dyn RenameBackend> = Arc::new(TauriRenameBackend {
            window,
            state: Arc::clone(&state),
        });
        let page_loaded = state.is_rename_page_loaded();
        let manager = Self::new(Arc::clone(&state), backend, page_loaded);
        manager.spawn_folder_event_loop();
        manager
    }

    fn spawn_folder_event_loop(self: &Arc<Self>) {
        let mut receiver = self.state.events.subscribe();
        let weak = Arc::downgrade(self);
        if let Err(e) = thread::Builder::new()
            .name("ef-rename-events".to_string())
            .spawn(move || loop {
                match receiver.blocking_recv() {
                    Ok(DomainEvent::FolderDeleted { folder_id }) => {
                        if let Some(manager) = weak.upgrade() {
                            manager.close_if_folder(&folder_id, "folder deleted");
                        } else {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        log::warn!("rename: event bus lagged, skipped {n} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            })
        {
            log::error!("rename: failed to spawn event thread: {e}");
        }
    }

    fn placement_for(&self, folder_id: &str) -> Option<WindowBox> {
        match crate::windows::toast::tile_anchor_rect(&self.state, folder_id) {
            Some(rect) => {
                let work = self
                    .backend
                    .monitor_work_area(&rect.monitor_id)
                    .or_else(|| self.backend.primary_work_area())?;
                Some(compute_rename_box(Some(rect_anchor(&rect)), RENAME_SIZE, &work))
            }
            None => {
                let work = self.backend.primary_work_area()?;
                Some(compute_rename_box(None, RENAME_SIZE, &work))
            }
        }
    }

    fn emit_open(&self, folder_id: &str, current_name: &str) {
        self.backend.emit(
            RENAME_EVENT_OPEN,
            json!({ "folderId": folder_id, "currentName": current_name }),
        );
    }

    /// Opens the rename window for `folder_id` (switches in place when already open).
    pub fn open(&self, folder_id: &str) {
        if self.state.is_shutting_down() {
            return;
        }
        let Some(folder) = crate::core::folders::folder_entry(&self.state, folder_id) else {
            log::debug!("rename: folder {folder_id} no longer exists");
            return;
        };
        let Some(placement) = self.placement_for(folder_id) else {
            log::warn!("rename: no work area available for {folder_id}");
            return;
        };

        let (old_folder, page_loaded) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let old_folder = inner
                .current
                .as_ref()
                .map(|s| s.folder_id.clone())
                .filter(|id| id != folder_id);
            let page_loaded = inner.page_loaded;
            inner.current = Some(RenameSession {
                folder_id: folder_id.to_string(),
                current_name: folder.name.clone(),
                placement,
                shown: page_loaded,
            });
            (old_folder, page_loaded)
        };

        if let Some(old) = old_folder {
            if let Some(desktop) = self.state.desktop_service() {
                desktop.set_tile_highlight(&old, false);
            }
        }
        if let Some(desktop) = self.state.desktop_service() {
            desktop.set_tile_highlight(folder_id, true);
        }

        if page_loaded {
            self.backend.present(&placement);
            self.emit_open(folder_id, &folder.name);
            log::debug!("rename: opened for folder {folder_id}");
        } else {
            log::debug!("rename: WebView not ready; queued open for {folder_id}");
        }
    }

    /// Called once the rename WebView finished loading.
    pub fn on_page_loaded(&self) {
        let pending = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.page_loaded = true;
            if let Some(session) = inner.current.as_mut() {
                if !session.shown {
                    session.shown = true;
                    Some((
                        session.folder_id.clone(),
                        session.current_name.clone(),
                        session.placement,
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((folder_id, name, placement)) = pending {
            self.backend.present(&placement);
            self.emit_open(&folder_id, &name);
            log::debug!("rename: flushed queued open for {folder_id}");
        }
    }

    /// Unified close path: hides the window and clears the tile highlight.
    pub fn close(&self, reason: &str) {
        let session = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.current.take()
        };
        let Some(session) = session else {
            return;
        };
        self.backend.hide();
        if let Some(desktop) = self.state.desktop_service() {
            desktop.set_tile_highlight(&session.folder_id, false);
        }
        log::debug!("rename: closed {} ({reason})", session.folder_id);
    }

    pub fn close_if_folder(&self, folder_id: &str, reason: &str) {
        let matches = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .current
                .as_ref()
                .map(|s| s.folder_id == folder_id)
                .unwrap_or(false)
        };
        if matches {
            self.close(reason);
        }
    }

    /// Quit path.
    pub fn on_shutdown(&self) {
        self.close("shutdown");
    }

    #[cfg(test)]
    pub fn current_folder_id(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.current.as_ref().map(|s| s.folder_id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folders;
    use crate::core::test_support::temp_state;
    use std::sync::Mutex;

    struct FakeBackend {
        work: WorkArea,
        presented: Mutex<Vec<WindowBox>>,
        hidden: Mutex<usize>,
        emitted: Mutex<Vec<(String, Value)>>,
    }

    impl FakeBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                work: WorkArea {
                    left: 0,
                    top: 0,
                    width_px: 1920,
                    height_px: 1040,
                    scale: 1.0,
                },
                presented: Mutex::new(Vec::new()),
                hidden: Mutex::new(0),
                emitted: Mutex::new(Vec::new()),
            })
        }
        fn presented(&self) -> Vec<WindowBox> {
            self.presented.lock().unwrap().clone()
        }
        fn hidden_count(&self) -> usize {
            *self.hidden.lock().unwrap()
        }
        fn emitted(&self) -> Vec<(String, Value)> {
            self.emitted.lock().unwrap().clone()
        }
    }

    impl RenameBackend for FakeBackend {
        fn primary_work_area(&self) -> Option<WorkArea> {
            Some(self.work)
        }
        fn monitor_work_area(&self, _monitor_id: &str) -> Option<WorkArea> {
            Some(self.work)
        }
        fn present(&self, placement: &WindowBox) {
            self.presented.lock().unwrap().push(*placement);
        }
        fn hide(&self) {
            *self.hidden.lock().unwrap() += 1;
        }
        fn emit(&self, event: &str, payload: Value) {
            self.emitted
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    #[test]
    fn open_presents_below_tile_and_emits_current_name() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new();
        let manager = RenameManager::new(state.clone(), backend.clone(), true);
        manager.open(&folder.id);

        let presented = backend.presented();
        assert_eq!(presented.len(), 1);
        // No desktop anchor yet (phase 2 provides the real icon rect): centered in work area.
        assert_eq!(presented[0].y, 440);
        assert_eq!(presented[0].x, 790);
        assert_eq!((presented[0].width_px, presented[0].height_px), (340, 160));
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, RENAME_EVENT_OPEN);
        assert_eq!(emitted[0].1["folderId"], folder.id);
        assert_eq!(emitted[0].1["currentName"], folder.name);
        assert_eq!(manager.current_folder_id().as_deref(), Some(folder.id.as_str()));
    }

    #[test]
    fn switching_target_reuses_single_window_and_emits_new_target() {
        let (_dir, state) = temp_state();
        let f1 = folders::create_folder(&state).unwrap();
        let f2 = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new();
        let manager = RenameManager::new(state.clone(), backend.clone(), true);
        manager.open(&f1.id);
        manager.open(&f2.id);
        assert_eq!(backend.presented().len(), 2);
        assert_eq!(backend.hidden_count(), 0);
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 2);
        assert_eq!(emitted[1].1["folderId"], f2.id);
        assert_eq!(emitted[1].1["currentName"], "新建文件夹 (2)");
        assert_eq!(manager.current_folder_id().as_deref(), Some(f2.id.as_str()));
    }

    #[test]
    fn open_queues_until_page_loaded() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new();
        let manager = RenameManager::new(state.clone(), backend.clone(), false);
        manager.open(&folder.id);
        assert!(backend.presented().is_empty());
        assert!(backend.emitted().is_empty());

        manager.on_page_loaded();
        assert_eq!(backend.presented().len(), 1);
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, RENAME_EVENT_OPEN);
        assert_eq!(emitted[0].1["folderId"], folder.id);
    }

    #[test]
    fn close_clears_state_hides_window_and_is_idempotent() {
        let (_dir, state) = temp_state();
        let f1 = folders::create_folder(&state).unwrap();
        let f2 = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new();
        let manager = RenameManager::new(state.clone(), backend.clone(), true);
        manager.open(&f1.id);

        // Closing another folder leaves the session intact.
        manager.close_if_folder(&f2.id, "test");
        assert!(manager.current_folder_id().is_some());
        assert_eq!(backend.hidden_count(), 0);

        manager.close_if_folder(&f1.id, "saved");
        assert!(manager.current_folder_id().is_none());
        assert_eq!(backend.hidden_count(), 1);

        // Second close / close_if_folder is a no-op and does not hide again.
        manager.close("again");
        manager.close_if_folder(&f1.id, "again");
        assert_eq!(backend.hidden_count(), 1);

        // Missing folder open is ignored.
        manager.open("missing-folder");
        assert!(manager.current_folder_id().is_none());
    }

    #[test]
    fn folder_delete_events_close_matching_session() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let backend = FakeBackend::new();
        let manager = RenameManager::new(state.clone(), backend.clone(), true);
        manager.spawn_folder_event_loop();
        manager.open(&folder.id);
        assert!(manager.current_folder_id().is_some());

        folders::delete_folder(&state, &folder.id).unwrap();
        for _ in 0..100 {
            if manager.current_folder_id().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(manager.current_folder_id().is_none());
        assert_eq!(backend.hidden_count(), 1);
    }
}
