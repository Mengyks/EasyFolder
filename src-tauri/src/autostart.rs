//! Windows per-user autostart via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! (docs/07 §4). Value name `EasyFolder`, data `"<exe>" --autostart`.

use crate::core::errors::AppError;
use crate::core::events::DomainEvent;
use crate::state::AppState;
use crate::util::win::{as_pcwstr, to_wide};
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "EasyFolder";

/// Command line stored in the Run value: quoted exe path followed by `--autostart`.
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

fn registry_error(context: &str, code: WIN32_ERROR) -> AppError {
    AppError::io_error(context).with_detail(format!("win32 error {}", code.0))
}

/// True if the `EasyFolder` Run value exists (content/exe path is not validated,
/// docs/07 §4: any existing value counts as enabled).
pub fn read_enabled() -> Result<bool, AppError> {
    let subkey = to_wide(RUN_KEY);
    let value = to_wide(VALUE_NAME);
    let mut hkey = HKEY::default();
    // SAFETY: valid nul-terminated wide strings and a stack out pointer.
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            as_pcwstr(&subkey),
            None,
            KEY_READ,
            &mut hkey,
        )
    };
    if open == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if open != ERROR_SUCCESS {
        return Err(registry_error("open Run key", open));
    }
    let mut data_len: u32 = 0;
    // SAFETY: hkey is an open key; querying type/size only is safe.
    let query = unsafe {
        RegQueryValueExW(
            hkey,
            as_pcwstr(&value),
            None,
            None,
            None,
            Some(&mut data_len),
        )
    };
    // SAFETY: closes the key opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    match query {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        other => Err(registry_error("query Run value", other)),
    }
}

/// Writes (`enabled = true`) or removes (`false`) the Run value for the current exe.
pub fn set_enabled(enabled: bool) -> Result<(), AppError> {
    let subkey = to_wide(RUN_KEY);
    let value = to_wide(VALUE_NAME);
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| AppError::io("resolve current exe", &e))?;
        let command = to_wide(&command_line(&exe));
        let mut hkey = HKEY::default();
        // SAFETY: valid wide strings; hkey is written on success and closed below.
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                as_pcwstr(&subkey),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if created != ERROR_SUCCESS {
            return Err(registry_error("open Run key for write", created));
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(command.as_ptr() as *const u8, command.len() * 2)
        };
        // SAFETY: REG_SZ byte slice includes the trailing nul code unit.
        let set = unsafe { RegSetValueExW(hkey, as_pcwstr(&value), None, REG_SZ, Some(bytes)) };
        // SAFETY: closes the key opened above.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if set != ERROR_SUCCESS {
            return Err(registry_error("write Run value", set));
        }
        Ok(())
    } else {
        let mut hkey = HKEY::default();
        // SAFETY: valid wide string; hkey written on success.
        let open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                as_pcwstr(&subkey),
                None,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if open != ERROR_SUCCESS {
            return Err(registry_error("open Run key for delete", open));
        }
        // SAFETY: hkey open with KEY_SET_VALUE.
        let deleted = unsafe { RegDeleteValueW(hkey, as_pcwstr(&value)) };
        // SAFETY: closes the key opened above.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        match deleted {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            other => Err(registry_error("delete Run value", other)),
        }
    }
}

/// Startup calibration (docs/07 §3.2/§4): the registry is the source of truth.
/// Updates `settings.autostart` and broadcasts `SettingsChanged` when it differed.
pub fn sync_config_with_registry(state: &AppState) -> bool {
    let actual = match read_enabled() {
        Ok(v) => v,
        Err(e) => {
            log::warn!("autostart: failed to read registry state: {e}");
            return state.store.snapshot().settings.autostart;
        }
    };
    let before = state.store.snapshot().settings.autostart;
    if before != actual {
        match state.store.update_immediate(|cfg| {
            cfg.settings.autostart = actual;
            Ok(())
        }) {
            Ok(()) => {
                let snapshot = state.store.snapshot();
                state.events.publish(DomainEvent::SettingsChanged {
                    tiles_visible: snapshot.settings.tiles_visible,
                    autostart: snapshot.settings.autostart,
                });
                state.notify_settings_changed();
                log::info!("autostart: calibrated settings.autostart {before} -> {actual}");
            }
            Err(e) => log::error!("autostart: failed to persist calibrated state: {e}"),
        }
    }
    actual
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_quotes_path_and_appends_flag() {
        let line = command_line(Path::new(r"C:\Program Files\EasyFolder\EasyFolder.exe"));
        assert_eq!(
            line,
            r#""C:\Program Files\EasyFolder\EasyFolder.exe" --autostart"#
        );
    }
}
