//! Window labels + shared tool-window helper (docs/03 §5).
//! M0 provides the helper; M3 popup management lives in `popup.rs` / `popup_geometry.rs`.

pub mod picker;
pub mod popup;
pub mod popup_geometry;
pub mod rename;
pub mod settings;
pub mod toast;
pub mod transient_geometry;

use crate::core::errors::AppError;
use serde::Serialize;
use tauri::{AppHandle, Emitter, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
};

/// Tauri window labels — must match src/shared/windowLabels.ts.
pub mod labels {
    pub const POPUP: &str = "popup";
    pub const RENAME: &str = "rename";
    pub const TOAST: &str = "toast";
    pub const APP_PICKER: &str = "app-picker";
    pub const SETTINGS: &str = "settings";

    pub const ALL: [&str; 5] = [POPUP, RENAME, TOAST, APP_PICKER, SETTINGS];

    /// Labels of the pre-created, hidden tool windows (app-picker is created only in 1.1;
    /// settings is created lazily on first open).
    pub const PRECREATED: [&str; 3] = [POPUP, RENAME, TOAST];

    pub fn is_tool_window(label: &str) -> bool {
        ALL.contains(&label)
    }
}

pub const POPUP_DEFAULT_SIZE: (f64, f64) = (400.0, 340.0);
pub const RENAME_SIZE: (f64, f64) = (340.0, 160.0);
pub const TOAST_SIZE: (f64, f64) = (360.0, 56.0);
pub const TOAST_ONBOARDING_SIZE: (f64, f64) = (360.0, 112.0);
/// Reserved for M5 (v1.1); not created in v1.0.
pub const APP_PICKER_SIZE: (f64, f64) = (440.0, 560.0);

#[derive(Debug, Clone, Copy)]
pub struct ToolWindowOptions {
    pub inner_size: (f64, f64),
    pub resizable: bool,
}

impl ToolWindowOptions {
    pub fn new(inner_size: (f64, f64), resizable: bool) -> Self {
        Self {
            inner_size,
            resizable,
        }
    }
}

/// Applies the Win32 tool-window traits that Tauri's builder config cannot fully guarantee:
/// `WS_EX_TOOLWINDOW` (no taskbar / Alt+Tab), no minimize/maximize/sysmenu capabilities.
/// `WS_EX_NOACTIVATE` is NOT set here — popup windows must be focusable.
pub fn apply_tool_window_styles(hwnd: HWND) -> Result<(), AppError> {
    // SAFETY: hwnd is a live window handle obtained from the created Tauri window.
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex = (ex_style | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
        if new_ex != ex_style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);
        }

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let new_style = style & !(WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0);
        if new_style != style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);
        }

        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .map_err(|e| AppError::io_error("SetWindowPos failed").with_detail(e.to_string()))?;
    }
    Ok(())
}

/// Creates a borderless, transparent, skip-taskbar, initially hidden tool window
/// loading the shared `index.html` entry. `alwaysOnTop` stays false; each window
/// manager toggles it per lifecycle.
pub fn create_tool_window(
    app: &AppHandle,
    label: &str,
    url_path: &str,
    options: ToolWindowOptions,
) -> tauri::Result<WebviewWindow> {
    create_tool_window_with_page_load(app, label, url_path, options, None)
}

fn create_tool_window_with_page_load(
    app: &AppHandle,
    label: &str,
    url_path: &str,
    options: ToolWindowOptions,
    on_page_finished: Option<Box<dyn Fn() + Send + Sync>>,
) -> tauri::Result<WebviewWindow> {
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url_path.into()))
        .title("EasyFolder")
        .inner_size(options.inner_size.0, options.inner_size.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .skip_taskbar(true)
        .visible(false)
        .resizable(options.resizable)
        .minimizable(false)
        .maximizable(false)
        .always_on_top(false)
        .focused(false);
    if let Some(hook) = on_page_finished {
        builder = builder.on_page_load(move |_window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                hook();
            }
        });
    }
    let window = builder.build()?;

    match window.hwnd() {
        Ok(hwnd) => {
            if let Err(e) = apply_tool_window_styles(hwnd) {
                log::error!("failed to apply tool-window styles to '{label}': {e}");
            }
        }
        Err(e) => log::error!("failed to read HWND for '{label}': {e}"),
    }
    Ok(window)
}

/// Pre-creates the hidden windows required by the contract: popup / rename / toast.
/// `app-picker` is created only in 1.1 (M5).
/// Each `*_page_load` callback fires once that window's WebView finished loading
/// (the M3/M4 ready signals used to flush queued opens).
pub fn precreate_core_windows(
    app: &AppHandle,
    popup_page_load: Option<Box<dyn Fn() + Send + Sync>>,
    rename_page_load: Option<Box<dyn Fn() + Send + Sync>>,
    toast_page_load: Option<Box<dyn Fn() + Send + Sync>>,
) {
    // Popup is created first so its page-load hook can be attached.
    match create_tool_window_with_page_load(
        app,
        labels::POPUP,
        "index.html",
        ToolWindowOptions::new(POPUP_DEFAULT_SIZE, true),
        popup_page_load,
    ) {
        Ok(_) => log::info!("pre-created hidden window '{}'", labels::POPUP),
        Err(e) => log::error!("failed to pre-create window '{}': {e}", labels::POPUP),
    }
    for (label, options, page_load) in [
        (
            labels::RENAME,
            ToolWindowOptions::new(RENAME_SIZE, false),
            rename_page_load,
        ),
        (
            labels::TOAST,
            ToolWindowOptions::new(TOAST_SIZE, false),
            toast_page_load,
        ),
    ] {
        match create_tool_window_with_page_load(app, label, "index.html", options, page_load) {
            Ok(_) => log::info!("pre-created hidden window '{label}'"),
            Err(e) => log::error!("failed to pre-create window '{label}': {e}"),
        }
    }
}

/// Typed event emit helper (docs/03 §3.4 `emit_to_window`).
pub fn emit_to_window<S: Serialize + Clone>(
    app: &AppHandle,
    label: &str,
    event: &str,
    payload: S,
) -> bool {
    match app.emit_to(label, event, payload) {
        Ok(()) => true,
        Err(e) => {
            log::debug!("emit {event} to '{label}' failed: {e}");
            false
        }
    }
}
