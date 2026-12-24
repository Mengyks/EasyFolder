//! M4 native file / folder picker (`pick_and_add`, docs/07 §9).
//!
//! Runs the COM `IFileOpenDialog` on the STA pool, suppresses popup auto-close
//! while the dialog is open, and decides whether focus returns to the popup or
//! the popup should close because the user switched to another application.

use crate::core::errors::AppError;
use crate::core::model::{ItemOrigin, PickAndAddResult};
use crate::core::references;
use crate::state::AppState;
use crate::windows::labels;
use crate::windows::popup::PopupManager;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tauri::Manager;
use windows::core::{w, BOOL, HRESULT};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItemArray, FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT,
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WM_CLOSE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickMode {
    Files,
    Folders,
}

impl PickMode {
    /// Parses the IPC `mode` string.
    pub fn parse(mode: &str) -> Result<Self, AppError> {
        match mode {
            "files" => Ok(PickMode::Files),
            "folders" => Ok(PickMode::Folders),
            other => Err(AppError::invalid_argument(format!(
                "unknown pick_and_add mode: {other}"
            ))),
        }
    }

    pub fn origin(self) -> ItemOrigin {
        match self {
            PickMode::Files => ItemOrigin::FileDialog,
            PickMode::Folders => ItemOrigin::FolderDialog,
        }
    }

    pub fn options(self) -> FILEOPENDIALOGOPTIONS {
        let base = match self {
            PickMode::Files => {
                FOS_ALLOWMULTISELECT.0
                    | FOS_FILEMUSTEXIST.0
                    | FOS_PATHMUSTEXIST.0
                    | FOS_FORCEFILESYSTEM.0
            }
            PickMode::Folders => {
                FOS_PICKFOLDERS.0
                    | FOS_ALLOWMULTISELECT.0
                    | FOS_FORCEFILESYSTEM.0
                    | FOS_PATHMUSTEXIST.0
            }
        };
        FILEOPENDIALOGOPTIONS(base)
    }
}

/// Set by the foreground WinEvent hook when another process becomes foreground
/// while the dialog is open (user explicitly switched away).
static LEFT_APP_DURING_DIALOG: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn foreground_hook_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND || hwnd.0.is_null() {
        return;
    }
    let mut pid: u32 = 0;
    // SAFETY: read-only pid query on a window handle provided by WinEvent.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    // SAFETY: no arguments; safe from any thread.
    let own_pid = unsafe { GetCurrentProcessId() };
    if pid != 0 && pid != own_pid {
        LEFT_APP_DURING_DIALOG.store(true, Ordering::SeqCst);
    }
}

fn io_detail(context: &str, err: &windows::core::Error) -> AppError {
    AppError::io_error(context).with_detail(format!("{}", err.code()))
}

fn create_dialog(mode: PickMode) -> Result<IFileOpenDialog, AppError> {
    // SAFETY: creates the shell file-open dialog on the current (STA) thread.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| io_detail("failed to create file dialog", &e))?;
        let current = dialog
            .GetOptions()
            .map_err(|e| io_detail("failed to read dialog options", &e))?;
        dialog
            .SetOptions(FILEOPENDIALOGOPTIONS(current.0 | mode.options().0))
            .map_err(|e| io_detail("failed to set dialog options", &e))?;
        if mode == PickMode::Files {
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("快捷方式和程序"),
                    pszSpec: w!("*.lnk;*.url;*.exe"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ];
            dialog
                .SetFileTypes(&filters)
                .map_err(|e| io_detail("failed to set dialog filters", &e))?;
            dialog
                .SetFileTypeIndex(1)
                .map_err(|e| io_detail("failed to select dialog filter", &e))?;
        }
        Ok(dialog)
    }
}

unsafe fn collect_selected_paths(dialog: &IFileOpenDialog) -> Result<Vec<String>, AppError> {
    // SAFETY: called after Show returned S_OK; results live until dialog drops.
    let results: IShellItemArray = dialog
        .GetResults()
        .map_err(|e| io_detail("failed to read dialog results", &e))?;
    let count = results
        .GetCount()
        .map_err(|e| io_detail("failed to count dialog results", &e))?;
    let mut paths = Vec::with_capacity(count as usize);
    for index in 0..count {
        let item = results
            .GetItemAt(index)
            .map_err(|e| io_detail("failed to read dialog item", &e))?;
        let name = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|e| io_detail("failed to read selected path", &e))?;
        let text = if name.is_null() {
            String::new()
        } else {
            let text = name.to_string().unwrap_or_default();
            // SAFETY: the shell allocated this string with CoTaskMemAlloc.
            CoTaskMemFree(Some(name.0 as *const c_void));
            text
        };
        if !text.is_empty() {
            paths.push(text);
        }
    }
    Ok(paths)
}

/// Shows the native dialog; `Ok(None)` means the user cancelled.
fn run_dialog(owner: Option<HWND>, mode: PickMode) -> Result<Option<Vec<String>>, AppError> {
    let dialog = create_dialog(mode)?;
    LEFT_APP_DURING_DIALOG.store(false, Ordering::SeqCst);

    // SAFETY: out-of-context WinEvent hook; callbacks are delivered on this STA
    // thread's modal dialog message loop and removed right after Show returns.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_hook_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };

    // SAFETY: modal dialog on the owning STA thread; owner is the popup HWND.
    let show_result = unsafe { dialog.Show(owner) };

    // SAFETY: unhook the hook installed above.
    if !hook.0.is_null() {
        unsafe {
            let _ = UnhookWinEvent(hook);
        }
    }

    match show_result {
        Ok(()) => {
            // SAFETY: dialog succeeded; collecting selected shell items is safe.
            let paths = unsafe { collect_selected_paths(&dialog) }?;
            Ok(Some(paths))
        }
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(None),
        Err(e) => Err(io_detail("file dialog failed", &e)),
    }
}

fn popup_hwnd(state: &AppState) -> Option<HWND> {
    let handle = state.app_handle()?;
    let window = handle.get_webview_window(labels::POPUP)?;
    window.hwnd().ok()
}

/// RAII guard for `begin_modal_suppression` / `end_modal_suppression`.
struct ModalSuppressionGuard {
    manager: Option<Arc<PopupManager>>,
    focus_popup: bool,
}

impl ModalSuppressionGuard {
    fn begin(state: &AppState) -> Self {
        let manager = state.popup_manager().cloned();
        if let Some(m) = &manager {
            m.begin_modal_suppression();
        }
        Self {
            manager,
            focus_popup: true,
        }
    }

    fn set_focus_popup(&mut self, focus_popup: bool) {
        self.focus_popup = focus_popup;
    }
}

impl Drop for ModalSuppressionGuard {
    fn drop(&mut self) {
        if let Some(manager) = self.manager.take() {
            log::debug!(
                "picker: ending modal suppression (focus_popup={})",
                self.focus_popup
            );
            manager.end_modal_suppression(self.focus_popup);
        }
    }
}

/// RAII guard that clears the single-picker-in-flight flag.
struct PickerRunGuard {
    state: Arc<AppState>,
}

impl Drop for PickerRunGuard {
    fn drop(&mut self) {
        self.state.end_picker();
    }
}

/// Blocking `pick_and_add` body, executed on the COM STA pool.
pub fn pick_and_add_blocking(
    state: &Arc<AppState>,
    folder_id: &str,
    mode_str: &str,
) -> Result<PickAndAddResult, AppError> {
    let mode = PickMode::parse(mode_str)?;
    if state.is_shutting_down() {
        return Ok(PickAndAddResult::Cancelled { cancelled: true });
    }
    if crate::core::folders::folder_entry(state, folder_id).is_none()
        && crate::core::folders::find_entry(state, folder_id).is_err()
    {
        return Err(AppError::not_found(format!("folder not found: {folder_id}")));
    }
    if !state.try_begin_picker() {
        // Rapid duplicate invocation: ignore deterministically, never stack dialogs.
        log::debug!("picker: invocation ignored while another dialog is active");
        return Ok(PickAndAddResult::Cancelled { cancelled: true });
    }
    let _run_guard = PickerRunGuard {
        state: Arc::clone(state),
    };
    let mut suppression = ModalSuppressionGuard::begin(state);
    let owner = popup_hwnd(state);

    let dialog_result = run_dialog(owner, mode);
    let left_app = LEFT_APP_DURING_DIALOG.load(Ordering::SeqCst);

    match dialog_result {
        Err(e) => {
            suppression.set_focus_popup(!left_app);
            log::error!("picker: dialog failed: {e}");
            Err(e)
        }
        Ok(None) => {
            suppression.set_focus_popup(!left_app);
            log::debug!("picker: cancelled (left_app={left_app})");
            Ok(PickAndAddResult::Cancelled { cancelled: true })
        }
        Ok(Some(paths)) if paths.is_empty() => {
            suppression.set_focus_popup(!left_app);
            Ok(PickAndAddResult::Cancelled { cancelled: true })
        }
        Ok(Some(paths)) => {
            if state.is_shutting_down() {
                suppression.set_focus_popup(false);
                return Ok(PickAndAddResult::Cancelled { cancelled: true });
            }
            log::debug!(
                "picker: confirmed {} path(s) mode={:?} (left_app={left_app})",
                paths.len(),
                mode
            );
            let add_result = references::add_paths(state, folder_id, paths, mode.origin());
            suppression.set_focus_popup(!left_app);
            add_result.map(PickAndAddResult::Added)
        }
    }
}

struct DialogSearch {
    process_id: u32,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_dialog_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the &mut DialogSearch passed from find_active_dialog.
    let ctx = unsafe { &mut *(lparam.0 as *mut DialogSearch) };
    if !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return BOOL(1);
    }
    let mut pid: u32 = 0;
    // SAFETY: read-only pid query on an enumerated window.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid != ctx.process_id {
        return BOOL(1);
    }
    let mut class_buf = [0u16; 32];
    // SAFETY: GetClassNameW writes at most class_buf.len() UTF-16 units.
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len > 0 {
        let class = crate::util::win::wide_to_string(&class_buf[..len as usize]);
        if class == "#32770" {
            ctx.found = Some(hwnd);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// Locates the visible common-dialog window owned by this process (used to cancel on quit).
fn find_active_dialog() -> Option<HWND> {
    let mut ctx = DialogSearch {
        // SAFETY: no-argument process query.
        process_id: unsafe { GetCurrentProcessId() },
        found: None,
    };
    // SAFETY: EnumWindows invokes our callback synchronously with a valid context pointer.
    unsafe {
        let _ = EnumWindows(
            Some(enum_dialog_proc),
            LPARAM(&mut ctx as *mut DialogSearch as isize),
        );
    }
    ctx.found
}

/// Quit path: cancels any active native picker dialog and waits briefly for it
/// to unwind so the STA job returns and suppression ends cleanly.
pub fn cancel_active_for_shutdown(state: &AppState) {
    if !state.is_picker_active() {
        return;
    }
    if let Some(dialog_hwnd) = find_active_dialog() {
        log::info!("picker: closing active dialog for shutdown");
        // SAFETY: posts WM_CLOSE to a window belonging to our process.
        unsafe {
            let _ = PostMessageW(Some(dialog_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    } else {
        log::warn!("picker: active dialog window not found for shutdown cancel");
    }
    for _ in 0..80 {
        if !state.is_picker_active() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    log::warn!("picker: active dialog did not close within 800 ms");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::errors::codes;

    #[test]
    fn parses_modes_and_maps_origin() {
        assert_eq!(PickMode::parse("files").unwrap(), PickMode::Files);
        assert_eq!(PickMode::parse("folders").unwrap(), PickMode::Folders);
        assert_eq!(
            PickMode::parse("files").unwrap().origin(),
            ItemOrigin::FileDialog
        );
        assert_eq!(
            PickMode::parse("folders").unwrap().origin(),
            ItemOrigin::FolderDialog
        );
        let err = PickMode::parse("apps").unwrap_err();
        assert_eq!(err.code, codes::INVALID_ARGUMENT);
    }

    #[test]
    fn mode_options_match_contract_flags() {
        let files = PickMode::Files.options().0;
        assert_ne!(files & FOS_ALLOWMULTISELECT.0, 0);
        assert_ne!(files & FOS_FILEMUSTEXIST.0, 0);
        assert_ne!(files & FOS_PATHMUSTEXIST.0, 0);
        assert_ne!(files & FOS_FORCEFILESYSTEM.0, 0);
        assert_eq!(files & FOS_PICKFOLDERS.0, 0);

        let folders = PickMode::Folders.options().0;
        assert_ne!(folders & FOS_PICKFOLDERS.0, 0);
        assert_ne!(folders & FOS_ALLOWMULTISELECT.0, 0);
        assert_ne!(folders & FOS_FORCEFILESYSTEM.0, 0);
        assert_ne!(folders & FOS_PATHMUSTEXIST.0, 0);
    }
}
