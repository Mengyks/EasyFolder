//! Shared test helpers (compiled only under `cfg(test)`).

#![cfg(test)]

use crate::core::events::EventBus;
use crate::core::folders;
use crate::core::store::ConfigStore;
use crate::state::AppState;
use crate::util::com::StaPool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

/// Temp data dir + temp desktop dir + AppState backed by a real ConfigStore
/// (no Tauri handle). `desktop_dir` is `<temp>/Desktop`.
pub fn temp_state() -> (TempDir, Arc<AppState>) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let desktop_dir = dir.path().join("Desktop");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&desktop_dir).unwrap();
    let outcome = ConfigStore::load(&data_dir).unwrap();
    let store = Arc::new(outcome.store);
    let state = Arc::new(AppState::new(
        store,
        EventBus::new(),
        StaPool::new(2),
        data_dir,
        desktop_dir,
        outcome.recovery_notice,
        true,
        false,
        false,
    ));
    let _ = folders::rescan_folders(&state);
    install_mock_recycle(&state);
    (dir, state)
}

fn install_mock_recycle(state: &AppState) {
    let trash_dir = state.data_dir.join("trash");
    let _ = std::fs::create_dir_all(&trash_dir);
    state.set_recycle_hook(Arc::new(move |path: &Path| {
        let trash = trash_dir.join(format!("recycled-{}", uuid::Uuid::new_v4()));
        std::fs::rename(path, trash)
            .map_err(|e| crate::core::errors::AppError::io("mock recycle", &e))
    }));
}

/// Like `temp_state` but with a custom desktop directory path.
pub fn temp_state_with_desktop(desktop: &Path) -> (TempDir, Arc<AppState>) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let outcome = ConfigStore::load(&data_dir).unwrap();
    let store = Arc::new(outcome.store);
    let state = Arc::new(AppState::new(
        store,
        EventBus::new(),
        StaPool::new(2),
        data_dir,
        desktop.to_path_buf(),
        outcome.recovery_notice,
        true,
        false,
        false,
    ));
    let _ = folders::rescan_folders(&state);
    install_mock_recycle(&state);
    (dir, state)
}

pub fn write_text_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

pub fn ensure_com() {
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Creates a real `.lnk` via `IShellLinkW` + `IPersistFile`.
pub fn create_lnk(path: &Path, target: &str, args: Option<&str>, working_dir: Option<&str>) {
    create_lnk_with_icon(path, target, args, working_dir, None);
}

/// Like `create_lnk`, optionally setting an explicit icon location (`path, index`).
pub fn create_lnk_with_icon(
    path: &Path,
    target: &str,
    args: Option<&str>,
    working_dir: Option<&str>,
    icon: Option<(&str, i32)>,
) {
    ensure_com();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    // SAFETY: COM initialised above; interfaces are released at scope end.
    unsafe {
        use windows::core::{Interface as _, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).expect("create ShellLink");
        let persist: IPersistFile = link.cast().expect("cast IPersistFile");
        link.SetPath(&HSTRING::from(target)).expect("SetPath");
        if let Some(args) = args {
            link.SetArguments(&HSTRING::from(args))
                .expect("SetArguments");
        }
        if let Some(wd) = working_dir {
            link.SetWorkingDirectory(&HSTRING::from(wd))
                .expect("SetWorkingDirectory");
        }
        if let Some((icon_path, index)) = icon {
            link.SetIconLocation(&HSTRING::from(icon_path), index)
                .expect("SetIconLocation");
        }
        persist
            .Save(&HSTRING::from(path.to_string_lossy().into_owned()), true)
            .expect("save .lnk");
    }
}

/// Convenience: returns a path under the state's desktop directory.
#[allow(dead_code)]
pub fn desktop_path(state: &AppState, name: &str) -> PathBuf {
    state.desktop_dir.join(name)
}
