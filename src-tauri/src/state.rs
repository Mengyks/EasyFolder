//! Shared application state managed by Tauri (`State<'_, Arc<AppState>>`).

use crate::core::errors::AppError;
use crate::core::events::EventBus;
use crate::core::icons::IconService;
use crate::core::model::FolderEntry;
use crate::core::store::{ConfigStore, RecoveryNotice};
use crate::util::com::StaPool;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Implemented by M3 (popup window manager); Desktop uses it for tile clicks.
pub trait PopupCoordinator: Send + Sync {
    /// Folder currently displayed by the visible popup, if any.
    fn visible_folder(&self) -> Option<String>;
    fn open_popup(&self, folder_id: &str);
    fn close_popup(&self);
}

pub type FolderActionHook = Arc<dyn Fn(&str) + Send + Sync>;
pub type RecycleHook = Arc<dyn Fn(&Path) -> Result<(), AppError> + Send + Sync>;

pub struct AppState {
    pub store: Arc<ConfigStore>,
    pub events: EventBus,
    pub com: StaPool,
    pub data_dir: PathBuf,
    /// Root directory scanned for EasyFolder folders (real desktop in production,
    /// a temp directory in tests / fixtures).
    pub desktop_dir: PathBuf,
    pub recovery_notice: Option<RecoveryNotice>,
    pub fixtures: bool,
    pub autostart: bool,
    pub debug: bool,
    pub version: String,
    pub icons: IconService,
    /// In-memory `folderId -> FolderEntry` cache refreshed by scanning the desktop.
    folder_cache: RwLock<HashMap<String, FolderEntry>>,
    folder_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    recycle_hook: RwLock<Option<RecycleHook>>,
    app_handle: OnceLock<tauri::AppHandle>,
    desktop_service: OnceLock<Arc<crate::desktop::DesktopService>>,
    popup_manager: OnceLock<Arc<crate::windows::popup::PopupManager>>,
    toast_service: OnceLock<Arc<crate::windows::toast::ToastService>>,
    rename_manager: OnceLock<Arc<crate::windows::rename::RenameManager>>,
    tray_controller: OnceLock<Arc<crate::tray::TrayController>>,
    popup_page_loaded: AtomicBool,
    toast_page_loaded: AtomicBool,
    rename_page_loaded: AtomicBool,
    picker_active: AtomicBool,
    popup_close_hook: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    popup_coordinator: OnceLock<Arc<dyn PopupCoordinator>>,
    rename_request_hook: OnceLock<FolderActionHook>,
    delete_request_hook: OnceLock<FolderActionHook>,
    shutting_down: AtomicBool,
    watcher_started: AtomicBool,
    migration_partial: AtomicBool,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<ConfigStore>,
        events: EventBus,
        com: StaPool,
        data_dir: PathBuf,
        desktop_dir: PathBuf,
        recovery_notice: Option<RecoveryNotice>,
        fixtures: bool,
        autostart: bool,
        debug: bool,
    ) -> Self {
        let icons = IconService::new(2);
        Self {
            store,
            events,
            com,
            data_dir,
            desktop_dir,
            recovery_notice,
            fixtures,
            autostart,
            debug,
            version: env!("CARGO_PKG_VERSION").to_string(),
            icons,
            folder_cache: RwLock::new(HashMap::new()),
            folder_locks: Mutex::new(HashMap::new()),
            recycle_hook: RwLock::new(None),
            app_handle: OnceLock::new(),
            desktop_service: OnceLock::new(),
            popup_manager: OnceLock::new(),
            toast_service: OnceLock::new(),
            rename_manager: OnceLock::new(),
            tray_controller: OnceLock::new(),
            popup_page_loaded: AtomicBool::new(false),
            toast_page_loaded: AtomicBool::new(false),
            rename_page_loaded: AtomicBool::new(false),
            picker_active: AtomicBool::new(false),
            popup_close_hook: OnceLock::new(),
            popup_coordinator: OnceLock::new(),
            rename_request_hook: OnceLock::new(),
            delete_request_hook: OnceLock::new(),
            shutting_down: AtomicBool::new(false),
            watcher_started: AtomicBool::new(false),
            migration_partial: AtomicBool::new(false),
        }
    }

    /// Marks shutdown started; returns false if another path already started it.
    pub fn begin_shutdown(&self) -> bool {
        !self.shutting_down.swap(true, Ordering::SeqCst)
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    /// Per-folder serialization lock used by add/remove pipelines (docs/02 §5.5).
    pub fn folder_lock(&self, folder_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.folder_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(folder_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    // ---- EasyFolder registry cache ----

    pub fn replace_folder_cache(&self, entries: Vec<FolderEntry>) {
        let mut cache = self.folder_cache.write().unwrap_or_else(|e| e.into_inner());
        *cache = entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
    }

    pub fn folder_cache_snapshot(&self) -> Vec<FolderEntry> {
        let cache = self.folder_cache.read().unwrap_or_else(|e| e.into_inner());
        cache.values().cloned().collect()
    }

    pub fn folder_cache_get(&self, folder_id: &str) -> Option<FolderEntry> {
        let cache = self.folder_cache.read().unwrap_or_else(|e| e.into_inner());
        cache.get(folder_id).cloned()
    }

    pub fn upsert_folder_cache(&self, entry: FolderEntry) {
        let mut cache = self.folder_cache.write().unwrap_or_else(|e| e.into_inner());
        cache.insert(entry.id.clone(), entry);
    }

    pub fn remove_folder_cache(&self, folder_id: &str) -> Option<FolderEntry> {
        let mut cache = self.folder_cache.write().unwrap_or_else(|e| e.into_inner());
        cache.remove(folder_id)
    }

    // ---- recycle hook (tests override; production uses SHFileOperationW) ----

    pub fn set_recycle_hook(&self, hook: RecycleHook) {
        *self.recycle_hook.write().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    pub fn recycle_hook(&self) -> Option<RecycleHook> {
        self.recycle_hook
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // ---- startup watcher / migration notice flags ----

    pub fn mark_watcher_started(&self) -> bool {
        !self.watcher_started.swap(true, Ordering::SeqCst)
    }

    pub fn mark_migration_partial(&self) {
        self.migration_partial.store(true, Ordering::SeqCst);
    }

    pub fn is_migration_partial(&self) -> bool {
        self.migration_partial.load(Ordering::SeqCst)
    }

    // ---- Tauri handle / hooks registered by other modules ----

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        let _ = self.app_handle.set(handle);
    }

    pub fn app_handle(&self) -> Option<&tauri::AppHandle> {
        self.app_handle.get()
    }

    pub fn set_desktop_service(&self, service: Arc<crate::desktop::DesktopService>) {
        let _ = self.desktop_service.set(service);
    }

    pub fn desktop_service(&self) -> Option<&Arc<crate::desktop::DesktopService>> {
        self.desktop_service.get()
    }

    pub fn set_popup_manager(&self, manager: Arc<crate::windows::popup::PopupManager>) {
        let _ = self.popup_manager.set(manager);
    }

    pub fn popup_manager(&self) -> Option<&Arc<crate::windows::popup::PopupManager>> {
        self.popup_manager.get()
    }

    pub fn mark_popup_page_loaded(&self) {
        self.popup_page_loaded.store(true, Ordering::SeqCst);
        if let Some(manager) = self.popup_manager.get() {
            manager.on_page_loaded();
        }
    }

    pub fn is_popup_page_loaded(&self) -> bool {
        self.popup_page_loaded.load(Ordering::SeqCst)
    }

    pub fn set_toast_service(&self, service: Arc<crate::windows::toast::ToastService>) {
        let _ = self.toast_service.set(service);
    }

    pub fn toast_service(&self) -> Option<&Arc<crate::windows::toast::ToastService>> {
        self.toast_service.get()
    }

    pub fn mark_toast_page_loaded(&self) {
        self.toast_page_loaded.store(true, Ordering::SeqCst);
        if let Some(service) = self.toast_service.get() {
            service.on_page_loaded();
        }
    }

    pub fn is_toast_page_loaded(&self) -> bool {
        self.toast_page_loaded.load(Ordering::SeqCst)
    }

    pub fn set_rename_manager(&self, manager: Arc<crate::windows::rename::RenameManager>) {
        let _ = self.rename_manager.set(manager);
    }

    pub fn rename_manager(&self) -> Option<&Arc<crate::windows::rename::RenameManager>> {
        self.rename_manager.get()
    }

    pub fn mark_rename_page_loaded(&self) {
        self.rename_page_loaded.store(true, Ordering::SeqCst);
        if let Some(manager) = self.rename_manager.get() {
            manager.on_page_loaded();
        }
    }

    pub fn is_rename_page_loaded(&self) -> bool {
        self.rename_page_loaded.load(Ordering::SeqCst)
    }

    pub fn set_tray_controller(&self, controller: Arc<crate::tray::TrayController>) {
        let _ = self.tray_controller.set(controller);
    }

    pub fn tray_controller(&self) -> Option<&Arc<crate::tray::TrayController>> {
        self.tray_controller.get()
    }

    /// Single-flight guard for the native picker dialog (docs/07 §9).
    pub fn try_begin_picker(&self) -> bool {
        !self.picker_active.swap(true, Ordering::SeqCst)
    }

    pub fn end_picker(&self) {
        self.picker_active.store(false, Ordering::SeqCst);
    }

    pub fn is_picker_active(&self) -> bool {
        self.picker_active.load(Ordering::SeqCst)
    }

    /// M3 registers its `close_popup` entry point here; `launch_item` calls it on success.
    pub fn set_popup_close_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.popup_close_hook.set(hook);
    }

    pub fn close_popup_if_registered(&self) {
        if let Some(hook) = self.popup_close_hook.get() {
            hook();
        }
    }

    pub fn set_popup_coordinator(&self, coordinator: Arc<dyn PopupCoordinator>) {
        let _ = self.popup_coordinator.set(coordinator);
    }

    pub fn popup_coordinator(&self) -> Option<&Arc<dyn PopupCoordinator>> {
        self.popup_coordinator.get()
    }

    pub fn set_rename_request_hook(&self, hook: FolderActionHook) {
        let _ = self.rename_request_hook.set(hook);
    }

    pub fn request_rename(&self, folder_id: &str) {
        if let Some(hook) = self.rename_request_hook.get() {
            hook(folder_id);
        } else {
            log::debug!("rename requested for {folder_id} (rename window not registered yet)");
        }
    }

    pub fn set_delete_request_hook(&self, hook: FolderActionHook) {
        let _ = self.delete_request_hook.set(hook);
    }

    pub fn request_delete(&self, folder_id: &str) {
        if let Some(hook) = self.delete_request_hook.get() {
            hook(folder_id);
        } else {
            // Fallback until M4 registers its flow: recycle the real folder directly.
            match crate::core::folders::delete_folder(self, folder_id) {
                Ok(outcome) => log::info!("delete requested for '{}' ({})", outcome.name, outcome.folder_id),
                Err(e) => log::warn!("delete request failed for {folder_id}: {e}"),
            }
        }
    }

    // ---- frontend events ----

    pub fn emit_event(&self, label: &str, event: &str, payload: Value) {
        if let Some(handle) = self.app_handle.get() {
            crate::windows::emit_to_window(handle, label, event, payload);
        }
    }

    /// Broadcasts the full settings snapshot to every Tauri window
    /// (`settings:changed`, docs/02 §7.3).
    pub fn notify_settings_changed(&self) {
        let Some(handle) = self.app_handle.get() else {
            return;
        };
        use tauri::Emitter;
        let settings = self.store.snapshot().settings;
        if let Err(e) = handle.emit("settings:changed", settings) {
            log::debug!("emit settings:changed failed: {e}");
        }
    }

    /// Emits `folder:updated` to `popup` and `app-picker` (docs/02 §7.3).
    pub fn emit_folder_updated(
        &self,
        folder_id: &str,
        reason: &str,
        updated_item_ids: Option<&[String]>,
    ) {
        let mut payload = serde_json::json!({
            "folderId": folder_id,
            "reason": reason,
        });
        if let Some(ids) = updated_item_ids {
            if !ids.is_empty() {
                payload["updatedItemIds"] = serde_json::json!(ids);
            }
        }
        for label in ["popup", "app-picker"] {
            self.emit_event(label, "folder:updated", payload.clone());
        }
    }
}
