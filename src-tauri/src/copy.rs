//! Rust-side copy table for native UI (tray menu / toast payloads / rename backend).
//! Mirrors `src/shared/copy.ts` (docs/01 §11). Keep keys and wording in sync.

pub const TRAY_TOOLTIP: &str = "EasyFolder";
pub const TRAY_NEW_FOLDER: &str = "新建简易文件夹";
pub const TRAY_SHOW_TILES: &str = "显示桌面磁贴";
pub const TRAY_AUTOSTART: &str = "开机自启";
pub const TRAY_SETTINGS: &str = "设置…";
pub const TRAY_QUIT: &str = "退出";

pub const ONBOARDING_TITLE: &str = "这是你的简易文件夹";
pub const ONBOARDING_LINE1: &str = "把桌面图标拖到图标上，或打开后点“+”添加";
pub const ONBOARDING_LINE2: &str = "单击打开 · 右键重命名或删除";

pub const TOAST_ADDED_TO_TILE: &str = "已添加 {count} 项";
pub const TOAST_DUPLICATE_ONLY: &str = "这些项目已在文件夹中";
pub const TOAST_DUPLICATE_PARTIAL: &str = "部分项目已在文件夹中";
pub const TOAST_UNSUPPORTED_ITEM: &str = "暂不支持添加这个系统项目";
pub const TOAST_NESTED_FOLDER: &str = "不能把简易文件夹添加到另一个简易文件夹中";
pub const TOAST_SHORTCUT_ADD_FAILED: &str = "快捷方式添加失败";
pub const TOAST_ACCESS_DENIED: &str = "无法访问该项目";
pub const TOAST_FOLDER_DELETE_FAILED: &str = "无法删除文件夹";
pub const TOAST_MIGRATION_PARTIAL: &str = "旧配置已备份，部分项目未能迁移";
pub const TOAST_CONFIG_RECOVERED: &str = "配置已损坏，已恢复默认设置";
pub const TOAST_BACKUP_RESTORED: &str = "配置已损坏，已从备份恢复";
pub const TOAST_AUTOSTART_FAILED: &str = "无法修改开机自启设置";

/// Expands `已添加 {count} 项`.
pub fn added_to_tile(count: usize) -> String {
    TOAST_ADDED_TO_TILE.replace("{count}", &count.to_string())
}

/// Maps `RecoveryNotice::copy_key()` to its display text.
pub fn recovery_message(copy_key: &str) -> &'static str {
    match copy_key {
        "toast.backup_restored" => TOAST_BACKUP_RESTORED,
        "toast.migration_partial" => TOAST_MIGRATION_PARTIAL,
        _ => TOAST_CONFIG_RECOVERED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_to_tile_interpolates_count() {
        assert_eq!(added_to_tile(3), "已添加 3 项");
    }

    #[test]
    fn recovery_keys_map_to_copy() {
        assert_eq!(
            recovery_message("toast.backup_restored"),
            TOAST_BACKUP_RESTORED
        );
        assert_eq!(
            recovery_message("toast.config_recovered"),
            TOAST_CONFIG_RECOVERED
        );
        assert_eq!(
            recovery_message("toast.migration_partial"),
            TOAST_MIGRATION_PARTIAL
        );
        assert_eq!(
            recovery_message("toast.unknown"),
            TOAST_CONFIG_RECOVERED
        );
    }
}
