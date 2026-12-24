//! Real desktop folder management (docs/01 §4–§6, docs/02 §5).
//!
//! EasyFolder = a top-level folder on the user's Desktop containing
//! `.easyfolder\meta.json` (Hidden+System). Folder identity comes from the
//! metadata UUID; content is the real directory entries (`.lnk` / `.url` /
//! ordinary files / folders).

use crate::core::config::{is_valid_windows_folder_name, next_default_name};
use crate::core::errors::AppError;
use crate::core::events::DomainEvent;
use crate::core::meta::{self, MetaError};
use crate::core::model::*;
use crate::core::validate::validate_new_name;
use crate::state::AppState;
use crate::util::time::now_iso_utc;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use uuid::Uuid;

pub const FALLBACK_MONITOR_ID: &str = "primary";
pub const FALLBACK_TILE_SLOT: (f64, f64) = (16.0, 16.0);
pub const POPUP_SIZE_DEBOUNCE_MS: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstRunMode {
    Interactive,
    Autostart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstRunOutcome {
    pub created: bool,
    pub folder_id: Option<String>,
    pub show_onboarding: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeleteFolderOutcome {
    pub folder_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub file_name: String,
    pub path: PathBuf,
    pub kind: ItemKind,
}

/// Resolves the current user's Desktop via `SHGetKnownFolderPath(FOLDERID_Desktop)`
/// (honours OneDrive / redirected desktops). Falls back to `%USERPROFILE%\Desktop`.
pub fn resolve_desktop_dir() -> PathBuf {
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Desktop, KNOWN_FOLDER_FLAG};
    // SAFETY: standard known-folder query; returned buffer is freed with CoTaskMemFree.
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        if let Ok(pw) = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None) {
            let s = pw.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const std::ffi::c_void));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Desktop");
    }
    PathBuf::from("Desktop")
}

/// Scans top-level desktop directories for valid `.easyfolder\meta.json`.
/// Corrupt / missing metadata is treated as an ordinary folder (logged, never modified).
pub fn scan_folders(desktop: &Path) -> Vec<FolderEntry> {
    let mut entries: Vec<FolderEntry> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let rd = match std::fs::read_dir(desktop) {
        Ok(rd) => rd,
        Err(e) => {
            if desktop.exists() {
                log::warn!("scan desktop '{}' failed: {e}", desktop.display());
            }
            return entries;
        }
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case(meta::META_DIR) {
            continue;
        }
        match meta::read_meta(&path) {
            Ok(meta) => {
                if !seen_ids.insert(meta.id.clone()) {
                    log::warn!(
                        "duplicate EasyFolder id {} at '{}' ignored",
                        meta.id,
                        path.display()
                    );
                    continue;
                }
                entries.push(FolderEntry {
                    id: meta.id.clone(),
                    name,
                    path,
                    meta,
                });
            }
            Err(MetaError::Missing) => {}
            Err(MetaError::Corrupt(reason)) => {
                log::warn!(
                    "'{}' has corrupt .easyfolder meta ({reason}); treated as ordinary folder",
                    path.display()
                );
            }
        }
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries
}

/// Rescans the desktop and replaces the in-memory registry cache.
pub fn rescan_folders(state: &AppState) -> Vec<FolderEntry> {
    let entries = scan_folders(&state.desktop_dir);
    state.replace_folder_cache(entries.clone());
    entries
}

/// Returns the EasyFolder entry by id, rescanning once if the cache misses.
pub fn find_entry(state: &AppState, folder_id: &str) -> Result<FolderEntry, AppError> {
    if let Some(entry) = state.folder_cache_get(folder_id) {
        if meta::is_easyfolder_dir(&entry.path) {
            return Ok(entry);
        }
    }
    rescan_folders(state);
    state
        .folder_cache_get(folder_id)
        .ok_or_else(|| AppError::not_found(format!("folder not found: {folder_id}")))
}

pub fn folder_entry(state: &AppState, folder_id: &str) -> Option<FolderEntry> {
    state.folder_cache_get(folder_id)
}

/// Snapshot for the desktop overlay (sorted by name; cache refreshed on demand).
pub fn list_folders(state: &AppState) -> Vec<FolderEntry> {
    let mut entries = state.folder_cache_snapshot();
    if entries.is_empty() && state.desktop_dir.exists() {
        entries = rescan_folders(state);
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries
}

const RESERVED_MARKER: &str = ".easyfolder";

fn is_reserved_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(RESERVED_MARKER)
        || name.eq_ignore_ascii_case(crate::core::folder_icon::DESKTOP_INI_NAME)
}

pub(crate) fn desktop_names_lower(desktop: &Path, exclude: Option<&Path>) -> HashSet<String> {
    let mut names = HashSet::new();
    if let Ok(rd) = std::fs::read_dir(desktop) {
        for entry in rd.flatten() {
            let path = entry.path();
            if let Some(ex) = exclude {
                if path.to_string_lossy().eq_ignore_ascii_case(&ex.to_string_lossy()) {
                    continue;
                }
            }
            names.insert(entry.file_name().to_string_lossy().to_lowercase());
        }
    }
    names
}

pub(crate) fn create_real_folder(
    state: &AppState,
    name: &str,
    id: Option<String>,
    popup: PopupSize,
    created_at: Option<String>,
) -> Result<FolderEntry, AppError> {
    std::fs::create_dir_all(&state.desktop_dir)
        .map_err(|e| AppError::io("create desktop dir", &e))?;
    let path = state.desktop_dir.join(name);
    if path.exists() {
        return Err(AppError::duplicate_name("folder name already exists on desktop"));
    }
    std::fs::create_dir(&path).map_err(|e| AppError::io("create EasyFolder dir", &e))?;
    let now = now_iso_utc();
    let mut meta = FolderMeta::new(id.unwrap_or_else(|| Uuid::new_v4().to_string()), created_at.unwrap_or_else(|| now.clone()));
    meta.updated_at = now;
    meta.popup = popup;
    if let Err(e) = meta::create_meta_dir(&path, &meta) {
        let _ = std::fs::remove_dir_all(&path);
        return Err(e);
    }
    // New EasyFolder folders get the EasyFolder custom icon (best effort).
    if state.store.snapshot().settings.custom_folder_icon {
        if let Err(e) = crate::core::folder_icon::ensure_folder_icon(&path) {
            log::warn!("folder icon: apply failed for '{}': {e}", path.display());
        }
    }
    Ok(FolderEntry {
        id: meta.id.clone(),
        name: name.to_string(),
        path,
        meta,
    })
}

fn reveal_tiles_if_hidden(state: &AppState, was_visible: bool) {
    if !was_visible {
        let snapshot = state.store.snapshot();
        state.events.publish(DomainEvent::SettingsChanged {
            tiles_visible: snapshot.settings.tiles_visible,
            autostart: snapshot.settings.autostart,
        });
    }
}

/// Creates a real desktop folder + metadata with the next Windows-style default name.
pub fn create_folder(state: &AppState) -> Result<FolderEntry, AppError> {
    let was_visible = state.store.snapshot().settings.tiles_visible;
    let used = desktop_names_lower(&state.desktop_dir, None);
    let name = next_default_name(&used);
    let entry = create_real_folder(state, &name, None, PopupSize::default(), None)?;
    state.upsert_folder_cache(entry.clone());
    if !was_visible {
        let _ = state.store.update_immediate(|cfg| {
            cfg.settings.tiles_visible = true;
            Ok(())
        });
    }
    state.events.publish(DomainEvent::FoldersChanged);
    reveal_tiles_if_hidden(state, was_visible);
    Ok(entry)
}

/// First-run bootstrap: creates the default real folder when no EasyFolder exists
/// (or when !firstRunDone) and marks `firstRunDone` / `onboardingDone`.
pub fn ensure_first_run_folder(
    state: &AppState,
    mode: FirstRunMode,
) -> Result<FirstRunOutcome, AppError> {
    if state.store.snapshot().settings.first_run_done {
        return Ok(FirstRunOutcome {
            created: false,
            folder_id: None,
            show_onboarding: false,
        });
    }
    rescan_folders(state);
    let existing = state.folder_cache_snapshot();
    let mut created = false;
    let mut folder_id = None;
    if existing.is_empty() {
        let was_visible = state.store.snapshot().settings.tiles_visible;
        let used = desktop_names_lower(&state.desktop_dir, None);
        let name = next_default_name(&used);
        let entry = create_real_folder(state, &name, None, PopupSize::default(), None)?;
        state.upsert_folder_cache(entry.clone());
        folder_id = Some(entry.id);
        created = true;
        if !was_visible {
            let _ = state.store.update_immediate(|cfg| {
                cfg.settings.tiles_visible = true;
                Ok(())
            });
        }
        reveal_tiles_if_hidden(state, was_visible);
    }
    let outcome = state.store.update_immediate(|cfg| {
        cfg.settings.first_run_done = true;
        cfg.settings.onboarding_done = true;
        Ok(())
    })?;
    let show_onboarding = created && mode == FirstRunMode::Interactive;
    if created {
        state.events.publish(DomainEvent::FoldersChanged);
    }
    let snapshot = state.store.snapshot();
    state.events.publish(DomainEvent::SettingsChanged {
        tiles_visible: snapshot.settings.tiles_visible,
        autostart: snapshot.settings.autostart,
    });
    let _ = outcome;
    Ok(FirstRunOutcome {
        created,
        folder_id,
        show_onboarding,
    })
}

fn rename_directory(old: &Path, new: &Path) -> Result<(), AppError> {
    if old.to_string_lossy().eq_ignore_ascii_case(&new.to_string_lossy()) {
        // Case-only rename on Windows needs a temporary intermediate name.
        let tmp = old.with_file_name(format!(".ef-rename-{}", Uuid::new_v4()));
        std::fs::rename(old, &tmp).map_err(|e| AppError::io("rename folder (step 1)", &e))?;
        if let Err(e) = std::fs::rename(&tmp, new) {
            let _ = std::fs::rename(&tmp, old);
            return Err(AppError::io("rename folder (step 2)", &e));
        }
        return Ok(());
    }
    match std::fs::rename(old, new) {
        Ok(()) => Ok(()),
        Err(e) => {
            let kind = e.kind();
            Err(match kind {
                std::io::ErrorKind::AlreadyExists => {
                    AppError::duplicate_name("folder name already exists on desktop")
                }
                std::io::ErrorKind::PermissionDenied => {
                    AppError::access_denied("permission denied renaming folder").with_detail(e.to_string())
                }
                _ => AppError::io("rename folder", &e),
            })
        }
    }
}

/// Validates (Windows naming rules + UI 24-char cap + desktop uniqueness) and
/// renames the real folder directory, keeping the metadata id.
pub fn rename_folder(
    state: &AppState,
    folder_id: &str,
    raw_name: &str,
) -> Result<RenameFolderResult, AppError> {
    let entry = find_entry(state, folder_id)?;
    let others = desktop_names_lower(&state.desktop_dir, Some(&entry.path));
    let name = validate_new_name(raw_name, others.iter().map(|s| s.as_str()))?;
    if name == entry.name {
        return Ok(RenameFolderResult {
            folder_id: folder_id.to_string(),
            name,
        });
    }
    let new_path = state.desktop_dir.join(&name);
    // Double-check direct target collision (covers case-insensitive filesystem).
    if new_path.exists() && !entry.path.to_string_lossy().eq_ignore_ascii_case(&new_path.to_string_lossy()) {
        return Err(AppError::duplicate_name("folder name already exists on desktop"));
    }
    rename_directory(&entry.path, &new_path)?;

    let mut updated = entry.clone();
    updated.name = name.clone();
    updated.path = new_path.clone();
    updated.meta.updated_at = now_iso_utc();
    if let Err(e) = meta::write_meta(&new_path, &updated.meta) {
        log::warn!("rename: folder renamed but meta updatedAt write failed: {e}");
    }
    state.upsert_folder_cache(updated);
    state.events.publish(DomainEvent::FolderRenamed {
        folder_id: folder_id.to_string(),
        name: name.clone(),
    });
    state.events.publish(DomainEvent::FoldersChanged);
    state.emit_folder_updated(folder_id, "rename", None);
    Ok(RenameFolderResult {
        folder_id: folder_id.to_string(),
        name,
    })
}

fn recycle_direct(path: &Path) -> Result<(), AppError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, SHFILEOPSTRUCTW, FOF_ALLOWUNDO, FOF_NOERRORUI, FOF_NOCONFIRMATION,
        FOF_SILENT, FO_DELETE,
    };
    // Double-NUL-terminated UTF-16 path list required by SHFileOperationW.
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.push(0);
    from.push(0);
    // SAFETY: synchronous Shell file operation on our own EasyFolder directory.
    unsafe {
        let mut op = SHFILEOPSTRUCTW {
            hwnd: HWND(std::ptr::null_mut()),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            pTo: PCWSTR::null(),
            fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0) as u16,
            fAnyOperationsAborted: windows::core::BOOL(0),
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: PCWSTR::null(),
        };
        let rc = SHFileOperationW(&mut op);
        if rc != 0 {
            return Err(AppError::io_error("无法删除文件夹")
                .with_detail(format!("SHFileOperationW rc={rc}")));
        }
        if op.fAnyOperationsAborted.as_bool() {
            return Err(AppError::io_error("无法删除文件夹").with_detail("operation aborted"));
        }
    }
    Ok(())
}

/// Moves a file/folder to the recycle bin (or test hook).
pub fn recycle_path(state: &AppState, path: &Path) -> Result<(), AppError> {
    if let Some(hook) = state.recycle_hook() {
        return hook(path);
    }
    let path_owned = path.to_path_buf();
    if state.com.worker_count() > 0 && !crate::util::com::in_sta_worker() {
        state
            .com
            .execute(move || recycle_direct(&path_owned))
            .unwrap_or_else(|| Err(AppError::internal("COM STA pool unavailable")))
    } else {
        recycle_direct(path)
    }
}

/// Moves the whole real folder to the recycle bin (no app-level undo).
pub fn delete_folder(state: &AppState, folder_id: &str) -> Result<DeleteFolderOutcome, AppError> {
    let entry = find_entry(state, folder_id)?;
    recycle_path(state, &entry.path)?;
    state.remove_folder_cache(folder_id);
    state.events.publish(DomainEvent::FolderDeleted {
        folder_id: folder_id.to_string(),
    });
    state.events.publish(DomainEvent::FoldersChanged);
    state.emit_folder_updated(folder_id, "delete", None);
    Ok(DeleteFolderOutcome {
        folder_id: folder_id.to_string(),
        name: entry.name,
    })
}

/// Top-level directory entries of an EasyFolder (excluding `.easyfolder`).
pub fn list_directory_entries(folder: &Path) -> Vec<DirEntryInfo> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(folder) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for entry in rd.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if is_reserved_name(&file_name) {
            continue;
        }
        let path = entry.path();
        let kind = match entry.file_type() {
            Ok(ft) if ft.is_dir() => ItemKind::Folder,
            Ok(_) => {
                let lower = file_name.to_lowercase();
                if lower.ends_with(".lnk") || lower.ends_with(".url") {
                    ItemKind::Link
                } else {
                    ItemKind::File
                }
            }
            Err(_) => continue,
        };
        out.push(DirEntryInfo {
            file_name,
            path,
            kind,
        });
    }
    out
}

/// Validates a top-level item name inside an EasyFolder and returns its safe path.
pub fn item_path(state: &AppState, folder_id: &str, file_name: &str) -> Result<(FolderEntry, PathBuf, ItemKind), AppError> {
    if file_name.trim().is_empty()
        || file_name.contains(['/', '\\', '\0'])
        || file_name == "."
        || file_name == ".."
        || is_reserved_name(file_name)
    {
        return Err(AppError::not_found("item not found"));
    }
    let entry = find_entry(state, folder_id)?;
    let path = entry.path.join(file_name);
    if !path.exists() {
        return Err(AppError::not_found("item not found"));
    }
    let kind = classify_path(&path, file_name);
    Ok((entry, path, kind))
}

pub fn classify_path(path: &Path, file_name: &str) -> ItemKind {
    if path.is_dir() {
        ItemKind::Folder
    } else {
        let lower = file_name.to_lowercase();
        if lower.ends_with(".lnk") || lower.ends_with(".url") {
            ItemKind::Link
        } else {
            ItemKind::File
        }
    }
}

fn order_entries(entries: &mut Vec<DirEntryInfo>, order: &[String]) {
    let mut ordered = Vec::with_capacity(entries.len());
    for want in order {
        if let Some(pos) = entries
            .iter()
            .position(|e| e.file_name.eq_ignore_ascii_case(want.trim()))
        {
            ordered.push(entries.remove(pos));
        }
    }
    ordered.append(entries);
    *entries = ordered;
}

/// Persists `meta.json.itemOrder` after validating a permutation of current entry names.
pub fn reorder_items(
    state: &AppState,
    folder_id: &str,
    ordered_ids: &[String],
) -> Result<OkResponse, AppError> {
    let entry = find_entry(state, folder_id)?;
    let _lock = state.folder_lock(folder_id);
    let entries = list_directory_entries(&entry.path);
    if ordered_ids.len() != entries.len() {
        return Err(AppError::invalid_order("orderedIds length mismatch"));
    }
    let mut seen_lower: HashSet<String> = HashSet::with_capacity(ordered_ids.len());
    let mut actual: Vec<String> = Vec::with_capacity(ordered_ids.len());
    for id in ordered_ids {
        let lower = id.to_lowercase();
        if !seen_lower.insert(lower.clone()) {
            return Err(AppError::invalid_order("duplicate id in orderedIds"));
        }
        let Some(entry_info) = entries.iter().find(|e| e.file_name.to_lowercase() == lower) else {
            return Err(AppError::invalid_order("orderedIds does not match current entries"));
        };
        actual.push(entry_info.file_name.clone());
    }
    let mut updated = entry.clone();
    updated.meta.item_order = Some(actual);
    updated.meta.updated_at = now_iso_utc();
    meta::write_meta(&updated.path, &updated.meta)?;
    state.upsert_folder_cache(updated);
    state.events.publish(DomainEvent::ItemsChanged {
        folder_id: folder_id.to_string(),
    });
    state.emit_folder_updated(folder_id, "reorder", None);
    Ok(OkResponse::ok())
}

/// Debounced-by-caller popup size persistence into `meta.json.popup`.
pub fn set_popup_size(
    state: &AppState,
    folder_id: &str,
    width: f64,
    height: f64,
    work_area_width: f64,
    work_area_height: f64,
) -> Result<(), AppError> {
    if !width.is_finite() || !height.is_finite() {
        return Err(AppError::invalid_argument("popup size must be finite"));
    }
    let max_width = work_area_width.max(MIN_POPUP_WIDTH);
    let max_height = work_area_height.max(MIN_POPUP_HEIGHT);
    let clamped_width = width.clamp(MIN_POPUP_WIDTH, max_width);
    let clamped_height = height.clamp(MIN_POPUP_HEIGHT, max_height);
    let entry = find_entry(state, folder_id)?;
    let _lock = state.folder_lock(folder_id);
    let mut updated = entry.clone();
    updated.meta.popup = PopupSize {
        width: clamped_width,
        height: clamped_height,
    };
    updated.meta.updated_at = now_iso_utc();
    meta::write_meta(&updated.path, &updated.meta)?;
    state.upsert_folder_cache(updated);
    Ok(())
}

/// Optional crash-recovery fallback position (grid cell) stored in meta.json.
pub fn update_desktop_fallback(
    state: &AppState,
    folder_id: &str,
    fallback: DesktopFallback,
) -> Result<(), AppError> {
    let entry = find_entry(state, folder_id)?;
    let mut updated = entry.clone();
    updated.meta.desktop_fallback = Some(fallback);
    updated.meta.updated_at = now_iso_utc();
    meta::write_meta(&updated.path, &updated.meta)?;
    state.upsert_folder_cache(updated);
    Ok(())
}

/// Builds `FolderDetail` from the real directory: entries ordered by `itemOrder`
/// (then directory enumeration order), with status evaluated and icon URLs.
pub fn folder_detail(state: &AppState, folder_id: &str) -> Result<FolderDetail, AppError> {
    let entry = find_entry(state, folder_id)?;
    let mut entries = list_directory_entries(&entry.path);
    if let Some(order) = &entry.meta.item_order {
        order_entries(&mut entries, order);
    }
    let folder_path = entry.path.clone();
    let names: Vec<String> = entries.iter().map(|e| e.file_name.clone()).collect();
    // Inspect shortcuts on the COM STA pool (IShellLinkW parsing).
    let infos = inspect_entries_on_sta(state, &folder_path, &names);
    let mut items = Vec::with_capacity(entries.len());
    for (entry_info, info) in entries.iter().zip(infos.into_iter()) {
        items.push(crate::core::icons::build_item_view(
            state,
            folder_id,
            &entry_info.file_name,
            &entry_info.path,
            info,
        ));
    }
    Ok(FolderDetail {
        id: entry.id,
        name: entry.name,
        items,
        popup: entry.meta.popup,
        updated_at: entry.meta.updated_at,
    })
}

fn inspect_batch(
    folder: &Path,
    names: &[String],
    data_dir: &Path,
) -> Vec<crate::core::references::ItemInfo> {
    names
        .iter()
        .map(|name| {
            let path = folder.join(name);
            let info = crate::core::references::inspect_item_path(&path, name);
            crate::core::icons::ensure_icon_cache_on_sta(&path, info.kind, info.status, data_dir);
            info
        })
        .collect()
}

fn inspect_entries_on_sta(
    state: &AppState,
    folder_path: &Path,
    names: &[String],
) -> Vec<crate::core::references::ItemInfo> {
    let folder = folder_path.to_path_buf();
    let names_owned: Vec<String> = names.to_vec();
    let data_dir = state.data_dir.clone();
    if state.com.worker_count() > 0 && !crate::util::com::in_sta_worker() {
        let job = move || inspect_batch(&folder, &names_owned, &data_dir);
        if let Some(result) = state.com.execute(job) {
            return result;
        }
    }
    inspect_batch(folder_path, names, &state.data_dir)
}

/// Ensures the folder name is a valid Windows folder name (used by migration).
pub fn sanitize_folder_name(raw: &str, used_lower: &HashSet<String>) -> String {
    let trimmed = raw.trim().trim_end_matches([' ', '.']);
    if is_valid_windows_folder_name(trimmed) && !used_lower.contains(&trimmed.to_lowercase()) {
        return trimmed.to_string();
    }
    next_default_name(used_lower)
}

// =====================================================================================
// Desktop directory watcher (FindFirstChangeNotificationW + WaitForMultipleObjects)
// =====================================================================================

type ContentSignature = Vec<(String, u64, u64)>;

fn content_signature(folder: &Path) -> ContentSignature {
    let mut sig: Vec<(String, u64, u64)> = list_directory_entries(folder)
        .into_iter()
        .map(|e| {
            let md = std::fs::metadata(&e.path).ok();
            let len = md.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime = md
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (e.file_name.to_lowercase(), len, mtime)
        })
        .collect();
    sig.sort_by(|a, b| a.0.cmp(&b.0));
    sig
}

/// Watches the desktop + each EasyFolder folder; refreshes registry and broadcasts
/// external changes (new/renamed/deleted folders, content changes).
pub fn start_desktop_watcher(state: std::sync::Arc<AppState>) {
    if !state.mark_watcher_started() {
        return;
    }
    let spawn = std::thread::Builder::new()
        .name("ef-desktop-watch".to_string())
        .spawn(move || watcher_loop(state));
    if let Err(e) = spawn {
        log::error!("failed to spawn desktop watcher: {e}");
    }
}

fn watcher_loop(state: std::sync::Arc<AppState>) {
    use windows::Win32::Foundation::{HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{
        FindCloseChangeNotification, FindFirstChangeNotificationW, FILE_NOTIFY_CHANGE_ATTRIBUTES,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE,
    };
    use windows::Win32::System::Threading::WaitForMultipleObjects;

    let filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    let mut signatures: HashMap<String, ContentSignature> = HashMap::new();
    if let Some(first) = watcher_scan_once(&state, &mut signatures, true) {
        let _ = first;
    }

    loop {
        // Rebuild watch handles from the current registry snapshot.
        let desktop = state.desktop_dir.clone();
        let mut handles: Vec<HANDLE> = Vec::new();
        let mut watched_ids: Vec<String> = vec![String::new()]; // index 0 = desktop
        if let Ok(h) = unsafe { FindFirstChangeNotificationW(&windows::core::HSTRING::from(desktop.to_string_lossy().into_owned()), false, filter) } {
            handles.push(h);
        } else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let entries = state.folder_cache_snapshot();
        for entry in &entries {
            if handles.len() >= 60 {
                break;
            }
            let hpath = windows::core::HSTRING::from(entry.path.to_string_lossy().into_owned());
            if let Ok(h) = unsafe { FindFirstChangeNotificationW(&hpath, false, filter) } {
                handles.push(h);
                watched_ids.push(entry.id.clone());
            }
        }
        let _ = &watched_ids;

        let wait = unsafe { WaitForMultipleObjects(&handles, false, 5000) };
        let timeout = wait == WAIT_TIMEOUT;
        for h in &handles {
            let _ = unsafe { FindCloseChangeNotification(*h) };
        }
        if !timeout && wait != WAIT_EVENT(0xFFFF_FFFF) {
            // Debounce a little so Explorer finishes its filesystem operation.
            std::thread::sleep(Duration::from_millis(180));
            let _ = watcher_scan_once(&state, &mut signatures, false);
            let _ = WAIT_OBJECT_0;
        }
        // On timeout there was no filesystem change: loop only refreshes handles
        // (covers folders created internally without a desktop-level notification).
        if state.is_shutting_down() {
            break;
        }
    }
}

fn watcher_scan_once(
    state: &AppState,
    signatures: &mut HashMap<String, ContentSignature>,
    initial: bool,
) -> Option<()> {
    let old_entries = state.folder_cache_snapshot();
    let old_by_id: HashMap<String, FolderEntry> =
        old_entries.into_iter().map(|e| (e.id.clone(), e)).collect();
    let new_entries = rescan_folders(state);
    let new_by_id: HashMap<String, FolderEntry> =
        new_entries.iter().cloned().map(|e| (e.id.clone(), e)).collect();

    if initial {
        for entry in &new_entries {
            signatures.insert(entry.id.clone(), content_signature(&entry.path));
        }
        return Some(());
    }

    let mut folders_changed = false;

    // Removed folders (external delete or moved off the desktop).
    for (id, _old) in &old_by_id {
        if !new_by_id.contains_key(id) {
            folders_changed = true;
            signatures.remove(id);
            state.events.publish(DomainEvent::FolderDeleted {
                folder_id: id.clone(),
            });
            state.emit_folder_updated(id, "delete", None);
        }
    }

    // Added / renamed folders.
    for entry in &new_entries {
        match old_by_id.get(&entry.id) {
            None => {
                folders_changed = true;
                // Externally created EasyFolder: apply/remove the custom folder icon.
                let enabled = state.store.snapshot().settings.custom_folder_icon;
                if let Err(e) =
                    crate::core::folder_icon::apply_for_enabled(&entry.path, enabled)
                {
                    log::warn!(
                        "folder icon: sync failed for '{}': {e}",
                        entry.path.display()
                    );
                }
                state.events.publish(DomainEvent::FoldersChanged);
            }
            Some(old) if old.name != entry.name || old.path != entry.path => {
                folders_changed = true;
                state.events.publish(DomainEvent::FolderRenamed {
                    folder_id: entry.id.clone(),
                    name: entry.name.clone(),
                });
                state.events.publish(DomainEvent::FoldersChanged);
                state.emit_folder_updated(&entry.id, "rename", None);
            }
            _ => {}
        }
    }

    // Content changes inside each EasyFolder folder.
    for entry in &new_entries {
        let sig = content_signature(&entry.path);
        match signatures.get(&entry.id) {
            Some(prev) if *prev == sig => {}
            Some(_) => {
                signatures.insert(entry.id.clone(), sig);
                state.events.publish(DomainEvent::ItemsChanged {
                    folder_id: entry.id.clone(),
                });
                state.emit_folder_updated(&entry.id, "external", None);
            }
            None => {
                signatures.insert(entry.id.clone(), sig);
            }
        }
    }

    if folders_changed {
        log::debug!("desktop watcher: folder list changed ({} folders)", new_entries.len());
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::EventBus;
    use crate::core::store::ConfigStore;
    use crate::core::test_support::{temp_state, write_text_file};
    use crate::util::com::StaPool;
    use std::sync::Arc;

    #[test]
    fn scan_and_create_default_names_use_windows_style() {
        let (dir, state) = temp_state();
        assert!(scan_folders(&state.desktop_dir).is_empty());
        let f1 = create_folder(&state).unwrap();
        assert_eq!(f1.name, "新建文件夹");
        assert!(f1.path.join(".easyfolder").join("meta.json").is_file());
        assert!(state.folder_cache_get(&f1.id).is_some());
        let f2 = create_folder(&state).unwrap();
        assert_eq!(f2.name, "新建文件夹 (2)");
        let f3 = create_folder(&state).unwrap();
        assert_eq!(f3.name, "新建文件夹 (3)");
        // Desktop file with same default name forces suffix even if not EasyFolder.
        let _ = dir;
        let mut used = desktop_names_lower(&state.desktop_dir, None);
        used.insert("新建文件夹".into());
        used.insert("新建文件夹 (2)".into());
        used.insert("新建文件夹 (3)".into());
        assert_eq!(next_default_name(&used), "新建文件夹 (4)");
    }

    #[test]
    fn new_folder_gets_custom_icon_and_desktop_ini_is_not_an_item() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        assert!(folder.path.join("desktop.ini").is_file());
        assert!(folder.path.join(".easyfolder").join("easyfolder.ico").is_file());
        // desktop.ini must never show up as a popup item / content signature entry.
        let entries = list_directory_entries(&folder.path);
        assert!(!entries
            .iter()
            .any(|e| e.file_name.eq_ignore_ascii_case("desktop.ini")));
        // Turning the setting off removes our desktop.ini/icon again.
        let removed = crate::core::folder_icon::apply_for_enabled(&folder.path, false).unwrap();
        assert!(removed);
        assert!(!folder.path.join("desktop.ini").exists());
        assert!(!folder.path.join(".easyfolder").join("easyfolder.ico").exists());
    }

    #[test]
    fn corrupt_and_plain_folders_are_ignored_by_scan() {
        let (_dir, state) = temp_state();
        std::fs::create_dir_all(state.desktop_dir.join("普通文件夹")).unwrap();
        let bad = state.desktop_dir.join("坏元数据");
        std::fs::create_dir_all(bad.join(".easyfolder")).unwrap();
        std::fs::write(bad.join(".easyfolder").join("meta.json"), "not json").unwrap();
        let entries = rescan_folders(&state);
        assert!(entries.is_empty());
        assert!(bad.exists(), "corrupt metadata folder must not be deleted");
    }

    #[test]
    fn rename_validates_windows_rules_and_renames_directory() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        let id = folder.id.clone();

        for bad in ["", "   ", "CON", "a/b", "abc.", "a".repeat(25).as_str()] {
            let err = rename_folder(&state, &id, bad).unwrap_err();
            assert_eq!(err.code, crate::core::errors::codes::INVALID_NAME, "bad={bad:?}");
        }
        let ok24 = "字".repeat(24);
        let res = rename_folder(&state, &id, &ok24).unwrap();
        assert_eq!(res.name, ok24);
        assert!(state.desktop_dir.join(&ok24).is_dir());
        assert!(!state.desktop_dir.join("新建文件夹").exists());
        // metadata id preserved
        let entry = find_entry(&state, &id).unwrap();
        assert_eq!(entry.id, id);
        assert_eq!(entry.name, ok24);

        // Duplicate against another desktop item (plain file included).
        write_text_file(&state.desktop_dir.join("占用项.txt"), "x");
        let err = rename_folder(&state, &id, "占用项.txt").unwrap_err();
        assert_eq!(err.code, crate::core::errors::codes::DUPLICATE_NAME);
        // Same name (after trim) is a no-op.
        let same = rename_folder(&state, &id, &format!("  {ok24}  ")).unwrap();
        assert_eq!(same.name, ok24);
        // Case-only rename works.
        let f2 = create_folder(&state).unwrap();
        let upper = "ToolBox";
        rename_folder(&state, &f2.id, upper).unwrap();
        let res = rename_folder(&state, &f2.id, "toolbox").unwrap();
        assert_eq!(res.name, "toolbox");
        assert!(state.desktop_dir.join("toolbox").is_dir());
        let err = rename_folder(&state, "missing", "x").unwrap_err();
        assert_eq!(err.code, crate::core::errors::codes::NOT_FOUND);
    }

    #[test]
    fn delete_uses_recycle_hook_and_removes_from_registry() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        let recycled = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        let rec = Arc::clone(&recycled);
        let trash_dir = _dir.path().join("trash");
        std::fs::create_dir_all(&trash_dir).unwrap();
        state.set_recycle_hook(Arc::new(move |path: &Path| {
            rec.lock().unwrap().push(path.to_path_buf());
            let trash = trash_dir.join(format!("recycled-{}", Uuid::new_v4()));
            std::fs::rename(path, trash).map_err(|e| AppError::io("mock recycle", &e))
        }));
        let outcome = delete_folder(&state, &folder.id).unwrap();
        assert_eq!(outcome.name, "新建文件夹");
        assert_eq!(recycled.lock().unwrap().len(), 1);
        assert!(state.folder_cache_get(&folder.id).is_none());
        assert!(!state.desktop_dir.join("新建文件夹").exists());
        let err = delete_folder(&state, &folder.id).unwrap_err();
        assert_eq!(err.code, crate::core::errors::codes::NOT_FOUND);
    }

    #[test]
    fn first_run_creates_only_when_no_folders_and_marks_flags() {
        let (_dir, state) = temp_state();
        let outcome = ensure_first_run_folder(&state, FirstRunMode::Interactive).unwrap();
        assert!(outcome.created);
        assert!(outcome.show_onboarding);
        assert!(state.store.snapshot().settings.first_run_done);
        assert!(state.store.snapshot().settings.onboarding_done);
        let again = ensure_first_run_folder(&state, FirstRunMode::Interactive).unwrap();
        assert!(!again.created);
        assert!(!again.show_onboarding);

        let (_dir2, state2) = temp_state();
        let outcome = ensure_first_run_folder(&state2, FirstRunMode::Autostart).unwrap();
        assert!(outcome.created);
        assert!(!outcome.show_onboarding);
    }

    #[test]
    fn existing_folders_are_discovered_on_scan_and_rescan_keeps_meta() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        let id = folder.id.clone();
        let entry = meta::read_meta(&state.desktop_dir.join("新建文件夹")).unwrap();
        assert_eq!(entry.id, id);

        // Fresh state over the same desktop discovers it.
        let data2 = tempfile::tempdir().unwrap();
        let load = ConfigStore::load(data2.path()).unwrap();
        let state2 = Arc::new(AppState::new(
            Arc::new(load.store),
            EventBus::new(),
            StaPool::new(1),
            data2.path().to_path_buf(),
            state.desktop_dir.clone(),
            load.recovery_notice,
            false,
            false,
            false,
        ));
        let entries = rescan_folders(&state2);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, id);
    }

    #[test]
    fn folder_detail_lists_real_entries_and_order() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        write_text_file(&folder.path.join("a.txt"), "hello");
        std::fs::create_dir_all(folder.path.join("子目录")).unwrap();
        let detail = folder_detail(&state, &folder.id).unwrap();
        assert_eq!(detail.name, "新建文件夹");
        let names: HashSet<String> = detail.items.iter().map(|i| i.file_name.clone()).collect();
        assert!(names.contains("a.txt"));
        assert!(names.contains("子目录"));
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case(".easyfolder")));
        let txt = detail.items.iter().find(|i| i.file_name == "a.txt").unwrap();
        assert_eq!(txt.kind, ItemKind::File);
        assert_eq!(txt.status, ItemStatus::Ok);
        let sub = detail.items.iter().find(|i| i.file_name == "子目录").unwrap();
        assert_eq!(sub.kind, ItemKind::Folder);

        let ids: Vec<String> = detail.items.iter().map(|i| i.id.clone()).collect();
        let mut rev = ids.clone();
        rev.reverse();
        reorder_items(&state, &folder.id, &rev).unwrap();
        let detail2 = folder_detail(&state, &folder.id).unwrap();
        let ids2: Vec<String> = detail2.items.iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids2, rev);
        let bad = reorder_items(&state, &folder.id, &[ids[0].clone()]).unwrap_err();
        assert_eq!(bad.code, crate::core::errors::codes::INVALID_ORDER);
    }

    #[test]
    fn popup_size_is_clamped_and_persisted_to_meta() {
        let (_dir, state) = temp_state();
        let folder = create_folder(&state).unwrap();
        set_popup_size(&state, &folder.id, 100.0, 100.0, 1920.0, 1040.0).unwrap();
        let meta = meta::read_meta(&folder.path).unwrap();
        assert_eq!((meta.popup.width, meta.popup.height), (320.0, 260.0));
        set_popup_size(&state, &folder.id, 5000.0, 5000.0, 1920.0, 1040.0).unwrap();
        let meta = meta::read_meta(&folder.path).unwrap();
        assert_eq!((meta.popup.width, meta.popup.height), (1920.0, 1040.0));
        let nf = set_popup_size(&state, "missing", 400.0, 340.0, 1920.0, 1040.0).unwrap_err();
        assert_eq!(nf.code, crate::core::errors::codes::NOT_FOUND);
    }

    #[test]
    fn watcher_scan_detects_external_add_rename_delete_and_content() {
        let (_dir, state) = temp_state();
        let mut sig: HashMap<String, ContentSignature> = HashMap::new();
        let mut rx = state.events.subscribe();
        watcher_scan_once(&state, &mut sig, true);

        // External add (folder + meta created outside the app registry).
        let ext_dir = state.desktop_dir.join("外部文件夹");
        std::fs::create_dir_all(&ext_dir).unwrap();
        let id = Uuid::new_v4().to_string();
        let m = FolderMeta::new(id.clone(), now_iso_utc());
        meta::create_meta_dir(&ext_dir, &m).unwrap();
        watcher_scan_once(&state, &mut sig, false);
        assert_eq!(find_entry(&state, &id).unwrap().name, "外部文件夹");
        let mut saw_folders_changed = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, DomainEvent::FoldersChanged) {
                saw_folders_changed = true;
            }
        }
        assert!(saw_folders_changed, "external add should publish FoldersChanged");

        // Content change inside the folder -> ItemsChanged + folder:updated external.
        write_text_file(&ext_dir.join("a.txt"), "hi");
        watcher_scan_once(&state, &mut sig, false);
        let mut saw_items = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, DomainEvent::ItemsChanged { folder_id } if folder_id == id) {
                saw_items = true;
            }
        }
        assert!(saw_items, "external content change should publish ItemsChanged");

        // External rename.
        let renamed = state.desktop_dir.join("外部改名");
        std::fs::rename(&ext_dir, &renamed).unwrap();
        watcher_scan_once(&state, &mut sig, false);
        assert_eq!(find_entry(&state, &id).unwrap().name, "外部改名");
        let mut saw_renamed = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, DomainEvent::FolderRenamed { folder_id, name } if folder_id == id && name == "外部改名") {
                saw_renamed = true;
            }
        }
        assert!(saw_renamed, "external rename should publish FolderRenamed");

        // External delete.
        std::fs::remove_dir_all(&renamed).unwrap();
        watcher_scan_once(&state, &mut sig, false);
        assert!(state.folder_cache_get(&id).is_none());
        let mut saw_deleted = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, DomainEvent::FolderDeleted { folder_id } if folder_id == id) {
                saw_deleted = true;
            }
        }
        assert!(saw_deleted, "external delete should publish FolderDeleted");
    }
}
