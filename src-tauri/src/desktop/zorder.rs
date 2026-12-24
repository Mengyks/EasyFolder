//! Desktop-host identification and event-driven Z-order correction (docs/05 §7,
//! docs/02 §4). Read-only towards the desktop; only our own overlays are moved.

use crate::core::errors::AppError;
use crate::util::win::wide_to_string;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetWindow, IsWindow, IsWindowVisible, PostMessageW,
    SetWindowPos, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, GW_HWNDNEXT, GW_HWNDPREV,
    HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: GetClassNameW writes into the provided buffer.
    unsafe {
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            wide_to_string(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

fn has_defview(hwnd: HWND) -> bool {
    // SAFETY: read-only child lookup.
    unsafe {
        FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), None)
            .map(|h| !h.is_invalid())
            .unwrap_or(false)
    }
}

/// Read-only identification of the top-level window that hosts the desktop icons
/// (Progman on Win11 24H2+, or a WorkerW containing SHELLDLL_DefView).
pub fn find_desktop_host() -> Option<HWND> {
    // SAFETY: all calls are read-only queries; we never modify the desktop tree.
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok().filter(|h| !h.is_invalid());
        if let Some(p) = progman {
            if IsWindowVisible(p).as_bool() && has_defview(p) {
                return Some(p);
            }
        }
        // Fallback: visible WorkerW containing the desktop icon view.
        let mut after: Option<HWND> = None;
        loop {
            match FindWindowExW(None, after, w!("WorkerW"), None) {
                Ok(h) if !h.is_invalid() => {
                    if IsWindowVisible(h).as_bool() && has_defview(h) {
                        return Some(h);
                    }
                    after = Some(h);
                }
                _ => break,
            }
        }
        if let Some(p) = progman {
            if IsWindowVisible(p).as_bool() {
                return Some(p);
            }
        }
        None
    }
}

/// True if `overlay` is above `host` in the top-level Z order.
pub fn is_window_above(overlay: HWND, host: HWND) -> bool {
    if overlay == host {
        return false;
    }
    // SAFETY: read-only Z-order walk via GW_HWNDNEXT (next = below).
    unsafe {
        let mut current = overlay;
        for _ in 0..2000 {
            let next = match GetWindow(current, GW_HWNDNEXT) {
                Ok(h) if !h.is_invalid() && h != current => h,
                _ => break,
            };
            if next == host {
                return true;
            }
            current = next;
        }
        false
    }
}

/// True if the overlay group (our `EasyFolder.TileOverlay` windows, possibly several
/// consecutive ones) sits directly on top of the desktop host with no normal window
/// between them. This is the required "above desktop host, below normal windows" slot.
pub fn is_overlay_group_above_host(overlay: HWND, host: HWND) -> bool {
    // SAFETY: read-only Z-order walk via GW_HWNDNEXT (next = below).
    unsafe {
        let mut current = overlay;
        for _ in 0..64 {
            let next = match GetWindow(current, GW_HWNDNEXT) {
                Ok(h) if !h.is_invalid() && h != current => h,
                _ => return false,
            };
            if next == host {
                return true;
            }
            if class_name(next) == "EasyFolder.TileOverlay" {
                current = next;
                continue;
            }
            return false;
        }
        false
    }
}

/// Places `window` directly above the contiguous `EasyFolder.TileOverlay` band
/// that sits above `host`, so the drag ghost paints above the base overlays
/// while still staying below normal windows. Never uses HWND_TOPMOST.
pub fn place_window_above_overlays(window: HWND, host: HWND) -> Result<bool, AppError> {
    // SAFETY: read-only Z-order walk; only our own window is repositioned.
    unsafe {
        if !IsWindow(Some(window)).as_bool() || !IsWindow(Some(host)).as_bool() {
            return Ok(false);
        }
        let mut top = host;
        let mut above = GetWindow(host, GW_HWNDPREV).ok().filter(|h| !h.is_invalid());
        while let Some(w) = above {
            if class_name(w) == "EasyFolder.TileOverlay" {
                if w != window {
                    top = w;
                }
                above = GetWindow(w, GW_HWNDPREV).ok().filter(|h| !h.is_invalid());
            } else {
                break;
            }
        }
        // Already directly above the band (next lower sibling is `top`)?
        let below = GetWindow(window, GW_HWNDNEXT).ok().filter(|h| !h.is_invalid());
        if below == Some(top) {
            return Ok(false);
        }
        let insert_after = above.unwrap_or(HWND_TOP);
        SetWindowPos(
            window,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .map_err(|e| AppError::internal("SetWindowPos failed").with_detail(e.to_string()))?;
        Ok(true)
    }
}

/// Places `overlay` directly above `host` (and below all normal windows) only if
/// it is not already in the overlay band right above the host. Never uses HWND_TOPMOST.
pub fn place_overlay_above_host(overlay: HWND, host: HWND) -> Result<bool, AppError> {
    // SAFETY: only our own overlay window is repositioned; host is used as anchor.
    unsafe {
        if !IsWindow(Some(overlay)).as_bool() || !IsWindow(Some(host)).as_bool() {
            return Ok(false);
        }
        if is_overlay_group_above_host(overlay, host) {
            return Ok(false);
        }
        // SetWindowPos(overlay, X): overlay is placed *behind* X (X precedes it).
        // The window directly above the host is therefore the right anchor: our
        // overlay lands right below it and right above the host (or below any
        // overlay already occupying that band).
        let predecessor = GetWindow(host, GW_HWNDPREV).ok().filter(|h| !h.is_invalid());
        let insert_after = match predecessor {
            Some(p) if p != overlay => p,
            _ => HWND_TOP,
        };
        SetWindowPos(
            overlay,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .map_err(|e| AppError::internal("SetWindowPos failed").with_detail(e.to_string()))?;
        Ok(true)
    }
}

static HOOK_CONTROLLER: AtomicIsize = AtomicIsize::new(0);
static HOOK_MESSAGE: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn foreground_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let controller = HOOK_CONTROLLER.load(Ordering::Relaxed);
    let msg = HOOK_MESSAGE.load(Ordering::Relaxed);
    if controller != 0 && msg != 0 {
        // SAFETY: posts our own registered/custom message to our controller window.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(controller as *mut std::ffi::c_void)),
                msg,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Installs a read-only out-of-context WinEvent hook for foreground / minimize
/// events (Win+D, desktop activation). The callback only posts `wake_msg` to the
/// controller window; debouncing & Z-order checks happen on the desktop thread.
pub fn install_foreground_hook(controller: HWND, wake_msg: u32) -> Option<HWINEVENTHOOK> {
    HOOK_CONTROLLER.store(controller.0 as isize, Ordering::SeqCst);
    HOOK_MESSAGE.store(wake_msg, Ordering::SeqCst);
    // SAFETY: out-of-context hook, callback runs on the calling thread's message loop.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(foreground_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_invalid() {
        None
    } else {
        Some(hook)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_visible_desktop_host_when_session_has_one() {
        if let Some(host) = find_desktop_host() {
            let class = class_name(host);
            assert!(
                class == "Progman" || class == "WorkerW",
                "unexpected desktop host class: {class}"
            );
            // A random invalid handle is never above the host.
            assert!(!is_window_above(HWND(std::ptr::null_mut()), host));
        }
    }
}
