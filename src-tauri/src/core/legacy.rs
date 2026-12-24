//! Legacy v1 config model (`folders/items` reference list) read only for migration.
//! Parsed during `ConfigStore::load` before config.json is upgraded to version 2.

use crate::core::model::{AppSettings, ItemKind, ItemOrigin, PopupSize};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LegacyTile {
    pub monitor_id: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LegacyItemRef {
    pub id: String,
    pub kind: Option<ItemKind>,
    pub display_name: String,
    pub target_path: Option<String>,
    pub cache_file: Option<String>,
    pub origin_path: Option<String>,
    pub app_id: Option<String>,
    pub icon_cache: Option<String>,
    pub added_at: String,
    pub origin: ItemOrigin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LegacyFolder {
    pub id: String,
    pub name: String,
    pub tile: LegacyTile,
    pub popup: PopupSize,
    pub items: Vec<LegacyItemRef>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LegacyConfigV1 {
    pub version: u32,
    pub settings: AppSettings,
    pub folders: Vec<LegacyFolder>,
}
