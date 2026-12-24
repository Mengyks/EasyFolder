//! `.easyfolder\meta.json` read / validate / atomic write (docs/02 §5.3).

use crate::core::errors::AppError;
use crate::core::model::{
    FolderMeta, PopupSize, DEFAULT_POPUP_HEIGHT, DEFAULT_POPUP_WIDTH, META_SCHEMA_VERSION,
};
use crate::util::time::now_iso_utc;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    SetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
};

pub const META_DIR: &str = ".easyfolder";
pub const META_FILE: &str = "meta.json";
pub const META_TMP_FILE: &str = "meta.json.tmp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaError {
    Missing,
    Corrupt(String),
}

impl std::fmt::Display for MetaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MetaError::Missing => write!(f, "meta.json is missing"),
            MetaError::Corrupt(msg) => write!(f, "meta.json is invalid: {msg}"),
        }
    }
}

impl std::error::Error for MetaError {}

pub fn meta_dir(folder: &Path) -> PathBuf {
    folder.join(META_DIR)
}

pub fn meta_path(folder: &Path) -> PathBuf {
    meta_dir(folder).join(META_FILE)
}

/// Reads and validates `<folder>\.easyfolder\meta.json`.
pub fn read_meta(folder: &Path) -> Result<FolderMeta, MetaError> {
    let path = meta_path(folder);
    if !path.is_file() {
        return Err(MetaError::Missing);
    }
    let bytes = fs::read(&path).map_err(|e| MetaError::Corrupt(format!("read failed: {e}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|e| MetaError::Corrupt(format!("invalid UTF-8: {e}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut meta: FolderMeta =
        serde_json::from_str(text).map_err(|e| MetaError::Corrupt(e.to_string()))?;
    validate_meta(&mut meta)?;
    Ok(meta)
}

fn validate_meta(meta: &mut FolderMeta) -> Result<(), MetaError> {
    if meta.schema_version != META_SCHEMA_VERSION {
        return Err(MetaError::Corrupt(format!(
            "unsupported schemaVersion {}",
            meta.schema_version
        )));
    }
    uuid::Uuid::parse_str(meta.id.trim())
        .map_err(|_| MetaError::Corrupt("id is not a valid UUID".into()))?;
    meta.id = meta.id.trim().to_string();

    if !meta.popup.width.is_finite() || meta.popup.width <= 0.0 {
        meta.popup.width = DEFAULT_POPUP_WIDTH;
    }
    if !meta.popup.height.is_finite() || meta.popup.height <= 0.0 {
        meta.popup.height = DEFAULT_POPUP_HEIGHT;
    }
    if meta.created_at.is_empty() {
        meta.created_at = now_iso_utc();
    }
    if meta.updated_at.is_empty() {
        meta.updated_at = meta.created_at.clone();
    }
    if let Some(order) = &meta.item_order {
        // Keep only sane, unique, non-empty file names; actual existence is
        // checked against the directory in folders.rs.
        let mut seen = std::collections::HashSet::new();
        let mut cleaned = Vec::with_capacity(order.len());
        for name in order {
            let trimmed = name.trim();
            if trimmed.is_empty() || trimmed.contains(['/', '\\']) || trimmed == ".." {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if seen.insert(lower) {
                cleaned.push(trimmed.to_string());
            }
        }
        meta.item_order = if cleaned.is_empty() { None } else { Some(cleaned) };
    }
    if let Some(fb) = &meta.desktop_fallback {
        // Basic sanity; grid coordinates are non-negative (u32 enforced by type).
        let _ = fb;
    }
    Ok(())
}

/// Writes `<folder>\.easyfolder\meta.json` atomically. Caller owns serialization
/// (core folds all updates for one folder under its lock).
pub fn write_meta(folder: &Path, meta: &FolderMeta) -> Result<(), AppError> {
    let dir = meta_dir(folder);
    fs::create_dir_all(&dir).map_err(|e| AppError::io("create .easyfolder", &e))?;
    let mut to_write = meta.clone();
    to_write.schema_version = META_SCHEMA_VERSION;
    // Keep timestamps sane.
    if to_write.created_at.is_empty() {
        to_write.created_at = now_iso_utc();
    }
    if to_write.updated_at.is_empty() {
        to_write.updated_at = to_write.created_at.clone();
    }
    let mut text = serde_json::to_string_pretty(&to_write)
        .map_err(|e| AppError::io_error("serialize meta.json").with_detail(e.to_string()))?;
    text.push('\n');
    let tmp = dir.join(META_TMP_FILE);
    {
        let mut file = fs::File::create(&tmp).map_err(|e| AppError::io("create meta tmp", &e))?;
        file.write_all(text.as_bytes())
            .map_err(|e| AppError::io("write meta tmp", &e))?;
        file.flush().map_err(|e| AppError::io("flush meta tmp", &e))?;
        file.sync_all().map_err(|e| AppError::io("sync meta tmp", &e))?;
    }
    let dest = dir.join(META_FILE);
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io("replace meta.json", &e));
    }
    let _ = ensure_meta_dir_attrs(&dir);
    Ok(())
}

/// Creates the hidden `.easyfolder` directory and writes initial meta atomically.
pub fn create_meta_dir(folder: &Path, meta: &FolderMeta) -> Result<(), AppError> {
    let dir = meta_dir(folder);
    fs::create_dir_all(&dir).map_err(|e| AppError::io("create .easyfolder", &e))?;
    let _ = ensure_meta_dir_attrs(&dir);
    write_meta(folder, meta)
}

/// Ensures `.easyfolder` carries Hidden + System (keeps DIRECTORY bit).
pub fn ensure_meta_dir_attrs(dir: &Path) -> Result<(), AppError> {
    let h = windows::core::HSTRING::from(dir.to_string_lossy().into_owned());
    // SAFETY: plain attribute call with a valid wide path.
    unsafe {
        SetFileAttributesW(
            &h,
            FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM,
        )
        .map_err(|e| AppError::io_error("set .easyfolder attributes").with_detail(e.to_string()))?;
    }
    Ok(())
}

pub fn is_easyfolder_dir(folder: &Path) -> bool {
    meta_path(folder).is_file()
}

pub fn default_popup_size() -> PopupSize {
    PopupSize::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_roundtrip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let meta = FolderMeta::new(uuid::Uuid::new_v4().to_string(), now_iso_utc());
        create_meta_dir(folder, &meta).unwrap();
        let read = read_meta(folder).unwrap();
        assert_eq!(read.id, meta.id);
        assert_eq!(read.schema_version, 1);
        assert_eq!(read.popup.width, 400.0);
        assert!(is_easyfolder_dir(folder));
    }

    #[test]
    fn corrupt_or_missing_meta_is_not_treated_as_easyfolder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        assert!(matches!(read_meta(folder), Err(MetaError::Missing)));
        fs::create_dir_all(meta_dir(folder)).unwrap();
        fs::write(meta_path(folder), "{not json").unwrap();
        assert!(matches!(read_meta(folder), Err(MetaError::Corrupt(_))));
        fs::write(
            meta_path(folder),
            r#"{"schemaVersion":1,"id":"not-a-uuid"}"#,
        )
        .unwrap();
        assert!(matches!(read_meta(folder), Err(MetaError::Corrupt(_))));
        fs::write(meta_path(folder), r#"{"schemaVersion":2,"id":"x"}"#).unwrap();
        assert!(matches!(read_meta(folder), Err(MetaError::Corrupt(_))));
    }

    #[test]
    fn invalid_popup_and_order_are_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let id = uuid::Uuid::new_v4().to_string();
        fs::create_dir_all(meta_dir(folder)).unwrap();
        fs::write(
            meta_path(folder),
            format!(
                r#"{{"schemaVersion":1,"id":"{id}","popup":{{"width":0,"height":-5}},"itemOrder":["a.lnk","a.lnk","bad\\name",""]}}"#
            ),
        )
        .unwrap();
        let meta = read_meta(folder).unwrap();
        assert_eq!((meta.popup.width, meta.popup.height), (400.0, 340.0));
        assert_eq!(meta.item_order.unwrap(), vec!["a.lnk".to_string()]);
    }
}
