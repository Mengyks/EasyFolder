//! M4 system tray, autostart menu and coordinated quit (docs/07 §3 / §4 / §7).

use crate::copy;
use crate::core::events::DomainEvent;
use crate::core::folders;
use crate::state::AppState;
use crate::windows::labels;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

const TRAY_ID: &str = "easyfolder-tray";
const MENU_NEW_FOLDER: &str = "tray:new-folder";
const MENU_SHOW_TILES: &str = "tray:show-tiles";
const MENU_AUTOSTART: &str = "tray:autostart";
const MENU_SETTINGS: &str = "tray:settings";
const MENU_QUIT: &str = "tray:quit";
/// Guards against a left double-click toggling twice (Windows sends Click Up twice).
const LEFT_CLICK_DEBOUNCE: Duration = Duration::from_millis(250);

pub struct TrayController {
    show_tiles_item: CheckMenuItem<Wry>,
    autostart_item: CheckMenuItem<Wry>,
    tray: Mutex<Option<TrayIcon<Wry>>>,
    last_left_toggle: Mutex<Option<Instant>>,
}

impl TrayController {
    pub fn set_tiles_checked(&self, checked: bool) {
        if let Err(e) = self.show_tiles_item.set_checked(checked) {
            log::warn!("tray: set_checked(show_tiles={checked}) failed: {e}");
        }
    }

    pub fn set_autostart_checked(&self, checked: bool) {
        if let Err(e) = self.autostart_item.set_checked(checked) {
            log::warn!("tray: set_checked(autostart={checked}) failed: {e}");
        }
    }

    fn allow_left_toggle(&self) -> bool {
        let mut last = self
            .last_left_toggle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(prev) = *last {
            if now.duration_since(prev) < LEFT_CLICK_DEBOUNCE {
                return false;
            }
        }
        *last = Some(now);
        true
    }

    /// Quit path: hides the tray icon immediately.
    pub fn remove_tray(&self) {
        if let Some(tray) = self.tray.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if let Err(e) = tray.set_visible(false) {
                log::warn!("tray: set_visible(false) failed: {e}");
            }
        }
    }
}

/// Creates the full 6-item tray menu, left-click tile toggle, and settings sync listener.
pub fn setup(app: &AppHandle, state: &Arc<AppState>) -> tauri::Result<()> {
    let snapshot = state.store.snapshot();
    let tiles_visible = snapshot.settings.tiles_visible;
    let autostart = snapshot.settings.autostart;

    let new_folder_item = MenuItem::with_id(
        app,
        MENU_NEW_FOLDER,
        copy::TRAY_NEW_FOLDER,
        true,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let show_tiles_item = CheckMenuItem::with_id(
        app,
        MENU_SHOW_TILES,
        copy::TRAY_SHOW_TILES,
        true,
        tiles_visible,
        None::<&str>,
    )?;
    let autostart_item = CheckMenuItem::with_id(
        app,
        MENU_AUTOSTART,
        copy::TRAY_AUTOSTART,
        true,
        autostart,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let settings_item = MenuItem::with_id(
        app,
        MENU_SETTINGS,
        copy::TRAY_SETTINGS,
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, copy::TRAY_QUIT, true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &new_folder_item,
            &sep1,
            &show_tiles_item,
            &autostart_item,
            &settings_item,
            &sep2,
            &quit_item,
        ],
    )?;

    let menu_state = Arc::clone(state);
    let tray_state = Arc::clone(state);
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(copy::TRAY_TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| {
            let id = event.id().as_ref();
            log::debug!("tray: menu event '{id}'");
            match id {
                MENU_NEW_FOLDER => handle_new_folder(&menu_state),
                MENU_SHOW_TILES => toggle_tiles_visible(&menu_state),
                MENU_AUTOSTART => toggle_autostart(&menu_state),
                MENU_SETTINGS => {
                    if let Err(e) = crate::windows::settings::open(app, &menu_state) {
                        log::error!("tray: open settings failed: {e}");
                    }
                }
                MENU_QUIT => quit_app(app),
                _ => {}
            }
        })
        .on_tray_icon_event(move |_tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let allowed = tray_state
                    .tray_controller()
                    .map(|c| c.allow_left_toggle())
                    .unwrap_or(true);
                if allowed {
                    toggle_tiles_visible(&tray_state);
                }
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    let tray = builder.build(app)?;

    let controller = Arc::new(TrayController {
        show_tiles_item,
        autostart_item,
        tray: Mutex::new(Some(tray)),
        last_left_toggle: Mutex::new(None),
    });
    state.set_tray_controller(Arc::clone(&controller));

    // Keep check states in sync when settings change from any path (tray, second instance, tests).
    let listener = Arc::clone(&controller);
    let mut receiver = state.events.subscribe();
    if let Err(e) = thread::Builder::new()
        .name("ef-tray-settings".to_string())
        .spawn(move || loop {
            match receiver.blocking_recv() {
                Ok(DomainEvent::SettingsChanged {
                    tiles_visible,
                    autostart,
                }) => {
                    listener.set_tiles_checked(tiles_visible);
                    listener.set_autostart_checked(autostart);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    log::warn!("tray: settings listener lagged, skipped {n} events");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        })
    {
        log::error!("tray: failed to spawn settings listener: {e}");
    }

    log::info!(
        "tray initialized: tilesVisible={tiles_visible} autostart={autostart}"
    );
    Ok(())
}

fn handle_new_folder(state: &AppState) {
    if state.is_shutting_down() {
        return;
    }
    match folders::create_folder(state) {
        Ok(folder) => {
            log::info!("tray: created folder '{}' ({})", folder.name, folder.id);
            if let Some(desktop) = state.desktop_service() {
                desktop.pulse_tile(&folder.id);
                desktop.request_refresh();
            }
        }
        Err(e) => log::error!("tray: create folder failed: {e}"),
    }
}

fn set_tiles_visible(state: &AppState, visible: bool) {
    if state.is_shutting_down() {
        return;
    }
    match state.store.update_immediate(|cfg| {
        cfg.settings.tiles_visible = visible;
        Ok(())
    }) {
        Ok(()) => {
            let snapshot = state.store.snapshot();
            state.events.publish(DomainEvent::SettingsChanged {
                tiles_visible: snapshot.settings.tiles_visible,
                autostart: snapshot.settings.autostart,
            });
            state.notify_settings_changed();
            if let Some(controller) = state.tray_controller() {
                controller.set_tiles_checked(visible);
            }
            if let Some(desktop) = state.desktop_service() {
                desktop.request_refresh();
            }
            log::info!("tray: tilesVisible set to {visible}");
        }
        Err(e) => log::error!("tray: failed to persist tilesVisible: {e}"),
    }
}

fn toggle_tiles_visible(state: &AppState) {
    let current = state.store.snapshot().settings.tiles_visible;
    set_tiles_visible(state, !current);
}

fn toggle_autostart(state: &AppState) {
    if state.is_shutting_down() {
        return;
    }
    let before = state.store.snapshot().settings.autostart;
    let desired = !before;
    match crate::autostart::set_enabled(desired) {
        Ok(()) => {
            if let Err(e) = state.store.update_immediate(|cfg| {
                cfg.settings.autostart = desired;
                Ok(())
            }) {
                log::error!("tray: autostart registry updated but config persist failed: {e}");
            }
            let snapshot = state.store.snapshot();
            state.events.publish(DomainEvent::SettingsChanged {
                tiles_visible: snapshot.settings.tiles_visible,
                autostart: snapshot.settings.autostart,
            });
            state.notify_settings_changed();
            if let Some(controller) = state.tray_controller() {
                controller.set_autostart_checked(snapshot.settings.autostart);
            }
            log::info!("tray: autostart set to {desired}");
        }
        Err(e) => {
            log::error!("tray: autostart toggle failed: {e}");
            if let Some(controller) = state.tray_controller() {
                controller.set_autostart_checked(before);
            }
            if let Some(toast) = state.toast_service() {
                toast.show(
                    crate::windows::toast::error_payload(copy::TOAST_AUTOSTART_FAILED, 8000),
                    None,
                );
            }
        }
    }
}

/// Coordinated quit (docs/07 §7): shutdown flag → transient windows → picker →
/// popup / overlays → flush → remove tray → exit.
pub fn quit_app(app: &AppHandle) {
    if let Some(state) = app.try_state::<Arc<AppState>>() {
        if !state.begin_shutdown() {
            return;
        }
        log::info!("quit requested from tray");
        if let Some(manager) = state.rename_manager() {
            manager.on_shutdown();
        }
        if let Some(toast) = state.toast_service() {
            toast.on_shutdown();
        }
        crate::windows::picker::cancel_active_for_shutdown(&state);
        if let Some(window) = app.get_webview_window(labels::APP_PICKER) {
            let _ = window.hide();
        }
        if let Some(popup) = state.popup_manager() {
            popup.close_popup();
        }
        if let Some(desktop) = state.desktop_service() {
            desktop.shutdown();
        }
        if let Err(e) = state.store.flush() {
            log::error!("flush on quit failed: {e}");
        }
        if let Some(controller) = state.tray_controller() {
            controller.remove_tray();
        }
        log::info!("tray: quit sequence completed");
    }
    let _ = app.remove_tray_by_id(TRAY_ID);
    app.exit(0);
}
