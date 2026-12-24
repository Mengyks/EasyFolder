//! Launch and "open containing location" for real EasyFolder entries (docs/01 §8).
//!
//! Shortcuts are launched by Shell-opening the `.lnk` / `.url` file inside the
//! EasyFolder folder (parameters, working directory, UAC semantics preserved).
//! Shell calls go through the STA worker pool in production; request builders are
//! pure enough for unit tests with a `ShellLauncher` fake.

use crate::core::errors::{codes, AppError};
use crate::core::folders;
use crate::core::model::*;
use crate::core::references::{parse_url_target, scan_lnk};
use crate::core::validate::is_filesystem_abs_path;
use crate::state::AppState;
use crate::util::win::to_wide;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HWND,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRequest {
    pub file: PathBuf,
    pub verb: String,
    pub parameters: Option<String>,
    pub directory: Option<PathBuf>,
}

impl ShellRequest {
    fn open(file: PathBuf, directory: Option<PathBuf>) -> Self {
        Self {
            file,
            verb: "open".to_string(),
            parameters: None,
            directory,
        }
    }
}

pub trait ShellLauncher: Send + Sync {
    fn execute(&self, request: &ShellRequest) -> Result<(), AppError>;
}

/// Production launcher using `ShellExecuteExW` (must run on a COM STA thread).
#[derive(Debug, Default, Clone, Copy)]
pub struct ShellExecuteLauncher;

impl ShellLauncher for ShellExecuteLauncher {
    fn execute(&self, request: &ShellRequest) -> Result<(), AppError> {
        // SAFETY: called on a COM-initialized STA worker; all wide buffers outlive the call.
        unsafe {
            let file_w = to_wide(&request.file.to_string_lossy());
            let verb_w = to_wide(&request.verb);
            let params_w = request.parameters.as_deref().map(to_wide);
            let dir_w = request
                .directory
                .as_ref()
                .map(|d| to_wide(&d.to_string_lossy()));

            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS;
            info.hwnd = HWND(std::ptr::null_mut());
            info.lpVerb = PCWSTR::from_raw(verb_w.as_ptr());
            info.lpFile = PCWSTR::from_raw(file_w.as_ptr());
            info.lpParameters = params_w
                .as_ref()
                .map(|w| PCWSTR::from_raw(w.as_ptr()))
                .unwrap_or(PCWSTR::null());
            info.lpDirectory = dir_w
                .as_ref()
                .map(|w| PCWSTR::from_raw(w.as_ptr()))
                .unwrap_or(PCWSTR::null());
            info.nShow = SW_SHOWNORMAL.0;

            match ShellExecuteExW(&mut info) {
                Ok(()) => {
                    if !info.hProcess.is_invalid() {
                        let _ = CloseHandle(info.hProcess);
                    }
                    Ok(())
                }
                Err(e) => {
                    let win32 = (e.code().0 as u32) & 0xFFFF;
                    Err(map_shell_error(win32, &e.to_string()))
                }
            }
        }
    }
}

/// Maps ShellExecuteExW last-error / HRESULT codes to contract errors.
pub fn map_shell_error(win32: u32, detail: &str) -> AppError {
    if win32 == ERROR_CANCELLED.0 {
        AppError::launch_cancelled("launch cancelled by user (UAC or shell cancel)")
    } else if win32 == ERROR_FILE_NOT_FOUND.0 || win32 == ERROR_PATH_NOT_FOUND.0 {
        AppError::target_missing("target does not exist").with_detail(detail.to_string())
    } else {
        let err = AppError::launch_failed("failed to launch target");
        if detail.is_empty() {
            err.with_detail(format!("win32={win32}"))
        } else {
            err.with_detail(format!("win32={win32}; {detail}"))
        }
    }
}

/// Builds the launch request for one EasyFolder entry. Must run on a COM STA
/// thread when the entry is a `.lnk` (target existence pre-check).
pub fn build_launch_request(path: &Path, file_name: &str, kind: ItemKind) -> Result<ShellRequest, AppError> {
    match kind {
        ItemKind::Link => {
            if !path.is_file() {
                return Err(AppError::target_missing("shortcut does not exist"));
            }
            let lower = file_name.to_lowercase();
            if lower.ends_with(".url") {
                let _ = parse_url_target(path);
                return Ok(ShellRequest::open(path.to_path_buf(), None));
            }
            let scan = scan_lnk(path).ok_or_else(|| AppError::target_missing("shortcut cannot be parsed"))?;
            let Some(target) = scan.meta.target_path.as_deref() else {
                return Err(AppError::target_missing("shortcut target is missing"));
            };
            if is_filesystem_abs_path(target) && !Path::new(target).exists() {
                return Err(AppError::target_missing("shortcut target does not exist"));
            }
            Ok(ShellRequest::open(path.to_path_buf(), None))
        }
        ItemKind::File => {
            if !path.is_file() {
                return Err(AppError::target_missing("file does not exist"));
            }
            let parent = path.parent().map(Path::to_path_buf);
            Ok(ShellRequest::open(path.to_path_buf(), parent))
        }
        ItemKind::Folder => {
            if !path.is_dir() {
                return Err(AppError::target_missing("folder does not exist"));
            }
            Ok(ShellRequest::open(path.to_path_buf(), None))
        }
        ItemKind::ShellApp => Err(AppError::target_missing(
            "shell app launching is provided by M5 (v1.1)",
        )),
    }
}

fn explorer_select_request(path: &Path) -> ShellRequest {
    ShellRequest {
        file: PathBuf::from("explorer.exe"),
        verb: "open".to_string(),
        parameters: Some(format!("/select,\"{}\"", path.display())),
        directory: None,
    }
}

/// Builds the "open containing location" request for one EasyFolder entry.
pub fn build_open_location_request(
    path: &Path,
    file_name: &str,
    kind: ItemKind,
) -> Result<ShellRequest, AppError> {
    match kind {
        ItemKind::Link => {
            if !path.is_file() {
                return Err(AppError::target_missing("shortcut does not exist"));
            }
            let lower = file_name.to_lowercase();
            if lower.ends_with(".url") {
                return Ok(explorer_select_request(path));
            }
            let scan = scan_lnk(path).ok_or_else(|| AppError::target_missing("shortcut cannot be parsed"))?;
            if let Some(target) = scan.meta.target_path.as_deref() {
                if is_filesystem_abs_path(target) {
                    let tp = Path::new(target);
                    if tp.exists() {
                        return Ok(explorer_select_request(tp));
                    }
                    return Err(AppError::target_missing("shortcut target does not exist"));
                }
                // Non-filesystem target (e.g. shell item): locate the shortcut itself.
                return Ok(explorer_select_request(path));
            }
            Err(AppError::target_missing("shortcut target is missing"))
        }
        ItemKind::File | ItemKind::Folder => {
            if !path.exists() {
                return Err(AppError::target_missing("target does not exist"));
            }
            Ok(explorer_select_request(path))
        }
        ItemKind::ShellApp => Err(AppError::unsupported_item(
            "open location is not supported for shell apps",
        )),
    }
}

fn run_on_sta<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    if state.com.worker_count() > 0 && !crate::util::com::in_sta_worker() {
        state
            .com
            .execute(f)
            .ok_or_else(|| AppError::internal("COM STA pool unavailable"))
    } else {
        Ok(f())
    }
}

fn emit_validity(state: &AppState, folder_id: &str, item_id: &str) {
    state.events.publish(crate::core::events::DomainEvent::ValidityChanged {
        folder_id: folder_id.to_string(),
        item_ids: vec![item_id.to_string()],
    });
    state.emit_folder_updated(folder_id, "validity", Some(&[item_id.to_string()]));
}

/// IPC `launch_item` body. Launches the real entry via Shell on the STA pool;
/// on success closes the popup and returns `{ launched: true }`.
pub fn launch_item_command(
    state: &AppState,
    folder_id: &str,
    item_id: &str,
) -> Result<LaunchResponse, AppError> {
    let (_entry, path, kind) = folders::item_path(state, folder_id, item_id)?;
    let path_for_job = path.clone();
    let name_for_job = item_id.to_string();
    let request = match run_on_sta(state, move || {
        build_launch_request(&path_for_job, &name_for_job, kind)
    }) {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            if e.code == codes::TARGET_MISSING {
                emit_validity(state, folder_id, item_id);
            }
            return Err(e);
        }
        Err(e) => return Err(e),
    };

    let result = state
        .com
        .execute(move || ShellExecuteLauncher.execute(&request))
        .unwrap_or_else(|| Err(AppError::launch_failed("COM worker pool is unavailable")));

    match result {
        Ok(()) => {
            state.close_popup_if_registered();
            Ok(LaunchResponse { launched: true })
        }
        Err(e) => {
            if e.code == codes::TARGET_MISSING {
                emit_validity(state, folder_id, item_id);
            }
            Err(e)
        }
    }
}

/// IPC `open_item_location` body.
pub fn open_item_location_command(
    state: &AppState,
    folder_id: &str,
    item_id: &str,
) -> Result<OkResponse, AppError> {
    let (_entry, path, kind) = folders::item_path(state, folder_id, item_id)?;
    let path_for_job = path.clone();
    let name_for_job = item_id.to_string();
    let request = run_on_sta(state, move || {
        build_open_location_request(&path_for_job, &name_for_job, kind)
    })??;
    state
        .com
        .execute(move || ShellExecuteLauncher.execute(&request))
        .unwrap_or_else(|| Err(AppError::launch_failed("COM worker pool is unavailable")))?;
    Ok(OkResponse::ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_support::{create_lnk, ensure_com, write_text_file};

    #[test]
    fn shell_error_mapping() {
        assert_eq!(
            map_shell_error(ERROR_CANCELLED.0, "").code,
            codes::LAUNCH_CANCELLED
        );
        assert_eq!(
            map_shell_error(ERROR_FILE_NOT_FOUND.0, "").code,
            codes::TARGET_MISSING
        );
        assert_eq!(
            map_shell_error(5, "access denied").code,
            codes::LAUNCH_FAILED
        );
    }

    #[test]
    fn launch_request_for_real_files_and_shortcuts() {
        ensure_com();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        write_text_file(&file, "hello");
        let req = build_launch_request(&file, "note.txt", ItemKind::File).unwrap();
        assert_eq!(req.file, file);
        assert_eq!(req.verb, "open");

        let folder = dir.path().join("sub");
        std::fs::create_dir_all(&folder).unwrap();
        let req = build_launch_request(&folder, "sub", ItemKind::Folder).unwrap();
        assert_eq!(req.file, folder);

        let target = dir.path().join("tool.exe");
        write_text_file(&target, "MZ");
        let lnk = dir.path().join("Tool.lnk");
        create_lnk(&lnk, target.to_str().unwrap(), Some("--x"), None);
        let req = build_launch_request(&lnk, "Tool.lnk", ItemKind::Link).unwrap();
        // Shortcut itself is shell-opened so args / cwd / UAC semantics are preserved.
        assert_eq!(req.file, lnk);

        let missing_lnk = dir.path().join("Gone.lnk");
        create_lnk(&missing_lnk, dir.path().join("gone.exe").to_str().unwrap(), None, None);
        let err = build_launch_request(&missing_lnk, "Gone.lnk", ItemKind::Link).unwrap_err();
        assert_eq!(err.code, codes::TARGET_MISSING);

        let url = dir.path().join("Site.url");
        write_text_file(&url, "[InternetShortcut]\r\nURL=https://example.com\r\n");
        let req = build_launch_request(&url, "Site.url", ItemKind::Link).unwrap();
        assert_eq!(req.file, url);

        let err = build_launch_request(&dir.path().join("nope.txt"), "nope.txt", ItemKind::File).unwrap_err();
        assert_eq!(err.code, codes::TARGET_MISSING);
    }

    #[test]
    fn open_location_requests() {
        ensure_com();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("doc.txt");
        write_text_file(&file, "x");
        let req = build_open_location_request(&file, "doc.txt", ItemKind::File).unwrap();
        assert_eq!(req.file, PathBuf::from("explorer.exe"));
        assert!(req.parameters.unwrap().contains("doc.txt"));

        let target = dir.path().join("app.exe");
        write_text_file(&target, "MZ");
        let lnk = dir.path().join("App.lnk");
        create_lnk(&lnk, target.to_str().unwrap(), None, None);
        let req = build_open_location_request(&lnk, "App.lnk", ItemKind::Link).unwrap();
        assert!(req.parameters.unwrap().contains("app.exe"));

        let missing_lnk = dir.path().join("Gone.lnk");
        create_lnk(&missing_lnk, dir.path().join("gone.exe").to_str().unwrap(), None, None);
        let err = build_open_location_request(&missing_lnk, "Gone.lnk", ItemKind::Link).unwrap_err();
        assert_eq!(err.code, codes::TARGET_MISSING);
    }
}
