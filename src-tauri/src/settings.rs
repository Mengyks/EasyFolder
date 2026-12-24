//! Global application settings service: validation, persistence, folder-icon
//! side effects and change notifications (docs/02 §5.2 / §7.2–§7.3).

use crate::core::errors::AppError;
use crate::core::events::DomainEvent;
use crate::core::folder_icon;
use crate::core::folders;
use crate::core::model::*;
use crate::state::AppState;
use std::sync::Arc;

/// Applies the custom-icon setting to every known EasyFolder folder.
/// Returns `(changed, failed)`.
pub fn sync_all_folder_icons(state: &AppState, enabled: bool) -> (usize, usize) {
    let mut changed = 0usize;
    let mut failed = 0usize;
    for folder in folders::list_folders(state) {
        match folder_icon::apply_for_enabled(&folder.path, enabled) {
            Ok(true) => {
                changed += 1;
                log::debug!(
                    "folder icon: {} for '{}'",
                    if enabled { "applied" } else { "removed" },
                    folder.path.display()
                );
            }
            Ok(false) => {}
            Err(e) => {
                failed += 1;
                log::warn!(
                    "folder icon: failed for '{}': {e}",
                    folder.path.display()
                );
            }
        }
    }
    (changed, failed)
}

/// Startup: makes every existing EasyFolder match `settings.customFolderIcon`.
pub fn apply_folder_icons_on_startup(state: &AppState) {
    let enabled = state.store.snapshot().settings.custom_folder_icon;
    let (changed, failed) = sync_all_folder_icons(state, enabled);
    if changed > 0 || failed > 0 {
        log::info!(
            "folder icon: startup sync enabled={enabled} changed={changed} failed={failed}"
        );
    }
}

fn broadcast(state: &AppState) {
    let snapshot = state.store.snapshot();
    state.events.publish(DomainEvent::SettingsChanged {
        tiles_visible: snapshot.settings.tiles_visible,
        autostart: snapshot.settings.autostart,
    });
    state.notify_settings_changed();
}

/// Applies a partial settings update (all fields optional). Invalid values are
/// clamped; autostart is written to the registry before persisting; the custom
/// folder icon setting is propagated to all existing EasyFolder folders.
pub fn update_settings(
    state: &Arc<AppState>,
    patch: SettingsPatch,
) -> Result<AppSettings, AppError> {
    let before = state.store.snapshot().settings;

    if let Some(enabled) = patch.autostart {
        crate::autostart::set_enabled(enabled)?;
    }
    let mut grid_clamped = false;
    state.store.update_immediate(|cfg| {
        if let Some(autostart) = patch.autostart {
            cfg.settings.autostart = autostart;
        }
        if let Some(theme) = patch.theme {
            cfg.settings.theme = theme;
        }
        if let Some(corners) = patch.popup_corners {
            cfg.settings.popup_corners = corners;
        }
        if let Some(size) = patch.grid_icon_size {
            let clamped = clamp_grid_icon_size(size);
            grid_clamped = clamped != size;
            cfg.settings.grid_icon_size = clamped;
        }
        if let Some(custom) = patch.custom_folder_icon {
            cfg.settings.custom_folder_icon = custom;
        }
        Ok(())
    })?;
    let settings = state.store.snapshot().settings;
    if grid_clamped {
        log::debug!(
            "settings: gridIconSize clamped to {}..{}",
            MIN_GRID_ICON_SIZE,
            MAX_GRID_ICON_SIZE
        );
    }

    if patch.custom_folder_icon.is_some() || settings.custom_folder_icon != before.custom_folder_icon {
        let enabled = settings.custom_folder_icon;
        let (changed, failed) = sync_all_folder_icons(state, enabled);
        log::info!(
            "settings: customFolderIcon={enabled} applied changed={changed} failed={failed}"
        );
    }

    broadcast(state);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_settings_clamps_icon_size_and_persists() {
        let (_dir, state) = crate::core::test_support::temp_state();
        let state = Arc::new(state);
        let updated = update_settings(
            &state,
            SettingsPatch {
                theme: Some(UiTheme::Depth),
                popup_corners: Some(PopupCorners::Square),
                grid_icon_size: Some(999),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.theme, UiTheme::Depth);
        assert_eq!(updated.popup_corners, PopupCorners::Square);
        assert_eq!(updated.grid_icon_size, MAX_GRID_ICON_SIZE);
        let on_disk = state.store.snapshot().settings;
        assert_eq!(on_disk.theme, UiTheme::Depth);
        assert_eq!(on_disk.grid_icon_size, MAX_GRID_ICON_SIZE);
    }

    #[test]
    fn custom_folder_icon_toggle_updates_existing_folders() {
        let (_dir, state) = crate::core::test_support::temp_state();
        let state = Arc::new(state);
        // temp_state config defaults customFolderIcon=true; create folder with icon.
        let folder = folders::create_folder(&state).unwrap();
        assert!(folder.path.join("desktop.ini").is_file());
        let updated = update_settings(
            &state,
            SettingsPatch {
                custom_folder_icon: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!updated.custom_folder_icon);
        assert!(!folder.path.join("desktop.ini").exists());
        assert!(!folder.path.join(".easyfolder").join("easyfolder.ico").exists());
        update_settings(
            &state,
            SettingsPatch {
                custom_folder_icon: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(folder.path.join("desktop.ini").is_file());
        assert!(folder.path.join(".easyfolder").join("easyfolder.ico").is_file());
    }
}
