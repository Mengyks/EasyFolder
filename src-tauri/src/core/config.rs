//! Config load/parse/migrate + Windows folder-name validation.
//! See docs/02 §5 and docs/01 §4.1.

use crate::core::errors::AppError;
use crate::core::legacy::LegacyConfigV1;
use crate::core::model::*;
use serde_json::Value;
use std::collections::HashSet;

pub const CONFIG_FILE: &str = "config.json";
pub const CONFIG_BAK_FILE: &str = "config.bak.json";
pub const CONFIG_TMP_FILE: &str = "config.tmp";
pub const CONFIG_UNSUPPORTED_FILE: &str = "config.unsupported.json";
pub const CONFIG_LEGACY_FILE: &str = "config.legacy.json";

pub const DEFAULT_FOLDER_NAME: &str = "新建文件夹";
pub const MAX_FOLDER_NAME_CHARS: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// Config was written by a newer (unsupported) version.
    UnsupportedVersion(i64),
    Parse(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::UnsupportedVersion(v) => {
                write!(f, "unsupported config version {v}")
            }
            ConfigError::Parse(msg) => write!(f, "invalid config: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Result of migrating a raw config value to the current `AppConfig`.
#[derive(Debug, Clone)]
pub struct MigratedConfig {
    pub config: AppConfig,
    /// Present when the input was a legacy v1 config with folders to migrate.
    pub legacy: Option<LegacyConfigV1>,
}

/// Applies `Value -> { AppConfig(v2), optional legacy v1 }`.
/// v1 (missing version treated as 1) is backed up / migrated; v2 is loaded directly.
pub fn migrate(raw: Value) -> Result<MigratedConfig, ConfigError> {
    let object = raw
        .as_object()
        .ok_or_else(|| ConfigError::Parse("root must be a JSON object".into()))?;

    let version = match object.get("version") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_i64()
            .ok_or_else(|| ConfigError::Parse("version must be an integer".into()))?,
    };

    if version > CONFIG_VERSION as i64 {
        return Err(ConfigError::UnsupportedVersion(version));
    }
    if version < 1 {
        return Err(ConfigError::Parse(format!(
            "unsupported config version {version}"
        )));
    }

    if version == 1 {
        let legacy: LegacyConfigV1 =
            serde_json::from_value(raw).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let settings = legacy.settings.clone();
        return Ok(MigratedConfig {
            config: AppConfig {
                version: CONFIG_VERSION,
                settings,
            },
            legacy: Some(legacy),
        });
    }

    // version == 2
    let mut config: AppConfig =
        serde_json::from_value(raw).map_err(|e| ConfigError::Parse(e.to_string()))?;
    config.version = CONFIG_VERSION;
    Ok(MigratedConfig {
        config,
        legacy: None,
    })
}

pub fn parse_config_text(text: &str) -> Result<MigratedConfig, ConfigError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let raw: Value = serde_json::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
    migrate(raw)
}

pub fn serialize_config(config: &AppConfig) -> Result<String, AppError> {
    let mut text = serde_json::to_string_pretty(config)
        .map_err(|e| AppError::io_error("failed to serialize config").with_detail(e.to_string()))?;
    text.push('\n');
    Ok(text)
}

const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// True if `name` (already trimmed) is a legal in-app folder name per docs/01 §4.1:
/// 1–24 Unicode chars, Windows file/folder naming rules (illegal chars, reserved
/// names, trailing space/dot, control chars).
pub fn is_valid_folder_name(name: &str) -> bool {
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_FOLDER_NAME_CHARS {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return false;
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return false;
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED_NAMES
        .iter()
        .any(|r| stem.eq_ignore_ascii_case(r))
    {
        return false;
    }
    true
}

/// True if a name is a legal *Windows filesystem* folder name (no 24-char UI cap).
/// Used for external names / migration sanitization.
pub fn is_valid_windows_folder_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return false;
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return false;
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    !RESERVED_NAMES.iter().any(|r| stem.eq_ignore_ascii_case(r))
}

/// Smallest available default name given the lowercase set of desktop top-level names:
/// `新建文件夹`, then Windows-style `新建文件夹 (2)`, `新建文件夹 (3)`, ...
pub fn next_default_name(used_lowercase: &HashSet<String>) -> String {
    let mut n: u64 = 1;
    loop {
        let candidate = if n == 1 {
            DEFAULT_FOLDER_NAME.to_string()
        } else {
            format!("{DEFAULT_FOLDER_NAME} ({n})")
        };
        if !used_lowercase.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_config_migrates_to_v2_and_keeps_legacy() {
        let raw = serde_json::json!({
            "version": 1,
            "settings": { "tilesVisible": false, "firstRunDone": true },
            "folders": [
                { "id": "11111111-1111-4111-8111-111111111111", "name": "旧文件夹",
                  "tile": { "monitorId": "m", "x": 1, "y": 2 },
                  "popup": { "width": 420, "height": 360 }, "items": [] }
            ]
        });
        let migrated = migrate(raw).unwrap();
        assert_eq!(migrated.config.version, 2);
        assert!(!migrated.config.settings.tiles_visible);
        assert!(migrated.config.settings.first_run_done);
        let legacy = migrated.legacy.expect("legacy folders kept");
        assert_eq!(legacy.folders.len(), 1);
        assert_eq!(legacy.folders[0].name, "旧文件夹");
    }

    #[test]
    fn v2_config_loads_without_legacy() {
        let raw = serde_json::json!({ "version": 2, "settings": { "tilesVisible": true } });
        let migrated = migrate(raw).unwrap();
        assert_eq!(migrated.config.version, 2);
        assert!(migrated.legacy.is_none());
        assert!(migrated.config.settings.tiles_visible);
    }

    #[test]
    fn higher_version_is_rejected() {
        let raw = serde_json::json!({ "version": 3, "settings": {} });
        assert!(matches!(
            migrate(raw),
            Err(ConfigError::UnsupportedVersion(3))
        ));
    }

    #[test]
    fn non_object_root_is_parse_error() {
        assert!(matches!(
            migrate(serde_json::json!([1, 2, 3])),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parse_tolerates_bom() {
        let text = format!(
            "\u{feff}{}",
            serde_json::json!({ "version": 2, "settings": {} })
        );
        let migrated = parse_config_text(&text).unwrap();
        assert_eq!(migrated.config.version, 2);
        assert!(migrated.config.settings.tiles_visible);
    }

    #[test]
    fn name_validation_rules() {
        assert!(is_valid_folder_name("新建文件夹"));
        assert!(is_valid_folder_name("a".repeat(24).as_str()));
        assert!(!is_valid_folder_name(&"a".repeat(25)));
        assert!(!is_valid_folder_name(""));
        assert!(!is_valid_folder_name("a\nb"));
        assert!(!is_valid_folder_name("CON"));
        assert!(!is_valid_folder_name("con.txt"));
        assert!(!is_valid_folder_name("COM1"));
        assert!(!is_valid_folder_name("a<b"));
        assert!(!is_valid_folder_name("a/b"));
        assert!(!is_valid_folder_name("abc "));
        assert!(!is_valid_folder_name("abc."));
        // External / Windows-rule validator allows longer names.
        assert!(is_valid_windows_folder_name(&"a".repeat(40)));
    }

    #[test]
    fn next_default_name_uses_windows_suffix_style() {
        let mut used = HashSet::new();
        assert_eq!(next_default_name(&used), "新建文件夹");
        used.insert("新建文件夹".to_string());
        assert_eq!(next_default_name(&used), "新建文件夹 (2)");
        used.insert("新建文件夹 (3)".to_string());
        assert_eq!(next_default_name(&used), "新建文件夹 (2)");
        used.remove("新建文件夹 (2)");
        used.insert("新建文件夹 (2)".to_string());
        used.insert("新建文件夹 (4)".to_string());
        assert_eq!(next_default_name(&used), "新建文件夹 (5)");
    }

    #[test]
    fn v2_roundtrip_keeps_camel_case() {
        let cfg = AppConfig {
            version: 2,
            settings: AppSettings {
                autostart: true,
                tiles_visible: false,
                first_run_done: true,
                onboarding_done: true,
                ..Default::default()
            },
        };
        let text = serialize_config(&cfg).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["settings"]["tilesVisible"], false);
        let parsed = parse_config_text(&text).unwrap();
        assert_eq!(parsed.config, cfg);
    }
}
