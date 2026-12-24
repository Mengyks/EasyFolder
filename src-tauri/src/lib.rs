//! EasyFolder — Tauri builder, plugin setup, single-instance, startup orchestration.
//! Phase 1 (real-folder repositioning): real desktop folders + shortcuts, config v2,
//! legacy migration, desktop watcher, no app-level undo.

pub mod autostart;
pub mod copy;
pub mod core;
pub mod desktop;
pub mod ipc;
pub mod logging;
pub mod settings;
pub mod shell_ui;
pub mod single_instance;
pub mod state;
pub mod tray;
pub mod util;
pub mod windows;

use crate::core::events::{DomainEvent, EventBus};
use crate::core::folders;
use crate::core::meta;
use crate::core::model::*;
use crate::core::store::{ConfigStore, LoadOutcome};
use crate::single_instance::{AcquireResult, SingleInstanceGuard};
use crate::state::AppState;
use crate::util::com::StaPool;
use crate::util::paths;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tauri::{Manager, RunEvent};

const FIXTURE_ICONS: &[(&str, &[u8])] = &[
    ("app.png", include_bytes!("../../tests/fixtures/icons/app.png")),
    ("file.png", include_bytes!("../../tests/fixtures/icons/file.png")),
    ("folder.png", include_bytes!("../../tests/fixtures/icons/folder.png")),
    ("missing.png", include_bytes!("../../tests/fixtures/icons/missing.png")),
];
const FIXTURE_LNK_A: &[u8] =
    include_bytes!("../../tests/fixtures/links/22222222-aaaa-4aaa-8aaa-222222222222.lnk");
const FIXTURE_LNK_B: &[u8] =
    include_bytes!("../../tests/fixtures/links/33333333-aaaa-4aaa-8aaa-333333333333.lnk");

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupFlags {
    pub fixtures: bool,
    pub debug: bool,
    pub autostart: bool,
}

pub fn parse_flags_from_args<I, S>(args: I) -> StartupFlags
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut flags = StartupFlags::default();
    for arg in args {
        match arg.as_ref() {
            "--fixtures" => flags.fixtures = true,
            "--debug" => flags.debug = true,
            "--autostart" => flags.autostart = true,
            _ => {}
        }
    }
    flags
}

pub fn parse_flags() -> StartupFlags {
    let mut flags = parse_flags_from_args(std::env::args().skip(1));
    let env_true = |name: &str| {
        std::env::var(name)
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    };
    if env_true("EASYFOLDER_FIXTURES") {
        flags.fixtures = true;
    }
    if std::env::var("EASYFOLDER_LOG")
        .map(|v| v.eq_ignore_ascii_case("debug"))
        .unwrap_or(false)
    {
        flags.debug = true;
    }
    flags
}

fn write_fixture_folder(
    desktop: &Path,
    id: &str,
    name: &str,
    popup: (f64, f64),
    entries: &[(&str, &[u8])],
) -> std::io::Result<()> {
    let folder = desktop.join(name);
    fs::create_dir_all(folder.join(".easyfolder"))?;
    let meta = FolderMeta {
        schema_version: META_SCHEMA_VERSION,
        id: id.to_string(),
        created_at: "2026-12-23T08:00:00Z".into(),
        updated_at: "2026-12-23T08:00:00Z".into(),
        popup: PopupSize {
            width: popup.0,
            height: popup.1,
        },
        item_order: None,
        desktop_fallback: None,
        extra: serde_json::Map::new(),
    };
    meta::create_meta_dir(&folder, &meta).map_err(|e| std::io::Error::other(e.to_string()))?;
    for (file_name, bytes) in entries {
        fs::write(folder.join(file_name), bytes)?;
    }
    Ok(())
}

/// Writes fixture data: config v2 in `data_dir`, real fixture EasyFolder folders +
/// shortcuts in `desktop_dir` (so `--fixtures` never touches the user desktop).
pub(crate) fn write_fixture_files(data_dir: &Path, desktop_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(data_dir.join("icons"))?;
    fs::create_dir_all(data_dir.join("logs"))?;
    fs::create_dir_all(desktop_dir)?;
    let config = AppConfig {
        version: CONFIG_VERSION,
        settings: AppSettings {
            autostart: false,
            tiles_visible: true,
            first_run_done: true,
            onboarding_done: true,
            ..Default::default()
        },
    };
    fs::write(
        data_dir.join("config.json"),
        crate::core::config::serialize_config(&config).unwrap_or_default(),
    )?;
    for (name, bytes) in FIXTURE_ICONS {
        fs::write(data_dir.join("icons").join(name), bytes)?;
    }
    // Clean any previous fixture folders.
    if desktop_dir.exists() {
        for entry in fs::read_dir(desktop_dir)? {
            let path = entry?.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
    write_fixture_folder(
        desktop_dir,
        "11111111-1111-4111-8111-111111111111",
        "新建文件夹",
        (400.0, 340.0),
        &[],
    )?;
    write_fixture_folder(
        desktop_dir,
        "22222222-2222-4222-8222-222222222222",
        "开发工具",
        (420.0, 360.0),
        &[("记事本.lnk", FIXTURE_LNK_A)],
    )?;
    write_fixture_folder(
        desktop_dir,
        "33333333-3333-4333-8333-333333333333",
        "学习资料",
        (440.0, 380.0),
        &[
            ("命令提示符.lnk", FIXTURE_LNK_B),
            ("说明.txt", b"fixture notes"),
        ],
    )?;
    fs::create_dir_all(desktop_dir.join("学习资料").join("子文件夹"))?;
    write_fixture_folder(
        desktop_dir,
        "44444444-4444-4444-8444-444444444444",
        "应用（1.1）",
        (400.0, 340.0),
        &[],
    )?;
    Ok(())
}

fn show_fatal_message(text: &str) {
    use ::windows::core::HSTRING;
    use ::windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let text = HSTRING::from(text);
    let caption = HSTRING::from("EasyFolder");
    // SAFETY: modal message box with valid strings; no ownership transfer.
    unsafe {
        let _ = MessageBoxW(None, &text, &caption, MB_OK | MB_ICONERROR);
    }
}

/// Second-instance wake-up: persist `tilesVisible = true` and notify subscribers.
fn handle_second_instance_wakeup(state: &AppState) {
    log::info!("second instance wake-up received; showing EasyFolder overlay");
    match state.store.update_immediate(|cfg| {
        cfg.settings.tiles_visible = true;
        Ok(())
    }) {
        Ok(()) => {
            let snapshot = state.store.snapshot();
            state.events.publish(DomainEvent::SettingsChanged {
                tiles_visible: snapshot.settings.tiles_visible,
                autostart: snapshot.settings.autostart,
            });
            state.notify_settings_changed();
        }
        Err(e) => log::error!("wake-up: failed to persist tilesVisible: {e}"),
    }
}

pub fn run() {
    let flags = parse_flags();

    // Per-Monitor V2 DPI awareness must be set before any window is created.
    let _ = desktop::monitor::ensure_dpi_awareness();

    // ---- 1. Single instance (before any expensive init) ----
    let _instance_guard: SingleInstanceGuard = match single_instance::try_acquire() {
        AcquireResult::Primary(guard) => guard,
        AcquireResult::AlreadyRunning => {
            let notified = single_instance::notify_existing_instance();
            eprintln!(
                "EasyFolder is already running (notified existing instance: {notified}); exiting."
            );
            std::process::exit(0);
        }
    };

    // ---- 2. Paths, logging, panic hook ----
    let data_dir = if flags.fixtures {
        paths::fixtures_data_dir()
    } else {
        paths::real_data_dir()
    };
    let desktop_dir = if flags.fixtures {
        data_dir.join("Desktop")
    } else {
        folders::resolve_desktop_dir()
    };
    let log_dir = paths::logs_dir(&data_dir);
    let _ = fs::create_dir_all(&log_dir);
    if let Err(e) = logging::init(&log_dir, flags.debug) {
        eprintln!("EasyFolder logging init failed: {e}");
    }
    logging::install_panic_hook();
    logging::log_startup_banner(
        env!("CARGO_PKG_VERSION"),
        &data_dir,
        flags.fixtures,
        flags.autostart,
    );
    log::info!(
        "flags: fixtures={} debug={} autostart={} desktop={}",
        flags.fixtures,
        flags.debug,
        flags.autostart,
        desktop_dir.display()
    );

    if flags.fixtures {
        match write_fixture_files(&data_dir, &desktop_dir) {
            Ok(()) => log::info!("fixture files written to {}", data_dir.display()),
            Err(e) => log::error!("failed to write fixture files: {e}"),
        }
    }

    // ---- 3. Config load (with recovery + legacy v1 detection) ----
    let LoadOutcome {
        store,
        recovery_notice,
        legacy,
    } = match ConfigStore::load(&data_dir) {
        Ok(outcome) => outcome,
        Err(e) => {
            log::error!("fatal: failed to load config: {e}");
            eprintln!("EasyFolder failed to start: {e}");
            show_fatal_message(&format!("EasyFolder 无法读取配置目录：\n{e}"));
            std::process::exit(1);
        }
    };
    let store = Arc::new(store);
    if let Some(notice) = recovery_notice {
        log::warn!(
            "config recovery notice: {:?} (toast copy key: {})",
            notice,
            notice.copy_key()
        );
    }

    // ---- 4. Core services + DomainEvent bus + COM STA pool ----
    let events = EventBus::new();
    let com = StaPool::new(2);
    log::info!("COM STA worker pool ready ({} workers)", com.worker_count());
    let app_state = Arc::new(AppState::new(
        Arc::clone(&store),
        events.clone(),
        com,
        data_dir.clone(),
        desktop_dir.clone(),
        recovery_notice,
        flags.fixtures,
        flags.autostart,
        flags.debug,
    ));

    // Initial desktop scan (includes hidden EasyFolder folders left by a crash).
    let initial = folders::rescan_folders(&app_state);
    log::info!(
        "desktop scan: {} EasyFolder(s) found in {}",
        initial.len(),
        desktop_dir.display()
    );

    // Legacy v1 config migration (config.legacy.json already backed up by store load).
    if let Some(legacy_cfg) = legacy {
        let report = core::migration::migrate_legacy(&app_state, &legacy_cfg);
        log::info!(
            "legacy migration: folders ok={} failed={}, items ok={} failed={}",
            report.migrated_folders,
            report.failed_folders,
            report.migrated_items,
            report.failed_items
        );
        let _ = folders::rescan_folders(&app_state);
    }

    // Apply / remove the custom desktop folder icon on all existing EasyFolders.
    settings::apply_folder_icons_on_startup(&app_state);

    // ---- 5. Tauri builder / commands ----
    let window_event_state = Arc::clone(&app_state);
    let builder = tauri::Builder::default()
        .manage(app_state.clone())
        .invoke_handler(tauri::generate_handler![
            ipc::commands::folder_detail,
            ipc::commands::rename_folder,
            ipc::commands::remove_items,
            ipc::commands::reorder_items,
            ipc::commands::add_paths,
            ipc::commands::pick_and_add,
            ipc::commands::launch_item,
            ipc::commands::move_item_to_desktop,
            ipc::commands::copy_item_shortcut_to_desktop,
            ipc::commands::open_item_location,
            ipc::commands::close_popup,
            ipc::commands::toggle_popup_maximize,
            ipc::commands::popup_external_drag,
            ipc::commands::get_settings,
            ipc::commands::update_settings,
            ipc::commands::open_settings,
            ipc::commands::close_settings,
            ipc::commands::open_app_picker,
            ipc::commands::list_picker_apps,
            ipc::commands::add_picker_apps,
            ipc::commands::close_app_picker,
        ])
        .on_window_event(move |window, event| {
            let label = window.label();
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    if windows::labels::is_tool_window(label) {
                        api.prevent_close();
                        match label {
                            windows::labels::POPUP => {
                                if let Some(manager) = window_event_state.popup_manager() {
                                    manager.close_popup();
                                } else {
                                    let _ = window.hide();
                                }
                            }
                            windows::labels::RENAME => {
                                if let Some(manager) = window_event_state.rename_manager() {
                                    manager.close("closed by window");
                                } else {
                                    let _ = window.hide();
                                }
                            }
                            windows::labels::TOAST => {
                                if let Some(toast) = window_event_state.toast_service() {
                                    toast.on_close_requested();
                                } else {
                                    let _ = window.hide();
                                }
                            }
                            _ => {
                                let _ = window.hide();
                            }
                        }
                        log::debug!("CloseRequested on '{label}' converted to hide/close");
                    }
                }
                tauri::WindowEvent::Focused(false) => {
                    if label == windows::labels::RENAME {
                        if let Some(manager) = window_event_state.rename_manager() {
                            manager.close("focus lost");
                        }
                    }
                }
                _ => {}
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            app_state.set_app_handle(handle.clone());

            // Wake-up listener for second launches.
            {
                let wake_state = Arc::clone(&app_state);
                if let Err(e) = single_instance::start_wakeup_listener(move || {
                    handle_second_instance_wakeup(&wake_state);
                }) {
                    log::error!("single-instance wake-up listener failed: {e}");
                }
            }

            // M4: calibrate settings.autostart from the registry before the tray reads it.
            autostart::sync_config_with_registry(&app_state);

            // Pre-create the hidden tool windows: popup / rename / toast.
            let popup_page_state = Arc::clone(&app_state);
            let rename_page_state = Arc::clone(&app_state);
            let toast_page_state = Arc::clone(&app_state);
            let popup_page_load: Option<Box<dyn Fn() + Send + Sync>> =
                Some(Box::new(move || popup_page_state.mark_popup_page_loaded()));
            let rename_page_load: Option<Box<dyn Fn() + Send + Sync>> =
                Some(Box::new(move || rename_page_state.mark_rename_page_loaded()));
            let toast_page_load: Option<Box<dyn Fn() + Send + Sync>> =
                Some(Box::new(move || toast_page_state.mark_toast_page_loaded()));
            windows::precreate_core_windows(
                &handle,
                popup_page_load,
                rename_page_load,
                toast_page_load,
            );

            // Desktop overlay (phase 1 interim adapter over real folder registry).
            let desktop_service = desktop::DesktopService::start(Arc::clone(&app_state));
            app_state.set_desktop_service(Arc::clone(&desktop_service));

            // M3: popup window manager.
            match app.get_webview_window(windows::labels::POPUP) {
                Some(popup_window) => {
                    let popup_manager =
                        windows::popup::PopupManager::start(Arc::clone(&app_state), popup_window);
                    app_state.set_popup_manager(Arc::clone(&popup_manager));
                    if app_state.is_popup_page_loaded() {
                        popup_manager.on_page_loaded();
                    }
                }
                None => log::error!("popup window missing after pre-create; M3 disabled"),
            }

            // M4: toast service.
            match app.get_webview_window(windows::labels::TOAST) {
                Some(toast_window) => {
                    let toast_service =
                        windows::toast::ToastService::start(Arc::clone(&app_state), toast_window);
                    app_state.set_toast_service(Arc::clone(&toast_service));
                    if app_state.is_toast_page_loaded() {
                        toast_service.on_page_loaded();
                    }
                }
                None => log::error!("toast window missing after pre-create; M4 toasts disabled"),
            }

            // M4: rename window manager.
            match app.get_webview_window(windows::labels::RENAME) {
                Some(rename_window) => {
                    let rename_manager =
                        windows::rename::RenameManager::start(Arc::clone(&app_state), rename_window);
                    app_state.set_rename_manager(Arc::clone(&rename_manager));
                    if app_state.is_rename_page_loaded() {
                        rename_manager.on_page_loaded();
                    }
                }
                None => log::error!("rename window missing after pre-create; M4 rename disabled"),
            }

            // M4: overlay right-click hooks (rename window / recycle-bin delete).
            {
                let rename_state = Arc::clone(&app_state);
                app_state.set_rename_request_hook(Arc::new(move |folder_id| {
                    if let Some(manager) = rename_state.rename_manager() {
                        manager.open(folder_id);
                    }
                }));
                let delete_state = Arc::clone(&app_state);
                app_state.set_delete_request_hook(Arc::new(move |folder_id| {
                    windows::toast::delete_folder_with_toast(&delete_state, folder_id);
                }));
            }

            // M4: tray menu.
            if let Err(e) = tray::setup(&handle, &app_state) {
                log::error!("tray init failed: {e}");
            }

            // First-run bootstrap: create the default real folder + flags.
            if !app_state.fixtures {
                let mode = if app_state.autostart {
                    core::folders::FirstRunMode::Autostart
                } else {
                    core::folders::FirstRunMode::Interactive
                };
                match core::folders::ensure_first_run_folder(&app_state, mode) {
                    Ok(outcome) => {
                        if outcome.created {
                            log::info!(
                                "first-run default folder created: {:?}",
                                outcome.folder_id
                            );
                            if let Some(folder_id) = &outcome.folder_id {
                                desktop_service.pulse_tile(folder_id);
                            }
                        }
                        if outcome.show_onboarding {
                            if let Some(folder_id) = &outcome.folder_id {
                                windows::toast::show_onboarding_toast(&app_state, folder_id);
                            }
                        }
                    }
                    Err(e) => log::error!("first-run bootstrap failed: {e}"),
                }
            }

            // Start watching the desktop + each EasyFolder folder for external changes.
            folders::start_desktop_watcher(Arc::clone(&app_state));

            // M4: config/migration recovery notice (replaces onboarding if both).
            windows::toast::show_recovery_notice(&app_state);

            log::info!("startup orchestration finished");
            Ok(())
        });

    // ---- 6. Build & run event loop ----
    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(e) => {
            log::error!("failed to build Tauri app: {e}");
            show_fatal_message(&format!("EasyFolder 启动失败：\n{e}"));
            std::process::exit(1);
        }
    };

    app.run(move |app_handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                // Safety net: make sure no EasyFolder real desktop icon stays hidden.
                if let Some(desktop) = state.desktop_service() {
                    desktop.restore_real_icons();
                }
                match state.store.flush() {
                    Ok(()) => log::info!("config flushed on exit"),
                    Err(e) => log::error!("flush on exit failed: {e}"),
                }
            }
            log::info!("EasyFolder exiting");
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_flags_only() {
        let flags = parse_flags_from_args(["--fixtures", "--unknown", "--debug"]);
        assert!(flags.fixtures);
        assert!(flags.debug);
        assert!(!flags.autostart);

        let flags = parse_flags_from_args(["--autostart"]);
        assert!(!flags.fixtures);
        assert!(!flags.debug);
        assert!(flags.autostart);

        let none = parse_flags_from_args(Vec::<String>::new());
        assert_eq!(none, StartupFlags::default());
    }
}
