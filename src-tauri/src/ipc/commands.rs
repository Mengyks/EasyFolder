//! IPC command implementations (docs/02 §7.2).
//!
//! M0: registered shells. M1: folder / reference / launch / undo commands are
//! wired to real core services. Remaining shells belong to M3 (popup window),
//! M4 (native pickers) and M5 (v1.1 app picker).

use crate::core::errors::AppError;
use crate::core::folders;
use crate::core::launch;
use crate::core::model::*;
use crate::core::references;
use crate::state::AppState;
use std::sync::Arc;
use tauri::State;

// ---------- M1: reference & launch core ----------

#[tauri::command]
pub fn folder_detail(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
) -> Result<FolderDetail, AppError> {
    folders::folder_detail(&state, &folder_id)
}

#[tauri::command]
pub fn rename_folder(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    name: String,
) -> Result<RenameFolderResult, AppError> {
    let result = folders::rename_folder(&state, &folder_id, &name)?;
    // A successful rename (including an unchanged name) closes the rename window
    // and clears its tile highlight (docs/07 §6.2).
    if let Some(manager) = state.rename_manager() {
        manager.close_if_folder(&folder_id, "saved");
    }
    Ok(result)
}

#[tauri::command]
pub fn remove_items(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    item_ids: Vec<String>,
) -> Result<RemoveItemsResult, AppError> {
    references::remove_items(state.inner(), &folder_id, &item_ids)
}

#[tauri::command]
pub fn reorder_items(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    ordered_ids: Vec<String>,
) -> Result<OkResponse, AppError> {
    folders::reorder_items(&state, &folder_id, &ordered_ids)
}

#[tauri::command]
pub async fn add_paths(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    paths: Vec<String>,
    origin: ItemOrigin,
) -> Result<AddResult, AppError> {
    let app_state = state.inner().clone();
    // Adding items from inside the popup cancels a pending deferred close (docs/06 §2.6).
    if let Some(manager) = app_state.popup_manager() {
        manager.note_popup_activity();
    }
    tauri::async_runtime::spawn_blocking(move || {
        references::add_paths(&app_state, &folder_id, paths, origin)
    })
    .await
    .map_err(|e| AppError::internal("add_paths task failed").with_detail(e.to_string()))?
}

#[tauri::command]
pub async fn launch_item(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    item_id: String,
) -> Result<LaunchResponse, AppError> {
    let app_state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        launch::launch_item_command(&app_state, &folder_id, &item_id)
    })
    .await
    .map_err(|e| AppError::internal("launch_item task failed").with_detail(e.to_string()))?
}

#[tauri::command]
pub fn move_item_to_desktop(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    item_id: String,
) -> Result<DesktopExportResult, AppError> {
    references::move_item_to_desktop(state.inner(), &folder_id, &item_id)
}

#[tauri::command]
pub async fn copy_item_shortcut_to_desktop(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    item_id: String,
) -> Result<DesktopExportResult, AppError> {
    let app_state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        references::copy_item_shortcut_to_desktop(&app_state, &folder_id, &item_id)
    })
    .await
    .map_err(|e| AppError::internal("copy shortcut task failed").with_detail(e.to_string()))?
}

#[tauri::command]
pub async fn open_item_location(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    item_id: String,
) -> Result<OkResponse, AppError> {
    let app_state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        launch::open_item_location_command(&app_state, &folder_id, &item_id)
    })
    .await
    .map_err(|e| AppError::internal("open_item_location task failed").with_detail(e.to_string()))?
}

// ---------- settings (global appearance + desktop folder icon) ----------

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<AppState>>) -> AppSettings {
    state.store.snapshot().settings
}

#[tauri::command]
pub fn update_settings(
    state: State<'_, Arc<AppState>>,
    patch: SettingsPatch,
) -> Result<AppSettings, AppError> {
    crate::settings::update_settings(state.inner(), patch)
}

#[tauri::command]
pub fn open_settings(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<OkResponse, AppError> {
    if let Err(e) = crate::windows::settings::open(&app, state.inner()) {
        log::error!("open_settings failed: {e}");
        return Err(e);
    }
    Ok(OkResponse::ok())
}

#[tauri::command]
pub fn close_settings(app: tauri::AppHandle) -> Result<OkResponse, AppError> {
    crate::windows::settings::close(&app);
    Ok(OkResponse::ok())
}

// ---------- M3 commands (popup window manager) ----------

#[tauri::command]
pub fn close_popup(state: State<'_, Arc<AppState>>) -> Result<OkResponse, AppError> {
    if let Some(manager) = state.popup_manager() {
        manager.close_popup();
        Ok(OkResponse::ok())
    } else {
        Err(AppError::not_implemented("M3", "close_popup (popup manager not initialized)"))
    }
}

#[tauri::command]
pub fn toggle_popup_maximize(
    state: State<'_, Arc<AppState>>,
) -> Result<ToggleMaximizeResult, AppError> {
    if let Some(manager) = state.popup_manager() {
        Ok(manager.toggle_maximize())
    } else {
        Err(AppError::not_implemented(
            "M3",
            "toggle_popup_maximize (popup manager not initialized)",
        ))
    }
}

#[tauri::command]
pub fn popup_external_drag(
    state: State<'_, Arc<AppState>>,
    active: bool,
) -> Result<OkResponse, AppError> {
    if let Some(manager) = state.popup_manager() {
        manager.on_external_drag(active);
    }
    Ok(OkResponse::ok())
}

// ---------- M4 command (native file / folder picker + M1 add pipeline) ----------

#[tauri::command]
pub async fn pick_and_add(
    state: State<'_, Arc<AppState>>,
    folder_id: String,
    mode: String,
) -> Result<PickAndAddResult, AppError> {
    let app_state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sta_state = Arc::clone(&app_state);
        let result = app_state.com.execute(move || {
            crate::windows::picker::pick_and_add_blocking(&sta_state, &folder_id, &mode)
        });
        match result {
            Some(result) => result,
            None => Err(AppError::internal("COM STA pool unavailable")),
        }
    })
    .await
    .map_err(|e| AppError::internal("pick_and_add task failed").with_detail(e.to_string()))?
}

// ---------- M5 commands (v1.1 shells; return INTERNAL until 1.1) ----------

#[tauri::command]
pub fn open_app_picker(
    _state: State<'_, Arc<AppState>>,
    _folder_id: String,
) -> Result<OkResponse, AppError> {
    Err(AppError::not_implemented("M5 (v1.1)", "open_app_picker"))
}

#[tauri::command]
pub fn list_picker_apps(
    _state: State<'_, Arc<AppState>>,
    _folder_id: String,
    _query: Option<String>,
) -> Result<PickerAppsResult, AppError> {
    Err(AppError::not_implemented("M5 (v1.1)", "list_picker_apps"))
}

#[tauri::command]
pub fn add_picker_apps(
    _state: State<'_, Arc<AppState>>,
    _folder_id: String,
    _app_ids: Vec<String>,
) -> Result<AddResult, AppError> {
    Err(AppError::not_implemented("M5 (v1.1)", "add_picker_apps"))
}

#[tauri::command]
pub fn close_app_picker(_state: State<'_, Arc<AppState>>) -> Result<OkResponse, AppError> {
    Err(AppError::not_implemented("M5 (v1.1)", "close_app_picker"))
}
