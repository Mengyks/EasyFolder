//! Core data model. Mirrors docs/02-architecture-and-contracts.md §5 / §7.
//! TypeScript counterparts: src/shared/types.ts.

use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 2;
pub const META_SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_POPUP_WIDTH: f64 = 400.0;
pub const DEFAULT_POPUP_HEIGHT: f64 = 340.0;
pub const MIN_POPUP_WIDTH: f64 = 320.0;
pub const MIN_POPUP_HEIGHT: f64 = 260.0;

// ---------- metadata / config (§5.2 / §5.3) ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    Link,
    File,
    Folder,
    ShellApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ItemOrigin {
    #[default]
    DesktopDrop,
    PopupDrop,
    FileDialog,
    FolderDialog,
    AppPicker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    Ok,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupSize {
    pub width: f64,
    pub height: f64,
}

impl Default for PopupSize {
    fn default() -> Self {
        Self {
            width: DEFAULT_POPUP_WIDTH,
            height: DEFAULT_POPUP_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopFallback {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_id: Option<String>,
    pub col: u32,
    pub row: u32,
}

/// `.easyfolder\meta.json` (schemaVersion 1). Stable folder identity + folder-local state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMeta {
    pub schema_version: u32,
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub popup: PopupSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_order: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_fallback: Option<DesktopFallback>,
    /// Unknown fields are preserved on write-back.
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl FolderMeta {
    pub fn new(id: String, now: String) -> Self {
        Self {
            schema_version: META_SCHEMA_VERSION,
            id,
            created_at: now.clone(),
            updated_at: now,
            popup: PopupSize::default(),
            item_order: None,
            desktop_fallback: None,
            extra: serde_json::Map::new(),
        }
    }
}

/// Global UI theme (docs/02 §5.2 settings.theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiTheme {
    #[default]
    System,
    Light,
    Dark,
    Depth,
    Transparent,
}

/// Popup window corner style (docs/02 §5.2 settings.popupCorners).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PopupCorners {
    #[default]
    Rounded,
    Square,
}

pub const DEFAULT_GRID_ICON_SIZE: u32 = 48;
pub const MIN_GRID_ICON_SIZE: u32 = 32;
pub const MAX_GRID_ICON_SIZE: u32 = 72;

pub fn clamp_grid_icon_size(size: u32) -> u32 {
    size.clamp(MIN_GRID_ICON_SIZE, MAX_GRID_ICON_SIZE)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub autostart: bool,
    pub tiles_visible: bool,
    pub first_run_done: bool,
    pub onboarding_done: bool,
    pub theme: UiTheme,
    pub popup_corners: PopupCorners,
    pub grid_icon_size: u32,
    pub custom_folder_icon: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            autostart: false,
            tiles_visible: true,
            first_run_done: false,
            onboarding_done: false,
            theme: UiTheme::System,
            popup_corners: PopupCorners::Rounded,
            grid_icon_size: DEFAULT_GRID_ICON_SIZE,
            custom_folder_icon: true,
        }
    }
}

impl AppSettings {
    pub fn default_config() -> Self {
        Self::default()
    }
}

/// Partial update payload for `update_settings` (all fields optional).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsPatch {
    pub autostart: Option<bool>,
    pub theme: Option<UiTheme>,
    pub popup_corners: Option<PopupCorners>,
    pub grid_icon_size: Option<u32>,
    pub custom_folder_icon: Option<bool>,
}

/// `config.json` v2: application settings only. Folder identities/content live on
/// the desktop (`<folder>\.easyfolder\meta.json` + real directory entries).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub version: u32,
    pub settings: AppSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            settings: AppSettings::default_config(),
        }
    }
}

impl AppConfig {
    pub fn default_config() -> Self {
        Self::default()
    }
}

// ---------- internal folder registry entry ----------

#[derive(Debug, Clone, PartialEq)]
pub struct FolderEntry {
    pub id: String,
    pub name: String,
    pub path: std::path::PathBuf,
    pub meta: FolderMeta,
}

// ---------- monitors / geometry (§6) ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorWorkArea {
    pub monitor_id: String,
    /// Virtual-desktop physical coordinates (native layer / window placement only).
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub monitor_id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

// ---------- frontend-visible view types (§7.1) ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    /// File name inside the EasyFolder folder (basename, unique, case-insensitive).
    pub id: String,
    pub kind: ItemKind,
    pub display_name: String,
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    pub icon_url: String,
    pub status: ItemStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDetail {
    pub id: String,
    pub name: String,
    pub items: Vec<ItemView>,
    pub popup: PopupSize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AddRejectCode {
    UnsupportedItem,
    NotFound,
    AccessDenied,
    ShortcutCopyFailed,
    NestedFolder,
    InvalidPath,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRejection {
    pub path: String,
    pub code: AddRejectCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddResult {
    pub folder_id: String,
    pub added: Vec<ItemView>,
    pub skipped_duplicates: Vec<String>,
    pub rejected: Vec<AddRejection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerApp {
    pub app_id: String,
    pub name: String,
    pub icon_url: String,
    pub already_added: bool,
}

// ---------- IPC response types (§7.2) ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameFolderResult {
    pub folder_id: String,
    pub name: String,
}

/// Result of moving an item out of an EasyFolder or copying its shortcut to the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopExportResult {
    pub desktop_name: String,
    pub desktop_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveItemsResult {
    pub removed_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkResponse {
    pub ok: bool,
}

impl OkResponse {
    pub fn ok() -> Self {
        Self { ok: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleMaximizeResult {
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchResponse {
    pub launched: bool,
}

/// `pick_and_add` returns either an AddResult or `{ "cancelled": true }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PickAndAddResult {
    Cancelled { cancelled: bool },
    Added(AddResult),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerAppsResult {
    pub apps: Vec<PickerApp>,
}

// ---------- toast payload (§7.3) ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToastLayout {
    Single,
    Onboarding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToastTone {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastPayload {
    pub toast_id: String,
    pub layout: ToastLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    pub tone: ToastTone,
    pub duration_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_kind_serializes_to_contract_values() {
        assert_eq!(serde_json::to_string(&ItemKind::Link).unwrap(), "\"link\"");
        assert_eq!(serde_json::to_string(&ItemKind::File).unwrap(), "\"file\"");
        assert_eq!(serde_json::to_string(&ItemKind::Folder).unwrap(), "\"folder\"");
        assert_eq!(
            serde_json::to_string(&ItemKind::ShellApp).unwrap(),
            "\"shellApp\""
        );
    }

    #[test]
    fn item_origin_serializes_to_kebab_case() {
        assert_eq!(
            serde_json::to_string(&ItemOrigin::DesktopDrop).unwrap(),
            "\"desktop-drop\""
        );
        assert_eq!(
            serde_json::to_string(&ItemOrigin::FolderDialog).unwrap(),
            "\"folder-dialog\""
        );
        assert_eq!(
            serde_json::to_string(&ItemOrigin::AppPicker).unwrap(),
            "\"app-picker\""
        );
    }

    #[test]
    fn add_reject_code_nested_folder() {
        assert_eq!(
            serde_json::to_string(&AddRejectCode::NestedFolder).unwrap(),
            "\"NESTED_FOLDER\""
        );
    }

    #[test]
    fn meta_roundtrip_preserves_optional_fields_and_extra() {
        let mut extra = serde_json::Map::new();
        extra.insert("futureField".into(), serde_json::json!(42));
        let meta = FolderMeta {
            schema_version: 1,
            id: "7f0c2a1e-8f0b-4d7e-9a0e-6a2c5f0d9b11".into(),
            created_at: "2026-12-23T08:00:00Z".into(),
            updated_at: "2026-12-23T08:05:00Z".into(),
            popup: PopupSize { width: 420.0, height: 360.0 },
            item_order: Some(vec!["a.lnk".into()]),
            desktop_fallback: Some(DesktopFallback { monitor_id: None, col: 2, row: 3 }),
            extra,
        };
        let value = serde_json::to_value(&meta).unwrap();
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["desktopFallback"]["col"], 2);
        let again: FolderMeta = serde_json::from_value(value).unwrap();
        assert_eq!(again, meta);
    }

    #[test]
    fn pick_and_add_result_is_untagged() {
        let cancelled = PickAndAddResult::Cancelled { cancelled: true };
        assert_eq!(
            serde_json::to_string(&cancelled).unwrap(),
            r#"{"cancelled":true}"#
        );
    }

    #[test]
    fn app_settings_defaults_and_roundtrip_appearance() {
        let d = AppSettings::default();
        assert_eq!(d.theme, UiTheme::System);
        assert_eq!(d.popup_corners, PopupCorners::Rounded);
        assert_eq!(d.grid_icon_size, DEFAULT_GRID_ICON_SIZE);
        assert!(d.custom_folder_icon);

        // Older configs without appearance fields fall back to defaults.
        let old: AppConfig =
            serde_json::from_str(r#"{"version":2,"settings":{"tilesVisible":false}}"#).unwrap();
        assert!(!old.settings.tiles_visible);
        assert_eq!(old.settings.theme, UiTheme::System);
        assert_eq!(old.settings.grid_icon_size, DEFAULT_GRID_ICON_SIZE);
        assert!(old.settings.custom_folder_icon);

        let cfg = AppConfig {
            version: CONFIG_VERSION,
            settings: AppSettings {
                theme: UiTheme::Depth,
                popup_corners: PopupCorners::Square,
                grid_icon_size: 64,
                custom_folder_icon: false,
                ..Default::default()
            },
        };
        let value = serde_json::to_value(&cfg).unwrap();
        assert_eq!(value["settings"]["theme"], "depth");
        assert_eq!(value["settings"]["popupCorners"], "square");
        assert_eq!(value["settings"]["gridIconSize"], 64);
        assert_eq!(value["settings"]["customFolderIcon"], false);
        let back: AppConfig = serde_json::from_value(value).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(clamp_grid_icon_size(10), MIN_GRID_ICON_SIZE);
        assert_eq!(clamp_grid_icon_size(999), MAX_GRID_ICON_SIZE);
        assert_eq!(clamp_grid_icon_size(56), 56);
    }

    #[test]
    fn toast_payload_has_no_undo_fields() {
        let p = ToastPayload {
            toast_id: "t".into(),
            layout: ToastLayout::Single,
            message: Some("hi".into()),
            title: None,
            lines: None,
            tone: ToastTone::Info,
            duration_ms: 5000,
        };
        let value = serde_json::to_value(&p).unwrap();
        assert!(value.get("actionLabel").is_none());
        assert!(value.get("actionToken").is_none());
    }
}
