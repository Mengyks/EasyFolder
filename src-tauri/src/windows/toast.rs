//! M4 desktop toast service (docs/07 §8, v0.2 — no app-level undo).
//!
//! Single-instance toast window shown without stealing focus. Subscribes to
//! `DomainEvent::ToastRequested` (tile drop results, errors) and owns the backend
//! expiry timer so the toast disappears even if the WebView timer is throttled.

use crate::copy;
use crate::core::events::DomainEvent;
use crate::core::folders;
use crate::core::model::{Rect, ToastLayout, ToastPayload, ToastTone};
use crate::state::AppState;
use crate::windows::labels;
use crate::windows::popup_geometry::WorkArea;
use crate::windows::transient_geometry::{
    compute_toast_box, rect_anchor, work_area_from_monitor, WindowBox,
};
use crate::windows::{TOAST_ONBOARDING_SIZE, TOAST_SIZE};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, Monitor, WebviewWindow};
use uuid::Uuid;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
};

pub const TOAST_EVENT_OPEN: &str = "toast:open";
pub const TOAST_EVENT_CLOSE: &str = "toast:close";

/// Backend abstraction so the service logic can be unit-tested with a fake window.
pub trait ToastBackend: Send + Sync {
    fn primary_work_area(&self) -> Option<WorkArea>;
    fn monitor_work_area(&self, monitor_id: &str) -> Option<WorkArea>;
    /// Moves/resizes, makes topmost and shows the toast without activating it.
    fn present(&self, placement: &WindowBox);
    /// Hides the toast and drops topmost.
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

struct TauriToastBackend {
    window: WebviewWindow,
    state: Arc<AppState>,
}

impl ToastBackend for TauriToastBackend {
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
        let Ok(hwnd) = self.window.hwnd() else {
            log::warn!("toast: window has no HWND; cannot present");
            return;
        };
        let _ = crate::windows::apply_tool_window_styles(hwnd);
        // SAFETY: hwnd belongs to our pre-created toast window; SWP_NOACTIVATE keeps focus.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                placement.x,
                placement.y,
                placement.width_px as i32,
                placement.height_px as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let _ = crate::windows::apply_tool_window_styles(hwnd);
        log::debug!(
            "toast: present at ({},{}) {}x{}",
            placement.x,
            placement.y,
            placement.width_px,
            placement.height_px
        );
    }

    fn hide(&self) {
        let Ok(hwnd) = self.window.hwnd() else { return };
        // SAFETY: hwnd belongs to our toast window; hide + drop topmost without activation.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
    }

    fn emit(&self, event: &str, payload: Value) {
        let _ = self
            .window
            .app_handle()
            .emit_to(labels::TOAST, event, payload);
    }
}

struct ActiveToast {
    payload: ToastPayload,
    placement: WindowBox,
    deadline: Option<Instant>,
    shown: bool,
}

struct ToastInner {
    current: Option<ActiveToast>,
    page_loaded: bool,
}

pub struct ToastService {
    state: Arc<AppState>,
    backend: Arc<dyn ToastBackend>,
    inner: Mutex<ToastInner>,
    cond: Condvar,
    shutdown: AtomicBool,
}

impl ToastService {
    pub fn new(
        state: Arc<AppState>,
        backend: Arc<dyn ToastBackend>,
        page_loaded: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            state,
            backend,
            inner: Mutex::new(ToastInner {
                current: None,
                page_loaded,
            }),
            cond: Condvar::new(),
            shutdown: AtomicBool::new(false),
        })
    }

    /// Production startup: wires the Tauri toast window, event subscription and timer worker.
    pub fn start(state: Arc<AppState>, window: WebviewWindow) -> Arc<Self> {
        let backend: Arc<dyn ToastBackend> = Arc::new(TauriToastBackend {
            window,
            state: Arc::clone(&state),
        });
        let page_loaded = state.is_toast_page_loaded();
        let service = Self::new(Arc::clone(&state), backend, page_loaded);
        service.spawn_event_loop();
        service.spawn_worker();
        service
    }

    fn spawn_event_loop(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut receiver = self.state.events.subscribe();
        if let Err(e) = thread::Builder::new()
            .name("ef-toast-events".to_string())
            .spawn(move || loop {
                match receiver.blocking_recv() {
                    Ok(DomainEvent::ToastRequested { payload, anchor }) => {
                        if let Some(service) = weak.upgrade() {
                            log::debug!(
                                "toast: request {} layout={:?} anchor={:?}",
                                payload.toast_id,
                                payload.layout,
                                anchor
                            );
                            service.show(payload, anchor);
                        } else {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        log::warn!("toast: event bus lagged, skipped {n} events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            })
        {
            log::error!("toast: failed to spawn event thread: {e}");
        }
    }

    fn spawn_worker(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        if let Err(e) = thread::Builder::new()
            .name("ef-toast-timer".to_string())
            .spawn(move || loop {
                let Some(service) = weak.upgrade() else {
                    break;
                };
                let active = {
                    let mut inner = service.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if service.shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    let now = Instant::now();
                    let due = inner
                        .current
                        .as_ref()
                        .and_then(|c| c.deadline)
                        .map(|d| d <= now)
                        .unwrap_or(false);
                    if due {
                        inner.current.take()
                    } else {
                        match inner.current.as_ref().and_then(|c| c.deadline) {
                            Some(deadline) => {
                                let wait = deadline
                                    .saturating_duration_since(now)
                                    .max(Duration::from_millis(5));
                                let _ = service
                                    .cond
                                    .wait_timeout(inner, wait)
                                    .unwrap_or_else(|e| e.into_inner());
                            }
                            None => {
                                let _ = service
                                    .cond
                                    .wait_timeout(inner, Duration::from_secs(2))
                                    .unwrap_or_else(|e| e.into_inner());
                            }
                        }
                        None
                    }
                };
                if let Some(active) = active {
                    service.finish(active);
                }
            })
        {
            log::error!("toast: failed to spawn timer worker: {e}");
        }
    }

    fn placement_for(&self, layout: ToastLayout, anchor: Option<&Rect>) -> Option<WindowBox> {
        let size_dip = match layout {
            ToastLayout::Single => TOAST_SIZE,
            ToastLayout::Onboarding => TOAST_ONBOARDING_SIZE,
        };
        match anchor {
            Some(rect) => {
                let work = self
                    .backend
                    .monitor_work_area(&rect.monitor_id)
                    .or_else(|| self.backend.primary_work_area())?;
                let anchor = rect_anchor(rect);
                Some(compute_toast_box(Some(anchor), size_dip, &work))
            }
            None => {
                let work = self.backend.primary_work_area()?;
                Some(compute_toast_box(None, size_dip, &work))
            }
        }
    }

    fn present_and_emit(&self, payload: &ToastPayload, placement: &WindowBox) {
        self.backend.present(placement);
        match serde_json::to_value(payload) {
            Ok(value) => self.backend.emit(TOAST_EVENT_OPEN, value),
            Err(e) => log::error!("toast: failed to serialize payload: {e}"),
        }
    }

    /// Shows or replaces the current toast (no undo tokens).
    pub fn show(&self, payload: ToastPayload, anchor: Option<Rect>) {
        if self.shutdown.load(Ordering::SeqCst) {
            return;
        }
        let Some(placement) = self.placement_for(payload.layout, anchor.as_ref()) else {
            log::warn!("toast: no work area available; dropping toast");
            return;
        };
        let visible_now = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let visible_now = inner.page_loaded;
            let deadline = if visible_now {
                Some(Instant::now() + Duration::from_millis(payload.duration_ms.max(1)))
            } else {
                None
            };
            inner.current = Some(ActiveToast {
                payload: payload.clone(),
                placement,
                deadline,
                shown: visible_now,
            });
            visible_now
        };
        if visible_now {
            self.present_and_emit(&payload, &placement);
            log::debug!(
                "toast: showing {} (layout={:?}, tone={:?}, {}ms)",
                payload.toast_id,
                payload.layout,
                payload.tone,
                payload.duration_ms
            );
        } else {
            log::debug!(
                "toast: WebView not ready; queued {} until page load",
                payload.toast_id
            );
        }
        self.cond.notify_all();
    }

    /// Called once the toast WebView finished loading.
    pub fn on_page_loaded(self: &Arc<Self>) {
        let pending = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.page_loaded = true;
            if let Some(cur) = inner.current.as_mut() {
                if !cur.shown {
                    cur.shown = true;
                    cur.deadline = Some(
                        Instant::now()
                            + Duration::from_millis(cur.payload.duration_ms.max(1)),
                    );
                    Some((cur.payload.clone(), cur.placement))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((payload, placement)) = pending {
            self.present_and_emit(&payload, &placement);
            self.cond.notify_all();
            log::debug!("toast: flushed queued {}", payload.toast_id);
            self.schedule_reemit(payload);
        }
    }

    fn schedule_reemit(self: &Arc<Self>, payload: ToastPayload) {
        let weak: Weak<Self> = Arc::downgrade(self);
        let toast_id = payload.toast_id.clone();
        let _ = thread::Builder::new()
            .name("ef-toast-reemit".to_string())
            .spawn(move || {
                thread::sleep(Duration::from_millis(150));
                let Some(service) = weak.upgrade() else {
                    return;
                };
                if service.shutdown.load(Ordering::SeqCst) {
                    return;
                }
                let still_current = {
                    let inner = service.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner
                        .current
                        .as_ref()
                        .map(|c| c.payload.toast_id == toast_id && c.shown)
                        .unwrap_or(false)
                };
                if still_current {
                    if let Ok(value) = serde_json::to_value(&payload) {
                        service.backend.emit(TOAST_EVENT_OPEN, value);
                    }
                }
            });
    }

    /// Expires the current toast if its deadline has passed.
    pub fn expire_if_due(&self, now: Instant) -> bool {
        let active = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let due = inner
                .current
                .as_ref()
                .and_then(|c| c.deadline)
                .map(|d| d <= now)
                .unwrap_or(false);
            if due {
                inner.current.take()
            } else {
                None
            }
        };
        if let Some(active) = active {
            self.finish(active);
            true
        } else {
            false
        }
    }

    fn finish(&self, active: ActiveToast) {
        if active.shown {
            self.backend.emit(
                TOAST_EVENT_CLOSE,
                json!({ "toastId": active.payload.toast_id }),
            );
            self.backend.hide();
        }
        self.cond.notify_all();
        log::debug!("toast: finished {}", active.payload.toast_id);
    }

    /// Close requested on the toast window (Alt+F4 etc): hide.
    pub fn on_close_requested(&self) {
        let active = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.current.take()
        };
        if let Some(active) = active {
            self.finish(active);
        } else {
            self.backend.hide();
        }
    }

    /// Quit path: hide without emitting.
    pub fn on_shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let active = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.current.take()
        };
        if let Some(active) = active {
            if active.shown {
                self.backend.hide();
            }
        }
        self.cond.notify_all();
    }

    #[cfg(test)]
    pub fn current_id(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.current.as_ref().map(|c| c.payload.toast_id.clone())
    }

    #[cfg(test)]
    pub fn current_payload(&self) -> Option<ToastPayload> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.current.as_ref().map(|c| c.payload.clone())
    }
}

/// Single-line toast payload helper (info/error, no action button).
pub fn single_payload(
    message: impl Into<String>,
    tone: ToastTone,
    duration_ms: u64,
) -> ToastPayload {
    ToastPayload {
        toast_id: Uuid::new_v4().to_string(),
        layout: ToastLayout::Single,
        message: Some(message.into()),
        title: None,
        lines: None,
        tone,
        duration_ms,
    }
}

pub fn error_payload(message: impl Into<String>, duration_ms: u64) -> ToastPayload {
    single_payload(message, ToastTone::Error, duration_ms)
}

/// First-run onboarding payload (docs/07 §5): title + two lines, info, 8000 ms.
pub fn onboarding_payload() -> ToastPayload {
    ToastPayload {
        toast_id: Uuid::new_v4().to_string(),
        layout: ToastLayout::Onboarding,
        message: None,
        title: Some(copy::ONBOARDING_TITLE.to_string()),
        lines: Some(vec![
            copy::ONBOARDING_LINE1.to_string(),
            copy::ONBOARDING_LINE2.to_string(),
        ]),
        tone: ToastTone::Info,
        duration_ms: 8000,
    }
}

/// Anchor rect for a folder's overlay icon (from Desktop layer).
pub fn tile_anchor_rect(state: &AppState, folder_id: &str) -> Option<Rect> {
    state
        .desktop_service()
        .and_then(|desktop| desktop.tile_rect(folder_id))
}

/// Shows the onboarding toast anchored to the newly created default folder icon.
pub fn show_onboarding_toast(state: &AppState, folder_id: &str) {
    let Some(service) = state.toast_service() else {
        log::warn!("onboarding toast requested before ToastService started");
        return;
    };
    let anchor = tile_anchor_rect(state, folder_id);
    service.show(onboarding_payload(), anchor);
}

/// Shows the config/migration recovery notice (first notice only; bottom-right).
pub fn show_recovery_notice(state: &AppState) {
    let notice = state.recovery_notice.or_else(|| {
        if state.is_migration_partial() {
            Some(crate::core::store::RecoveryNotice::MigrationPartial)
        } else {
            None
        }
    });
    let Some(notice) = notice else {
        return;
    };
    let Some(service) = state.toast_service() else {
        log::warn!(
            "recovery notice {:?} requested before ToastService started",
            notice
        );
        return;
    };
    let message = copy::recovery_message(notice.copy_key());
    service.show(error_payload(message, 8000), None);
}

/// Delete flow: moves the real folder to the recycle bin. Success shows no toast;
/// failures show `toast.folder_delete_failed` anchored near the icon.
pub fn delete_folder_with_toast(state: &AppState, folder_id: &str) {
    if state.is_shutting_down() {
        return;
    }
    let anchor = tile_anchor_rect(state, folder_id);
    match folders::delete_folder(state, folder_id) {
        Ok(outcome) => {
            log::info!("delete: '{}' moved to recycle bin", outcome.name);
        }
        Err(e) if e.code == crate::core::errors::codes::NOT_FOUND => {
            log::debug!("delete request for missing folder {folder_id} ignored");
        }
        Err(e) => {
            log::error!("delete folder {folder_id} failed: {e}");
            if let Some(service) = state.toast_service() {
                service.show(
                    error_payload(copy::TOAST_FOLDER_DELETE_FAILED, 4000),
                    anchor,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::ToastTone;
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

    impl ToastBackend for FakeBackend {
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

    fn anchor_at(x: f64, y: f64) -> Rect {
        Rect {
            monitor_id: "M1".into(),
            x,
            y,
            width: 96.0,
            height: 116.0,
        }
    }

    #[test]
    fn shows_single_toast_above_icon_without_stealing_focus() {
        let (_dir, state) = temp_state();
        let backend = FakeBackend::new();
        let service = ToastService::new(state.clone(), backend.clone(), true);
        let payload = single_payload("hi", ToastTone::Info, 5000);
        service.show(payload.clone(), Some(anchor_at(500.0, 100.0)));

        let presented = backend.presented();
        assert_eq!(presented.len(), 1);
        assert_eq!(presented[0].x, 368);
        assert_eq!(presented[0].y, 36);
        assert_eq!((presented[0].width_px, presented[0].height_px), (360, 56));
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, TOAST_EVENT_OPEN);
        assert_eq!(emitted[0].1["toastId"], payload.toast_id);
    }

    #[test]
    fn replacement_reuses_single_window_without_undo_fields() {
        let (_dir, state) = temp_state();
        let backend = FakeBackend::new();
        let service = ToastService::new(state.clone(), backend.clone(), true);
        service.show(single_payload("one", ToastTone::Info, 5000), None);
        service.show(single_payload("two", ToastTone::Info, 5000), None);
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 2);
        assert!(emitted.iter().all(|(e, _)| e == TOAST_EVENT_OPEN));
        assert!(emitted[1].1.get("actionLabel").is_none());
        assert_eq!(backend.hidden_count(), 0);
        assert_eq!(backend.presented().len(), 2);
        assert_eq!(backend.presented()[1].x, 1544);
        assert_eq!(backend.presented()[1].y, 968);
    }

    #[test]
    fn timer_expiry_emits_close_and_hides() {
        let (_dir, state) = temp_state();
        let backend = FakeBackend::new();
        let service = ToastService::new(state.clone(), backend.clone(), true);
        service.show(single_payload("one", ToastTone::Info, 100), None);
        assert!(!service.expire_if_due(Instant::now()));
        std::thread::sleep(Duration::from_millis(150));
        assert!(service.expire_if_due(Instant::now()));
        let emitted = backend.emitted();
        assert_eq!(emitted.last().unwrap().0, TOAST_EVENT_CLOSE);
        assert_eq!(backend.hidden_count(), 1);
        assert!(service.current_id().is_none());
    }

    #[test]
    fn queued_until_page_loaded_then_presented() {
        let (_dir, state) = temp_state();
        let backend = FakeBackend::new();
        let service = ToastService::new(state.clone(), backend.clone(), false);
        service.show(onboarding_payload(), Some(anchor_at(100.0, 300.0)));
        assert!(backend.presented().is_empty());
        assert!(backend.emitted().is_empty());
        assert!(service.current_id().is_some());

        service.on_page_loaded();
        assert_eq!(backend.presented().len(), 1);
        assert_eq!(backend.presented()[0].y, 180);
        assert_eq!(backend.presented()[0].height_px, 112);
        let emitted = backend.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].1["layout"], "onboarding");
        assert_eq!(emitted[0].1["title"], copy::ONBOARDING_TITLE);
        assert_eq!(emitted[0].1["durationMs"], 8000);
    }

    #[test]
    fn delete_folder_recycles_and_missing_is_silent() {
        let (_dir, state) = temp_state();
        let backend = FakeBackend::new();
        let service = ToastService::new(state.clone(), backend.clone(), true);
        state.set_toast_service(service.clone());
        let recycled = std::sync::Arc::new(Mutex::new(Vec::<std::path::PathBuf>::new()));
        let rec = std::sync::Arc::clone(&recycled);
        state.set_recycle_hook(std::sync::Arc::new(move |p: &std::path::Path| {
            rec.lock().unwrap().push(p.to_path_buf());
            let trash = p.with_file_name(format!("{}.recycled", p.file_name().unwrap().to_string_lossy()));
            std::fs::rename(p, trash).map_err(|e| crate::core::errors::AppError::io("mock recycle", &e))
        }));
        let folder = folders::create_folder(&state).unwrap();
        let folder_id = folder.id.clone();
        delete_folder_with_toast(&state, &folder_id);
        assert!(folders::folder_entry(&state, &folder_id).is_none());
        assert_eq!(recycled.lock().unwrap().len(), 1);
        assert!(service.current_id().is_none(), "successful delete shows no undo toast");

        let emitted_before = backend.emitted().len();
        delete_folder_with_toast(&state, "missing-folder");
        assert_eq!(backend.emitted().len(), emitted_before);
    }

    #[test]
    fn onboarding_and_recovery_payloads_match_copy() {
        let onboarding = onboarding_payload();
        assert_eq!(onboarding.layout, ToastLayout::Onboarding);
        assert_eq!(onboarding.title.as_deref(), Some(copy::ONBOARDING_TITLE));
        assert_eq!(
            onboarding.lines.as_ref().unwrap(),
            &vec![
                copy::ONBOARDING_LINE1.to_string(),
                copy::ONBOARDING_LINE2.to_string()
            ]
        );
        assert_eq!(onboarding.tone, ToastTone::Info);
        assert_eq!(onboarding.duration_ms, 8000);

        let err = error_payload("x", 4000);
        assert_eq!(err.tone, ToastTone::Error);
    }
}
