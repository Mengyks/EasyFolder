//! Custom desktop folder icon for EasyFolder directories (docs/02 §5.1).
//!
//! Windows applies a per-folder icon when `desktop.ini` (Hidden + System) points
//! at an icon via `[.ShellClassInfo] IconResource` and the folder itself carries
//! the Read-only attribute. The icon is stored inside the always-present hidden
//! `.easyfolder` directory with a relative path, so renaming or moving the
//! folder keeps the icon working.

use crate::core::errors::AppError;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::UI::Shell::{
    SHChangeNotify, SHCNE_UPDATEITEM, SHCNF_FLAGS, SHCNF_FLUSH, SHCNF_PATHW,
};

/// Converted from the original `FolderIco.jpg` (transparent background, multi-size ICO).
pub const FOLDER_ICON_BYTES: &[u8] = include_bytes!("../../resources/easyfolder-folder.ico");

pub const ICON_FILE_NAME: &str = "easyfolder.ico";
pub const DESKTOP_INI_NAME: &str = "desktop.ini";
const MARKER: &str = "; EasyFolder custom icon";
const ICON_RESOURCE_REL: &str = ".easyfolder\\easyfolder.ico,0";

const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;

fn get_attrs(path: &Path) -> u32 {
    let h = HSTRING::from(path.to_string_lossy().into_owned());
    // SAFETY: plain read-only attribute query with a valid wide path.
    unsafe { GetFileAttributesW(&h) }
}

fn set_attrs(path: &Path, attrs: u32) -> Result<(), AppError> {
    let h = HSTRING::from(path.to_string_lossy().into_owned());
    // SAFETY: plain attribute write on our own EasyFolder directory/files.
    unsafe { SetFileAttributesW(&h, FILE_FLAGS_AND_ATTRIBUTES(attrs)) }
        .map_err(|e| AppError::io_error("set folder icon attributes").with_detail(e.to_string()))
}

fn notify_icon_changed(folder: &Path) {
    let h = HSTRING::from(folder.to_string_lossy().into_owned());
    // SAFETY: Shell notification with a path buffer that outlives the call.
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_FLAGS(SHCNF_PATHW.0 | SHCNF_FLUSH.0),
            Some(h.as_ptr() as *const c_void),
            None,
        );
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn is_ours_ini(bytes: &[u8]) -> bool {
    decode_text(bytes).contains(MARKER)
}

/// UTF-16 LE with BOM + CRLF (standard `desktop.ini` encoding).
fn encode_desktop_ini() -> Vec<u8> {
    let text = format!("{MARKER}\r\n[.ShellClassInfo]\r\nIconResource={ICON_RESOURCE_REL}\r\n");
    let mut out = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Applies the EasyFolder custom icon to one real folder. Idempotent; a foreign
/// `desktop.ini` (without our marker) is never overwritten. Returns `true` when
/// something changed (so callers can refresh Shell views/caches).
pub fn ensure_folder_icon(folder: &Path) -> Result<bool, AppError> {
    let meta_dir = folder.join(".easyfolder");
    if !meta_dir.is_dir() {
        return Ok(false);
    }
    let icon_path = meta_dir.join(ICON_FILE_NAME);
    let ini_path = folder.join(DESKTOP_INI_NAME);

    if let Ok(existing) = fs::read(&ini_path) {
        if !is_ours_ini(&existing) {
            log::debug!(
                "folder icon: keeping foreign desktop.ini in {}",
                folder.display()
            );
            return Ok(false);
        }
    }

    let mut changed = false;
    let icon_matches = fs::read(&icon_path)
        .map(|data| data == FOLDER_ICON_BYTES)
        .unwrap_or(false);
    if !icon_matches {
        fs::write(&icon_path, FOLDER_ICON_BYTES)
            .map_err(|e| AppError::io("write EasyFolder folder icon", &e))?;
        changed = true;
    }
    let icon_attrs = get_attrs(&icon_path);
    if icon_attrs != INVALID_FILE_ATTRIBUTES
        && (icon_attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0))
            != (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)
    {
        let _ = set_attrs(
            &icon_path,
            icon_attrs | FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0,
        );
    }

    let desired_ini = encode_desktop_ini();
    let ini_matches = fs::read(&ini_path)
        .map(|data| data == desired_ini)
        .unwrap_or(false);
    if !ini_matches {
        fs::write(&ini_path, &desired_ini)
            .map_err(|e| AppError::io("write folder desktop.ini", &e))?;
        changed = true;
    }
    let ini_attrs = get_attrs(&ini_path);
    if ini_attrs != INVALID_FILE_ATTRIBUTES
        && (ini_attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0))
            != (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)
    {
        let _ = set_attrs(
            &ini_path,
            ini_attrs | FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0,
        );
    }

    let folder_attrs = get_attrs(folder);
    if folder_attrs != INVALID_FILE_ATTRIBUTES
        && (folder_attrs & FILE_ATTRIBUTE_READONLY.0) == 0
    {
        set_attrs(folder, folder_attrs | FILE_ATTRIBUTE_READONLY.0)?;
        changed = true;
    }

    if changed {
        notify_icon_changed(folder);
    }
    Ok(changed)
}

/// Removes our custom icon from one folder (keeps foreign `desktop.ini` files
/// untouched). Returns `true` when something changed.
pub fn remove_folder_icon(folder: &Path) -> Result<bool, AppError> {
    let ini_path = folder.join(DESKTOP_INI_NAME);
    let icon_path = folder.join(".easyfolder").join(ICON_FILE_NAME);
    let ini_is_ours = fs::read(&ini_path).map(|d| is_ours_ini(&d)).unwrap_or(false);
    let icon_exists = icon_path.is_file();
    if !ini_is_ours && !icon_exists {
        return Ok(false);
    }
    if ini_is_ours {
        fs::remove_file(&ini_path).map_err(|e| AppError::io("remove folder desktop.ini", &e))?;
    }
    if icon_exists {
        let _ = fs::remove_file(&icon_path);
    }
    if ini_is_ours {
        let attrs = get_attrs(folder);
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_READONLY.0) != 0 {
            let _ = set_attrs(folder, attrs & !FILE_ATTRIBUTE_READONLY.0);
        }
    }
    notify_icon_changed(folder);
    Ok(true)
}

/// Applies or removes the custom icon according to the global setting.
pub fn apply_for_enabled(folder: &Path, enabled: bool) -> Result<bool, AppError> {
    if enabled {
        ensure_folder_icon(folder)
    } else {
        remove_folder_icon(folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_writes_icon_and_desktop_ini_then_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("工具箱");
        fs::create_dir_all(folder.join(".easyfolder")).unwrap();

        assert!(ensure_folder_icon(&folder).unwrap());
        assert_eq!(
            fs::read(folder.join(".easyfolder").join(ICON_FILE_NAME)).unwrap(),
            FOLDER_ICON_BYTES
        );
        let ini = decode_text(&fs::read(folder.join(DESKTOP_INI_NAME)).unwrap());
        assert!(ini.contains(MARKER));
        assert!(ini.contains("IconResource=.easyfolder\\easyfolder.ico,0"));
        let attrs = get_attrs(&folder);
        assert_ne!(attrs & FILE_ATTRIBUTE_READONLY.0, 0);

        // Second call is a no-op (no pointless Shell notifications/writes).
        assert!(!ensure_folder_icon(&folder).unwrap());

        assert!(remove_folder_icon(&folder).unwrap());
        assert!(!folder.join(DESKTOP_INI_NAME).exists());
        assert!(!folder.join(".easyfolder").join(ICON_FILE_NAME).exists());
        assert_eq!(get_attrs(&folder) & FILE_ATTRIBUTE_READONLY.0, 0);
        assert!(!remove_folder_icon(&folder).unwrap());
    }

    #[test]
    fn foreign_desktop_ini_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("UserFolder");
        fs::create_dir_all(folder.join(".easyfolder")).unwrap();
        let foreign = b"[.ShellClassInfo]\r\nIconResource=C:\\Custom\\mine.ico,0\r\n";
        fs::write(folder.join(DESKTOP_INI_NAME), foreign).unwrap();

        assert!(!ensure_folder_icon(&folder).unwrap());
        assert_eq!(fs::read(folder.join(DESKTOP_INI_NAME)).unwrap(), foreign);
        assert!(!folder.join(".easyfolder").join(ICON_FILE_NAME).exists());
        assert!(!remove_folder_icon(&folder).unwrap());
        assert_eq!(fs::read(folder.join(DESKTOP_INI_NAME)).unwrap(), foreign);
    }

    #[test]
    fn non_easyfolder_dirs_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("Plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(!ensure_folder_icon(&plain).unwrap());
        assert!(!plain.join(DESKTOP_INI_NAME).exists());
    }
}
