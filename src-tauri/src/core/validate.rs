//! Stateless validation / normalization helpers for M1 (docs/04).

use crate::core::config::{is_valid_folder_name, MAX_FOLDER_NAME_CHARS};
use crate::core::errors::AppError;
use crate::util::win::{as_pcwstr, to_wide, wide_to_string};
use std::path::{Component, Path, PathBuf};
use windows::Win32::Storage::FileSystem::GetFullPathNameW;

/// Validates a new folder name per docs/01 §4.1 (Windows naming rules + UI 1–24
/// char cap + case-insensitive desktop uniqueness). Returns the trimmed name.
pub fn validate_new_name<'a>(
    raw: &str,
    other_names: impl Iterator<Item = &'a str>,
) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(AppError::invalid_name("folder name cannot be empty"));
    }
    if name.chars().count() > MAX_FOLDER_NAME_CHARS {
        return Err(AppError::invalid_name(format!(
            "folder name cannot exceed {MAX_FOLDER_NAME_CHARS} characters"
        )));
    }
    if !is_valid_folder_name(name) {
        return Err(AppError::invalid_name(
            "folder name contains invalid characters or is reserved",
        ));
    }
    let lower = name.to_lowercase();
    if other_names.into_iter().any(|other| other.trim().to_lowercase() == lower) {
        return Err(AppError::duplicate_name("duplicate folder name"));
    }
    Ok(name.to_string())
}

/// True if `target` looks like an absolute filesystem path (drive-absolute or UNC).
pub fn is_filesystem_abs_path(target: &str) -> bool {
    let bytes = target.as_bytes();
    let drive_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    drive_abs || target.starts_with("\\\\")
}

/// Normalizes a user-supplied path through the Windows full-path API
/// (`GetFullPathNameW`): resolves `.` / `..`, unifies separators, keeps it absolute.
/// Strips a `\\?\` verbatim prefix so stored paths stay human-readable.
pub fn normalize_windows_path(input: &str) -> Result<PathBuf, AppError> {
    if input.trim().is_empty() || input.contains('\0') {
        return Err(AppError::invalid_argument("empty or invalid path"));
    }
    let raw = Path::new(input);
    if !raw.is_absolute() {
        return Err(AppError::invalid_argument(format!(
            "path is not absolute: {input}"
        )));
    }
    let wide = to_wide(input);
    let mut buffer = vec![0u16; 32768];
    // SAFETY: valid wide input and an owned output buffer; no pointers escape.
    let len = unsafe { GetFullPathNameW(as_pcwstr(&wide), Some(&mut buffer), None) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(AppError::invalid_argument(format!(
            "GetFullPathNameW failed for {input}"
        )));
    }
    let full = wide_to_string(&buffer[..len]);
    Ok(strip_verbatim_prefix(&full))
}

fn strip_verbatim_prefix(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        PathBuf::from(path)
    }
}

/// Lowercase, backslash-normalized comparison key for absolute paths.
pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// Lowercase, backslash-normalized key for data-dir-relative paths (`links\...`, `icons\...`).
pub fn rel_key(rel: &str) -> String {
    rel.replace('/', "\\")
        .trim_start_matches(".\\")
        .to_lowercase()
}

/// Joins a config-relative path only if it stays inside `base` (no `..`, no root/prefix).
pub fn safe_join(base: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if path.as_os_str().is_empty() {
        return None;
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(base.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_validation_rules() {
        assert!(validate_new_name("  开发工具  ", std::iter::empty()).unwrap() == "开发工具");
        assert_eq!(
            validate_new_name("", std::iter::empty()).unwrap_err().code,
            crate::core::errors::codes::INVALID_NAME
        );
        assert_eq!(
            validate_new_name("   \t ", std::iter::empty()).unwrap_err().code,
            crate::core::errors::codes::INVALID_NAME
        );
        let ok24 = "a".repeat(24);
        assert!(validate_new_name(&ok24, std::iter::empty()).is_ok());
        assert_eq!(
            validate_new_name(&"a".repeat(25), std::iter::empty())
                .unwrap_err()
                .code,
            crate::core::errors::codes::INVALID_NAME
        );
        assert_eq!(
            validate_new_name("a\nb", std::iter::empty()).unwrap_err().code,
            crate::core::errors::codes::INVALID_NAME
        );
        assert_eq!(
            validate_new_name("a\u{2028}b", std::iter::empty())
                .unwrap_err()
                .code,
            crate::core::errors::codes::INVALID_NAME
        );
        assert_eq!(
            validate_new_name("Tool", ["tool"].into_iter())
                .unwrap_err()
                .code,
            crate::core::errors::codes::DUPLICATE_NAME
        );
        assert_eq!(
            validate_new_name("tool", ["开发工具", "tool"].into_iter())
                .unwrap_err()
                .code,
            crate::core::errors::codes::DUPLICATE_NAME
        );
        for bad in ["CON", "a/b", "a<b", "abc.", "COM1"] {
            assert_eq!(
                validate_new_name(bad, std::iter::empty()).unwrap_err().code,
                crate::core::errors::codes::INVALID_NAME,
                "bad={bad:?}"
            );
        }
    }

    #[test]
    fn path_normalization_resolves_dots_and_rejects_relative() {
        let err = normalize_windows_path("relative\\path").unwrap_err();
        assert_eq!(err.code, crate::core::errors::codes::INVALID_ARGUMENT);
        assert!(normalize_windows_path("   ").is_err());

        let full = normalize_windows_path("C:\\Windows\\System32\\..\\win.ini").unwrap();
        assert_eq!(
            full.to_string_lossy().to_lowercase(),
            "c:\\windows\\win.ini"
        );
        assert!(is_filesystem_abs_path(&full.to_string_lossy()));
    }

    #[test]
    fn filesystem_path_detection() {
        assert!(is_filesystem_abs_path("C:\\Windows\\notepad.exe"));
        assert!(is_filesystem_abs_path("C:/Windows/notepad.exe"));
        assert!(is_filesystem_abs_path("\\\\server\\share\\x"));
        assert!(!is_filesystem_abs_path("https://example.com"));
        assert!(!is_filesystem_abs_path("notepad.exe"));
        assert!(!is_filesystem_abs_path("C:relative"));
    }

    #[test]
    fn safe_join_and_rel_keys() {
        let base = Path::new("D:\\data");
        assert!(safe_join(base, "links\\a.lnk").is_some());
        assert!(safe_join(base, "..\\config.json").is_none());
        assert!(safe_join(base, "C:\\x").is_none());
        assert!(safe_join(base, "").is_none());
        assert_eq!(rel_key("Links/A.LNK"), "links\\a.lnk");
        assert_eq!(rel_key(".\\icons\\x.png"), "icons\\x.png");
        assert_eq!(path_key(Path::new("C:/Windows/WIN.INI")), "c:\\windows\\win.ini");
    }
}
