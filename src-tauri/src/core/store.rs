//! ConfigStore — the single writer of `config.json` (docs/02 §5.2 / §5.5).
//!
//! Version 2 holds application settings only; folder metadata lives in
//! `.easyfolder\meta.json` on the desktop (written by core/folders.rs).
//! All mutations are serialized through one mutex: clone → mutate → atomic write
//! → swap, so a failed write never leaves half-committed in-memory state.

use crate::core::config::{
    parse_config_text, serialize_config, ConfigError, CONFIG_BAK_FILE, CONFIG_FILE,
    CONFIG_LEGACY_FILE, CONFIG_TMP_FILE, CONFIG_UNSUPPORTED_FILE,
};
use crate::core::errors::AppError;
use crate::core::legacy::LegacyConfigV1;
use crate::core::model::AppConfig;
use crate::util::time::file_stamp_utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const ICONS_DIR: &str = "icons";
pub const LOGS_DIR: &str = "logs";
/// Legacy link cache directory (migration source only).
pub const LINKS_DIR: &str = "links";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryNotice {
    /// `config.json` was corrupt; recovered from `config.bak.json`.
    BackupRestored,
    /// Both files were corrupt; corrupt file renamed, default config started.
    FallbackDefault,
    /// Config written by a newer version; kept as `config.unsupported.json`.
    UnsupportedVersion,
    /// Legacy v1 config could not be fully migrated; backup kept.
    MigrationPartial,
}

impl RecoveryNotice {
    /// Copy key from docs/01 §11 used by the toast shown after startup.
    pub fn copy_key(self) -> &'static str {
        match self {
            RecoveryNotice::BackupRestored => "toast.backup_restored",
            RecoveryNotice::FallbackDefault => "toast.config_recovered",
            RecoveryNotice::UnsupportedVersion => "toast.config_recovered",
            RecoveryNotice::MigrationPartial => "toast.migration_partial",
        }
    }
}

pub struct LoadOutcome {
    pub store: ConfigStore,
    pub recovery_notice: Option<RecoveryNotice>,
    /// Legacy v1 folders/items to migrate into real desktop folders (backup:
    /// `config.legacy.json`). `config.json` has already been upgraded to v2.
    pub legacy: Option<LegacyConfigV1>,
}

enum LoadedConfig {
    Config(AppConfig),
    Legacy(AppConfig, LegacyConfigV1),
    ParseFailed(String),
    Unsupported(i64),
}

pub struct ConfigStore {
    data_dir: PathBuf,
    state: Mutex<AppConfig>,
}

impl ConfigStore {
    /// Loads (or bootstraps) the config in `data_dir`.
    pub fn load(data_dir: &Path) -> Result<LoadOutcome, AppError> {
        fs::create_dir_all(data_dir).map_err(|e| AppError::io("create data dir", &e))?;
        for sub in [ICONS_DIR, LOGS_DIR] {
            let path = data_dir.join(sub);
            fs::create_dir_all(&path).map_err(|e| AppError::io("create data subdir", &e))?;
        }

        let config_path = data_dir.join(CONFIG_FILE);
        let bak_path = data_dir.join(CONFIG_BAK_FILE);
        let mut recovery_notice: Option<RecoveryNotice> = None;
        let mut legacy: Option<LegacyConfigV1> = None;

        let config: AppConfig = if config_path.exists() {
            match read_config_file(&config_path) {
                LoadedConfig::Config(cfg) => cfg,
                LoadedConfig::Legacy(cfg, old) => {
                    let legacy_path = data_dir.join(CONFIG_LEGACY_FILE);
                    if !legacy_path.exists() {
                        if let Err(e) = fs::copy(&config_path, &legacy_path) {
                            log::error!("failed to back up legacy config: {e}");
                        }
                    }
                    log::info!(
                        "legacy config v1 detected ({} folder(s)); upgrading config.json to v2",
                        old.folders.len()
                    );
                    legacy = Some(old);
                    write_atomic(data_dir, &cfg, false)?;
                    cfg
                }
                LoadedConfig::Unsupported(version) => {
                    log::error!(
                        "config.json version {version} is newer than supported; preserving as {CONFIG_UNSUPPORTED_FILE}"
                    );
                    preserve_unsupported(data_dir, &config_path)?;
                    let default = AppConfig::default_config();
                    write_atomic(data_dir, &default, false)?;
                    recovery_notice = Some(RecoveryNotice::UnsupportedVersion);
                    default
                }
                LoadedConfig::ParseFailed(reason) => {
                    log::error!("config.json is corrupt: {reason}");
                    let backup = if bak_path.exists() {
                        match read_config_file(&bak_path) {
                            LoadedConfig::Config(cfg) | LoadedConfig::Legacy(cfg, _) => Some(cfg),
                            other => {
                                if let LoadedConfig::ParseFailed(r) = other {
                                    log::error!("config.bak.json is corrupt too: {r}");
                                }
                                None
                            }
                        }
                    } else {
                        None
                    };

                    match backup {
                        Some(cfg) => {
                            log::warn!("recovered config from config.bak.json");
                            write_atomic(data_dir, &cfg, false)?;
                            recovery_notice = Some(RecoveryNotice::BackupRestored);
                            cfg
                        }
                        None => {
                            let target = move_corrupt_aside(data_dir, &config_path)?;
                            log::error!(
                                "no valid backup; corrupt config moved to {}",
                                target.display()
                            );
                            let default = AppConfig::default_config();
                            write_atomic(data_dir, &default, false)?;
                            recovery_notice = Some(RecoveryNotice::FallbackDefault);
                            default
                        }
                    }
                }
            }
        } else {
            let default = AppConfig::default_config();
            write_atomic(data_dir, &default, false)?;
            default
        };

        Ok(LoadOutcome {
            store: ConfigStore {
                data_dir: data_dir.to_path_buf(),
                state: Mutex::new(config),
            },
            recovery_notice,
            legacy,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Deep copy of the live snapshot.
    pub fn snapshot(&self) -> AppConfig {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Serialized read-check-mutate-write-commit transaction.
    /// On error (from `f` or disk write) the in-memory snapshot is unchanged.
    pub fn update_immediate<R>(
        &self,
        f: impl FnOnce(&mut AppConfig) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut working = state.clone();
        let result = f(&mut working)?;
        write_atomic(&self.data_dir, &working, true)?;
        *state = working;
        Ok(result)
    }

    /// Kept for lifecycle compatibility: settings writes are already immediate.
    pub fn flush(&self) -> Result<(), AppError> {
        Ok(())
    }
}

// ---------- internals ----------

fn read_config_file(path: &Path) -> LoadedConfig {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return LoadedConfig::ParseFailed(format!("read {}: {e}", path.display())),
    };
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => return LoadedConfig::ParseFailed(format!("invalid UTF-8: {e}")),
    };
    match parse_config_text(&text) {
        Ok(migrated) => match migrated.legacy {
            Some(legacy) => LoadedConfig::Legacy(migrated.config, legacy),
            None => LoadedConfig::Config(migrated.config),
        },
        Err(ConfigError::UnsupportedVersion(v)) => LoadedConfig::Unsupported(v),
        Err(ConfigError::Parse(msg)) => LoadedConfig::ParseFailed(msg),
    }
}

fn preserve_unsupported(data_dir: &Path, config_path: &Path) -> Result<(), AppError> {
    let dst = data_dir.join(CONFIG_UNSUPPORTED_FILE);
    if dst.exists() {
        let _ = fs::remove_file(&dst);
    }
    match fs::copy(config_path, &dst) {
        Ok(_) => Ok(()),
        Err(_) => fs::rename(config_path, &dst)
            .map(|_| ())
            .map_err(|e| AppError::io("preserve unsupported config", &e)),
    }
}

fn move_corrupt_aside(data_dir: &Path, config_path: &Path) -> Result<PathBuf, AppError> {
    let stamp = file_stamp_utc();
    let mut candidate = data_dir.join(format!("config.corrupt-{stamp}.json"));
    let mut n = 2u32;
    while candidate.exists() {
        candidate = data_dir.join(format!("config.corrupt-{stamp}-{n}.json"));
        n += 1;
    }
    if fs::rename(config_path, &candidate).is_ok() {
        return Ok(candidate);
    }
    fs::copy(config_path, &candidate).map_err(|e| AppError::io("preserve corrupt config", &e))?;
    let _ = fs::remove_file(config_path);
    Ok(candidate)
}

/// Serialize → write `config.tmp` → flush + sync → back up valid old config →
/// atomically replace `config.json`.
fn write_atomic(data_dir: &Path, config: &AppConfig, backup_existing: bool) -> Result<(), AppError> {
    let config_path = data_dir.join(CONFIG_FILE);
    let tmp_path = data_dir.join(CONFIG_TMP_FILE);
    let bak_path = data_dir.join(CONFIG_BAK_FILE);

    let json = serialize_config(config)?;

    {
        let mut file =
            fs::File::create(&tmp_path).map_err(|e| AppError::io("create config.tmp", &e))?;
        file.write_all(json.as_bytes())
            .map_err(|e| AppError::io("write config.tmp", &e))?;
        file.flush()
            .map_err(|e| AppError::io("flush config.tmp", &e))?;
        file.sync_all()
            .map_err(|e| AppError::io("sync config.tmp", &e))?;
    }

    if backup_existing && config_path.exists() {
        if let Ok(old_text) = fs::read_to_string(&config_path) {
            if parse_config_text(&old_text).is_ok() {
                if let Err(e) = fs::copy(&config_path, &bak_path) {
                    log::warn!("failed to update config.bak.json: {e}");
                }
            }
        }
    }

    if let Err(e) = fs::rename(&tmp_path, &config_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::io("replace config.json", &e));
    }
    Ok(())
}

/// Legacy v1 config backup helper used by migration tests.
pub fn legacy_backup_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CONFIG_LEGACY_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::AppConfig;
    use std::sync::Arc;

    fn read_disk(data_dir: &Path) -> (AppConfig, Option<LegacyConfigV1>) {
        let text = fs::read_to_string(data_dir.join(CONFIG_FILE)).unwrap();
        let migrated = parse_config_text(&text).unwrap();
        (migrated.config, migrated.legacy)
    }

    #[test]
    fn missing_config_is_created_with_defaults_v2() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = ConfigStore::load(dir.path()).unwrap();
        assert!(outcome.recovery_notice.is_none());
        assert!(outcome.legacy.is_none());
        assert!(dir.path().join(CONFIG_FILE).exists());
        assert!(dir.path().join(ICONS_DIR).is_dir());
        let cfg = outcome.store.snapshot();
        assert_eq!(cfg, AppConfig::default_config());
        assert_eq!(read_disk(dir.path()).0, AppConfig::default_config());
    }

    #[test]
    fn writes_and_reloads_consistently() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::load(dir.path()).unwrap().store;
        store
            .update_immediate(|cfg| {
                cfg.settings.tiles_visible = false;
                Ok(())
            })
            .unwrap();
        assert!(!store.snapshot().settings.tiles_visible);
        assert_eq!(read_disk(dir.path()).0, store.snapshot());
        let reloaded = ConfigStore::load(dir.path()).unwrap();
        assert_eq!(reloaded.store.snapshot(), store.snapshot());
    }

    #[test]
    fn update_error_from_closure_leaves_state_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::load(dir.path()).unwrap().store;
        let before = store.snapshot();
        let result: Result<(), AppError> = store.update_immediate(|cfg| {
            cfg.settings.tiles_visible = false;
            Err(AppError::internal("boom"))
        });
        assert!(result.is_err());
        assert_eq!(store.snapshot(), before);
        assert_eq!(read_disk(dir.path()).0, before);
    }

    #[test]
    fn legacy_v1_is_backed_up_and_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        let original = r#"{
          "version": 1,
          "settings": { "tilesVisible": false, "firstRunDone": true, "onboardingDone": true },
          "folders": [
            { "id": "11111111-1111-4111-8111-111111111111", "name": "旧文件夹",
              "tile": {"monitorId":"m","x":0,"y":0},
              "popup": {"width":420,"height":360},
              "items": [] }
          ]
        }"#;
        fs::write(dir.path().join(CONFIG_FILE), original).unwrap();

        let outcome = ConfigStore::load(dir.path()).unwrap();
        assert!(outcome.recovery_notice.is_none());
        assert!(!outcome.store.snapshot().settings.tiles_visible);
        let legacy = outcome.legacy.expect("legacy folders returned");
        assert_eq!(legacy.folders.len(), 1);
        assert_eq!(legacy.folders[0].name, "旧文件夹");

        // Backup kept verbatim; config.json upgraded to v2.
        let backup = fs::read_to_string(dir.path().join(CONFIG_LEGACY_FILE)).unwrap();
        assert_eq!(backup, original);
        let (disk_cfg, disk_legacy) = read_disk(dir.path());
        assert_eq!(disk_cfg.version, 2);
        assert!(disk_legacy.is_none());
        assert!(!disk_cfg.settings.tiles_visible);
    }

    #[test]
    fn corrupt_config_recovers_from_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::load(dir.path()).unwrap().store;
        store
            .update_immediate(|cfg| {
                cfg.settings.tiles_visible = false;
                Ok(())
            })
            .unwrap();
        store
            .update_immediate(|cfg| {
                cfg.settings.autostart = true;
                Ok(())
            })
            .unwrap();
        let config_a = {
            let mut snap = store.snapshot();
            snap.settings.autostart = false;
            snap
        };
        fs::write(dir.path().join(CONFIG_FILE), "{ this is not json").unwrap();
        let outcome = ConfigStore::load(dir.path()).unwrap();
        assert_eq!(outcome.recovery_notice, Some(RecoveryNotice::BackupRestored));
        assert_eq!(outcome.store.snapshot(), config_a);
    }

    #[test]
    fn both_corrupt_moves_file_aside_and_starts_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::load(dir.path()).unwrap().store;
        store
            .update_immediate(|cfg| {
                cfg.settings.tiles_visible = false;
                Ok(())
            })
            .unwrap();
        fs::write(dir.path().join(CONFIG_FILE), "corrupt-main").unwrap();
        fs::write(dir.path().join(CONFIG_BAK_FILE), "corrupt-bak").unwrap();
        let outcome = ConfigStore::load(dir.path()).unwrap();
        assert_eq!(outcome.recovery_notice, Some(RecoveryNotice::FallbackDefault));
        assert_eq!(outcome.store.snapshot(), AppConfig::default_config());
        let mut found = None;
        for entry in fs::read_dir(dir.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            if name.starts_with("config.corrupt-") && name.ends_with(".json") {
                found = Some(fs::read_to_string(dir.path().join(name)).unwrap());
                break;
            }
        }
        assert_eq!(found.as_deref(), Some("corrupt-main"));
    }

    #[test]
    fn unsupported_version_is_preserved_and_defaults_started() {
        let dir = tempfile::tempdir().unwrap();
        let original = r#"{ "version": 99, "settings": { "tilesVisible": false } }"#;
        fs::write(dir.path().join(CONFIG_FILE), original).unwrap();
        let outcome = ConfigStore::load(dir.path()).unwrap();
        assert_eq!(outcome.recovery_notice, Some(RecoveryNotice::UnsupportedVersion));
        assert_eq!(outcome.store.snapshot(), AppConfig::default_config());
        assert_eq!(
            fs::read_to_string(dir.path().join(CONFIG_UNSUPPORTED_FILE)).unwrap(),
            original
        );
    }

    #[test]
    fn concurrent_immediate_updates_do_not_lose_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ConfigStore::load(dir.path()).unwrap().store);
        let mut handles = Vec::new();
        for t in 0..4 {
            let store = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                for _ in 0..5 {
                    store
                        .update_immediate(|cfg| {
                            // toggle a field repeatedly; serialization must not corrupt config
                            cfg.settings.tiles_visible = !cfg.settings.tiles_visible;
                            Ok(())
                        })
                        .unwrap();
                }
                let _ = t;
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let disk = read_disk(dir.path()).0;
        assert_eq!(disk.version, 2);
        assert_eq!(disk, store.snapshot());
    }
}
