//! Settings window lifecycle: created lazily on first open, hidden on close and
//! reused afterwards (docs/02 §3 / §7.2 `open_settings` / `close_settings`).
//!
//! Window creation is dispatched to a background thread: creating a WebView
//! window synchronously inside an IPC / tray callback on the main thread can
//! deadlock while WebView2 initialises.

use crate::core::errors::AppError;
use crate::state::AppState;
use crate::windows::{create_tool_window, labels, ToolWindowOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow};

pub const SETTINGS_SIZE: (f64, f64) = (720.0, 680.0);

static OPENING: AtomicBool = AtomicBool::new(false);

fn center_window(window: &WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let scale = monitor.scale_factor();
    let size = monitor.size();
    let pos = monitor.position();
    let w = (SETTINGS_SIZE.0 * scale).round() as i32;
    let h = (SETTINGS_SIZE.1 * scale).round() as i32;
    let x = pos.x + ((size.width as i32 - w) / 2).max(0);
    let y = pos.y + ((size.height as i32 - h) / 2).max(0);
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

fn show_window(window: &WebviewWindow) -> Result<(), AppError> {
    center_window(window);
    window
        .show()
        .map_err(|e| AppError::internal("failed to show settings window").with_detail(e.to_string()))?;
    let _ = window.set_focus();
    Ok(())
}

/// Shows the (lazily created) settings window, centered and focused.
pub fn open(app: &AppHandle, _state: &Arc<AppState>) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window(labels::SETTINGS) {
        show_window(&window)?;
        log::debug!("settings: window shown (reused)");
        return Ok(());
    }
    if OPENING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("ef-settings-open".to_string())
        .spawn(move || {
            let result = (|| -> Result<(), AppError> {
                let window = create_tool_window(
                    &app,
                    labels::SETTINGS,
                    "index.html",
                    ToolWindowOptions::new(SETTINGS_SIZE, false),
                )
                .map_err(|e| {
                    AppError::internal("failed to create settings window")
                        .with_detail(e.to_string())
                })?;
                show_window(&window)?;
                log::info!("settings: window created and shown");
                Ok(())
            })();
            if let Err(e) = result {
                log::error!("settings: open failed: {e}");
            }
            OPENING.store(false, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        OPENING.store(false, Ordering::SeqCst);
        return Err(AppError::internal("failed to spawn settings window thread")
            .with_detail(e.to_string()));
    }
    Ok(())
}

pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(labels::SETTINGS) {
        let _ = window.hide();
        log::debug!("settings: window hidden");
    }
}
