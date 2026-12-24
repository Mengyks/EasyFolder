//! Rolling file logger (docs/03 §9): `logs/easyfolder.log`, 2 MB per file, 3 rotations.

use crate::util::time::file_stamp_utc;
use log::{LevelFilter, Log, Metadata, Record};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const LOG_FILE_NAME: &str = "easyfolder.log";
pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const ROTATED_FILES: usize = 3;

struct FileState {
    path: PathBuf,
    file: File,
    bytes: u64,
}

struct RollingLogger {
    level: LevelFilter,
    max_bytes: u64,
    state: Mutex<FileState>,
}

fn open_log_file(path: &Path) -> std::io::Result<(File, u64)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok((file, bytes))
}

impl RollingLogger {
    fn open(dir: &Path, max_bytes: u64, level: LevelFilter) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(LOG_FILE_NAME);
        let (file, bytes) = open_log_file(&path)?;
        Ok(Self {
            level,
            max_bytes,
            state: Mutex::new(FileState { path, file, bytes }),
        })
    }

    fn rotate(&self, state: &mut FileState) {
        let _ = state.file.flush();
        let log_path = state.path.clone();
        let dir = log_path.parent().map(Path::to_path_buf).unwrap_or_default();

        // Remove the oldest rotation, then shift .2 -> .3, .1 -> .2, log -> .1.
        let oldest = dir.join(format!("{LOG_FILE_NAME}.{ROTATED_FILES}"));
        let _ = fs::remove_file(&oldest);
        for i in (1..ROTATED_FILES).rev() {
            let from = dir.join(format!("{LOG_FILE_NAME}.{i}"));
            let to = dir.join(format!("{LOG_FILE_NAME}.{}", i + 1));
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        let first = dir.join(format!("{LOG_FILE_NAME}.1"));
        let _ = fs::remove_file(&first);
        if let Err(e) = fs::rename(&log_path, &first) {
            // Could not rotate: keep appending to the current file rather than dropping logs.
            eprintln!("EasyFolder log rotation failed: {e}");
            return;
        }
        match open_log_file(&log_path) {
            Ok((file, bytes)) => {
                state.file = file;
                state.bytes = bytes;
            }
            Err(e) => {
                eprintln!("EasyFolder log reopen failed: {e}");
            }
        }
    }
}

impl Log for RollingLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => "ERROR",
            log::Level::Warn => "WARN",
            log::Level::Info => "INFO",
            log::Level::Debug => "DEBUG",
            log::Level::Trace => "TRACE",
        };
        let line = format!(
            "{} [{level}] {}: {}\n",
            crate::util::time::now_iso_utc(),
            record.target(),
            record.args()
        );

        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.bytes > 0 && state.bytes + line.len() as u64 > self.max_bytes {
            self.rotate(&mut state);
        }
        if state.file.write_all(line.as_bytes()).is_ok() {
            state.bytes += line.len() as u64;
        }
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut state) = self.state.lock() {
            let _ = state.file.flush();
        }
    }
}

/// Installs the process-wide logger. `--debug` or `EASYFOLDER_LOG=debug` enables Debug.
pub fn init(log_dir: &Path, debug_flag: bool) -> Result<(), String> {
    let env_debug = std::env::var("EASYFOLDER_LOG")
        .map(|v| v.eq_ignore_ascii_case("debug"))
        .unwrap_or(false);
    let level = if debug_flag || env_debug {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    };
    let logger = RollingLogger::open(log_dir, MAX_LOG_BYTES, level).map_err(|e| e.to_string())?;
    log::set_boxed_logger(Box::new(logger)).map_err(|e| e.to_string())?;
    log::set_max_level(level);
    Ok(())
}

/// Logs panics to the rolling log, then defers to the previously installed hook.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "<unknown>".to_string());
        log::error!("panic at {location}: {info}");
        log::logger().flush();
        previous(info);
    }));
}

/// Startup banner with version / OS build (docs/03 §9).
pub fn log_startup_banner(version: &str, data_dir: &Path, fixtures: bool, autostart: bool) {
    log::info!(
        "EasyFolder {version} starting (data_dir={}, fixtures={fixtures}, autostart={autostart}, utc={})",
        data_dir.display(),
        file_stamp_utc()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_bounded_files() {
        let dir = tempfile::tempdir().unwrap();
        let logger = RollingLogger::open(dir.path(), 120, LevelFilter::Info).unwrap();
        for i in 0..50 {
            logger.log(
                &Record::builder()
                    .args(format_args!("line {i} padding-xxxxxxxxxxxxxxxx"))
                    .level(log::Level::Info)
                    .target("test")
                    .build(),
            );
        }
        let log_path = dir.path().join(LOG_FILE_NAME);
        assert!(log_path.exists());
        assert!(fs::metadata(&log_path).unwrap().len() <= 120 + 64);
        for i in 1..=ROTATED_FILES {
            assert!(dir.path().join(format!("{LOG_FILE_NAME}.{i}")).exists());
        }
        // Never more than LOG + 3 rotations.
        let extra: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(LOG_FILE_NAME))
            .collect();
        assert_eq!(extra.len(), 1 + ROTATED_FILES);
    }
}
