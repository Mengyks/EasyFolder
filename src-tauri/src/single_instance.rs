//! Single-instance guard + wake-up channel (docs/03 §8).
//!
//! - Named mutex `Local\EasyFolder.SingleInstance`.
//! - A second launch finds the hidden host window (`EasyFolder.SingleInstanceHost`)
//!   and posts the registered `EasyFolder.ShowTiles` message, then exits.
//! - The primary instance persists `tilesVisible = true` and publishes
//!   `SettingsChanged` in its wake-up callback.

use std::sync::mpsc;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, TranslateMessage, MSG, WNDCLASSEXW,
    WINDOW_EX_STYLE, WS_OVERLAPPED,
};

pub const MUTEX_NAME: &str = r"Local\EasyFolder.SingleInstance";
pub const WAKEUP_WINDOW_CLASS: &str = "EasyFolder.SingleInstanceHost";
pub const WAKEUP_MESSAGE_NAME: &str = "EasyFolder.ShowTiles";

static WAKEUP_CALLBACK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Keeps the named mutex handle alive for the lifetime of the primary process.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: handle was created by CreateMutexW and is owned by this guard.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub enum AcquireResult {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

/// Checks the named mutex. On failure to create the mutex we degrade to "primary"
/// rather than blocking startup (single-instance is best-effort on weird sessions).
pub fn try_acquire() -> AcquireResult {
    // SAFETY: plain Win32 mutex creation; the name is a static wide literal.
    unsafe {
        match CreateMutexW(None, false, w!("Local\\EasyFolder.SingleInstance")) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    AcquireResult::AlreadyRunning
                } else {
                    AcquireResult::Primary(SingleInstanceGuard { handle })
                }
            }
            Err(e) => {
                log::warn!("single-instance mutex unavailable ({e}); continuing as primary");
                AcquireResult::Primary(SingleInstanceGuard {
                    handle: HANDLE::default(),
                })
            }
        }
    }
}

/// Second instance: ask the primary instance to show its tiles. Retries briefly in
/// case the primary is still creating its listener window.
pub fn notify_existing_instance() -> bool {
    // SAFETY: only posts a registered window message to a window of our own class.
    unsafe {
        let msg = RegisterWindowMessageW(w!("EasyFolder.ShowTiles"));
        if msg == 0 {
            return false;
        }
        for attempt in 0..20 {
            if let Ok(hwnd) = FindWindowW(w!("EasyFolder.SingleInstanceHost"), PCWSTR::null()) {
                if !hwnd.is_invalid()
                    && PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)).is_ok()
                {
                    return true;
                }
            }
            if attempt < 19 {
                thread::sleep(Duration::from_millis(50));
            }
        }
        false
    }
}

/// Starts the hidden top-level window thread that receives `EasyFolder.ShowTiles`.
/// Returns after the window exists (or an error string on failure).
pub fn start_wakeup_listener(
    callback: impl Fn() + Send + Sync + 'static,
) -> Result<(), String> {
    WAKEUP_CALLBACK
        .set(Box::new(callback))
        .map_err(|_| "wakeup callback already initialized".to_string())?;

    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    thread::Builder::new()
        .name("ef-single-instance".to_string())
        .spawn(move || {
            // SAFETY: creates a hidden top-level window owned by this thread and pumps its messages.
            unsafe {
                let hinstance = match GetModuleHandleW(None) {
                    Ok(h) => HINSTANCE(h.0),
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("GetModuleHandleW failed: {e}")));
                        return;
                    }
                };
                let class_name = w!("EasyFolder.SingleInstanceHost");
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wakeup_wndproc),
                    hInstance: hinstance,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                if RegisterClassExW(&wc) == 0 {
                    let _ = ready_tx.send(Err("RegisterClassExW failed".to_string()));
                    return;
                }
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    w!("EasyFolder SingleInstance Host"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinstance),
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {e}")));
                        return;
                    }
                };
                if hwnd.is_invalid() {
                    let _ = ready_tx.send(Err("CreateWindowExW returned null".to_string()));
                    return;
                }
                let _ = ready_tx.send(Ok(()));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        })
        .map_err(|e| format!("spawn single-instance listener: {e}"))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("single-instance listener did not start: {e}")),
    }
}

unsafe extern "system" fn wakeup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let wakeup_msg = RegisterWindowMessageW(w!("EasyFolder.ShowTiles"));
    if wakeup_msg != 0 && msg == wakeup_msg {
        if let Some(callback) = WAKEUP_CALLBACK.get() {
            callback();
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
