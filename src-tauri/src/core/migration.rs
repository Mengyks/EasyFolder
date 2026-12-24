//! Legacy v1 (`folders/items` reference model) migration into real desktop
//! folders + shortcuts (docs/01 §6.4, docs/02 §5.2).
//!
//! Old `config.json` was already backed up as `config.legacy.json` by
//! `ConfigStore::load`; this module creates the desktop folders and shortcuts.
//! Unmigratable items are logged and counted (backup is never deleted).

use crate::core::config::{is_valid_windows_folder_name, next_default_name};
use crate::core::errors::AppError;
use crate::core::events::DomainEvent;
use crate::core::folders;
use crate::core::legacy::{LegacyConfigV1, LegacyItemRef};
use crate::core::meta;
use crate::core::model::*;
use crate::core::references::create_lnk_file;
use crate::core::validate::safe_join;
use crate::state::AppState;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated_folders: usize,
    pub migrated_items: usize,
    pub failed_folders: usize,
    pub failed_items: usize,
}

fn unique_folder_name(raw: &str, used: &mut HashSet<String>) -> String {
    let base = raw.trim().trim_end_matches([' ', '.']).to_string();
    if base.is_empty() || !is_valid_windows_folder_name(&base) {
        return next_default_name(&*used);
    }
    if !used.contains(&base.to_lowercase()) {
        used.insert(base.to_lowercase());
        return base;
    }
    let mut n = 2u64;
    loop {
        let candidate = format!("{base} ({n})");
        if is_valid_windows_folder_name(&candidate) && !used.contains(&candidate.to_lowercase()) {
            used.insert(candidate.to_lowercase());
            return candidate;
        }
        n += 1;
    }
}

fn sanitize_file_stem(raw: &str) -> String {
    let mut out: String = raw
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    out = out.trim().trim_end_matches([' ', '.']).to_string();
    if out.is_empty() {
        out = "快捷方式".to_string();
    }
    // Avoid reserved device names for the stem.
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
    if reserved.iter().any(|r| out.eq_ignore_ascii_case(r)) {
        out.push('_');
    }
    out
}

fn unique_file_name(used: &mut HashSet<String>, desired: &str) -> String {
    if !used.contains(&desired.to_lowercase()) {
        used.insert(desired.to_lowercase());
        return desired.to_string();
    }
    let (stem, ext) = match desired.rfind('.') {
        Some(pos) if pos > 0 => (desired[..pos].to_string(), desired[pos + 1..].to_string()),
        _ => (desired.to_string(), String::new()),
    };
    let mut n = 2u64;
    loop {
        let cand = if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        if !used.contains(&cand.to_lowercase()) {
            used.insert(cand.to_lowercase());
            return cand;
        }
        n += 1;
    }
}

fn new_folder_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if uuid::Uuid::parse_str(trimmed).is_ok() {
        trimmed.to_string()
    } else {
        uuid::Uuid::new_v4().to_string()
    }
}

fn copy_old_cache(data_dir: &Path, item: &LegacyItemRef) -> Option<(PathBuf, String)> {
    if let Some(rel) = item.cache_file.as_deref() {
        if let Some(path) = safe_join(data_dir, rel) {
            if path.is_file() {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .filter(|e| e == "lnk" || e == "url")
                    .unwrap_or_else(|| "lnk".to_string());
                return Some((path, ext));
            }
        }
    }
    if let Some(origin) = item.origin_path.as_deref() {
        let path = PathBuf::from(origin);
        if path.is_file() {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .filter(|e| e == "lnk" || e == "url")
                .unwrap_or_else(|| "lnk".to_string());
            return Some((path, ext));
        }
    }
    None
}

fn create_lnk_via_com(state: &AppState, dest: &Path, target: &Path) -> Result<(), AppError> {
    let dest_owned = dest.to_path_buf();
    let target_owned = target.to_path_buf();
    if state.com.worker_count() > 0 && !crate::util::com::in_sta_worker() {
        state
            .com
            .execute(move || create_lnk_file(&dest_owned, &target_owned))
            .unwrap_or_else(|| Err(AppError::internal("COM STA pool unavailable")))
    } else {
        create_lnk_file(dest, target)
    }
}

fn migrate_item(
    state: &AppState,
    folder: &FolderEntry,
    used_names: &mut HashSet<String>,
    item: &LegacyItemRef,
) -> bool {
    let kind = item.kind.unwrap_or(ItemKind::Link);
    match kind {
        ItemKind::Link => {
            let Some((source, ext)) = copy_old_cache(&state.data_dir, item) else {
                log::warn!(
                    "migration: link item {:?} in '{}' has no cache/origin shortcut",
                    item.display_name,
                    folder.name
                );
                return false;
            };
            let stem = if item.display_name.trim().is_empty() {
                source
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "快捷方式".into())
            } else {
                sanitize_file_stem(&item.display_name)
            };
            let desired = format!("{stem}.{ext}");
            let name = unique_file_name(used_names, &desired);
            let dest = folder.path.join(&name);
            match std::fs::copy(&source, &dest) {
                Ok(_) => true,
                Err(e) => {
                    log::warn!("migration: copy shortcut for '{}' failed: {e}", item.display_name);
                    false
                }
            }
        }
        ItemKind::File | ItemKind::Folder => {
            let Some(target_str) = item.target_path.as_deref().filter(|s| !s.trim().is_empty()) else {
                log::warn!(
                    "migration: {} item '{}' has no targetPath",
                    if kind == ItemKind::File { "file" } else { "folder" },
                    item.display_name
                );
                return false;
            };
            let target = PathBuf::from(target_str);
            let stem = if item.display_name.trim().is_empty() {
                target
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "快捷方式".into())
            } else {
                sanitize_file_stem(&item.display_name)
            };
            let stem = stem
                .strip_suffix(".lnk")
                .map(|s| s.to_string())
                .unwrap_or(stem);
            let desired = format!("{stem}.lnk");
            let name = unique_file_name(used_names, &desired);
            let dest = folder.path.join(&name);
            match create_lnk_via_com(state, &dest, &target) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!(
                        "migration: create shortcut for '{}' failed: {e}",
                        item.display_name
                    );
                    let _ = std::fs::remove_file(&dest);
                    false
                }
            }
        }
        ItemKind::ShellApp => {
            // v1.1 shellApp items are deferred; retain config.legacy.json backup.
            log::warn!(
                "migration: shellApp item '{}' skipped (v1.1 app picker not implemented)",
                item.display_name
            );
            false
        }
    }
}

/// Migrates legacy v1 folders/items into real desktop folders + shortcuts.
pub fn migrate_legacy(state: &AppState, legacy: &LegacyConfigV1) -> MigrationReport {
    let mut report = MigrationReport::default();
    let _ = std::fs::create_dir_all(&state.desktop_dir);
    let mut used_folders = folders::desktop_names_lower(&state.desktop_dir, None);

    for old in &legacy.folders {
        let name = unique_folder_name(&old.name, &mut used_folders);
        let popup = if old.popup.width.is_finite()
            && old.popup.height.is_finite()
            && old.popup.width > 0.0
            && old.popup.height > 0.0
        {
            old.popup
        } else {
            PopupSize::default()
        };
        let id = new_folder_id(&old.id);
        if state.folder_cache_get(&id).is_some() {
            log::warn!("migration: folder id {id} already exists; skipping legacy folder '{}'", old.name);
            report.failed_folders += 1;
            report.failed_items += old.items.len();
            continue;
        }
        let folder = match folders::create_real_folder(
            state,
            &name,
            Some(id),
            popup,
            Some(old.created_at.clone()).filter(|s| !s.is_empty()),
        ) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("migration: failed to create folder '{}': {e}", old.name);
                report.failed_folders += 1;
                report.failed_items += old.items.len();
                continue;
            }
        };
        state.upsert_folder_cache(folder.clone());
        report.migrated_folders += 1;

        let mut used_names: HashSet<String> = std::fs::read_dir(&folder.path)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_lowercase())
                    .collect()
            })
            .unwrap_or_default();

        for item in &old.items {
            if migrate_item(state, &folder, &mut used_names, item) {
                report.migrated_items += 1;
            } else {
                report.failed_items += 1;
            }
        }

        let mut updated = folder.clone();
        updated.meta.updated_at = crate::util::time::now_iso_utc();
        if let Err(e) = meta::write_meta(&updated.path, &updated.meta) {
            log::warn!("migration: failed to finalize meta for '{}': {e}", updated.name);
        }
        state.upsert_folder_cache(updated);
    }

    if report.migrated_folders > 0 {
        state.events.publish(DomainEvent::FoldersChanged);
    }
    if report.failed_folders > 0 || report.failed_items > 0 {
        state.mark_migration_partial();
        log::warn!(
            "migration finished with failures: folders ok={} failed={}, items ok={} failed={} (backup kept in config.legacy.json)",
            report.migrated_folders,
            report.failed_folders,
            report.migrated_items,
            report.failed_items
        );
    } else {
        log::info!(
            "migration finished: {} folder(s), {} item(s)",
            report.migrated_folders,
            report.migrated_items
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_support::{create_lnk, temp_state, write_text_file};

    #[test]
    fn migration_creates_real_folders_and_shortcuts() {
        let (dir, state) = temp_state();
        // Old cache shortcut in data_dir/links.
        let target = dir.path().join("old-target.txt");
        write_text_file(&target, "data");
        let cache_rel = "links\\old.lnk";
        create_lnk(&state.data_dir.join(cache_rel), target.to_str().unwrap(), Some("--a"), None);

        let legacy = LegacyConfigV1 {
            version: 1,
            settings: Default::default(),
            folders: vec![
                crate::core::legacy::LegacyFolder {
                    id: "11111111-1111-4111-8111-111111111111".into(),
                    name: "开发工具".into(),
                    popup: PopupSize { width: 420.0, height: 360.0 },
                    items: vec![
                        LegacyItemRef {
                            kind: Some(ItemKind::Link),
                            display_name: "记事本".into(),
                            cache_file: Some(cache_rel.into()),
                            ..Default::default()
                        },
                        LegacyItemRef {
                            kind: Some(ItemKind::File),
                            display_name: "需求.pdf".into(),
                            target_path: Some("C:\\Docs\\需求.pdf".into()),
                            ..Default::default()
                        },
                        LegacyItemRef {
                            kind: Some(ItemKind::Folder),
                            display_name: "资料".into(),
                            target_path: Some("C:\\Docs\\资料".into()),
                            ..Default::default()
                        },
                        LegacyItemRef {
                            kind: Some(ItemKind::ShellApp),
                            display_name: "计算器".into(),
                            app_id: Some("Calc!App".into()),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
            ],
        };

        let report = migrate_legacy(&state, &legacy);
        assert_eq!(report.migrated_folders, 1);
        assert_eq!(report.migrated_items, 3);
        assert_eq!(report.failed_items, 1);
        assert!(state.is_migration_partial());

        let folder = state
            .folder_cache_get("11111111-1111-4111-8111-111111111111")
            .expect("migrated folder registered");
        assert_eq!(folder.name, "开发工具");
        assert_eq!((folder.meta.popup.width, folder.meta.popup.height), (420.0, 360.0));
        assert!(folder.path.join("记事本.lnk").is_file());
        assert!(folder.path.join("需求.pdf.lnk").is_file());
        assert!(folder.path.join("资料.lnk").is_file());
        let scan = crate::core::references::scan_lnk(&folder.path.join("记事本.lnk")).unwrap();
        assert_eq!(scan.meta.arguments.as_deref(), Some("--a"));
    }

    #[test]
    fn migration_handles_name_conflicts_and_existing_desktop_items() {
        let (_dir, state) = temp_state();
        write_text_file(&state.desktop_dir.join("开发工具"), "plain file occupying name");
        let legacy = LegacyConfigV1 {
            version: 1,
            settings: Default::default(),
            folders: vec![crate::core::legacy::LegacyFolder {
                id: "22222222-2222-4222-8222-222222222222".into(),
                name: "开发工具".into(),
                items: vec![],
                ..Default::default()
            }],
        };
        let report = migrate_legacy(&state, &legacy);
        assert_eq!(report.migrated_folders, 1);
        let folder = state.folder_cache_get("22222222-2222-4222-8222-222222222222").unwrap();
        assert_eq!(folder.name, "开发工具 (2)");
        assert!(folder.path.is_dir());
    }
}
