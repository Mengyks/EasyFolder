//! Data directory resolution (never uses the current working directory).

use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "EasyFolder";
pub const FIXTURES_DIR_NAME: &str = "EasyFolder-fixtures";

/// `%LOCALAPPDATA%\EasyFolder`
pub fn real_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_DIR_NAME)
}

/// `%TEMP%\EasyFolder-fixtures` (fixture mode only; never touches the real config).
pub fn fixtures_data_dir() -> PathBuf {
    std::env::temp_dir().join(FIXTURES_DIR_NAME)
}

pub fn links_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("links")
}

pub fn icons_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("icons")
}

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dirs_are_absolute() {
        assert!(real_data_dir().is_absolute());
        assert!(fixtures_data_dir().is_absolute());
        assert!(fixtures_data_dir().ends_with(FIXTURES_DIR_NAME));
        assert!(real_data_dir().ends_with(APP_DIR_NAME));
    }
}
