//! Unified `AppError` payload shared by Tauri commands and internal services.
//! Mirrors docs/02-architecture-and-contracts.md §7.4.

use serde::{Deserialize, Serialize};
use std::fmt;

pub mod codes {
    pub const NOT_FOUND: &str = "NOT_FOUND";
    pub const INVALID_ARGUMENT: &str = "INVALID_ARGUMENT";
    pub const INVALID_NAME: &str = "INVALID_NAME";
    pub const DUPLICATE_NAME: &str = "DUPLICATE_NAME";
    pub const UNSUPPORTED_ITEM: &str = "UNSUPPORTED_ITEM";
    pub const SHORTCUT_COPY_FAILED: &str = "SHORTCUT_COPY_FAILED";
    pub const ACCESS_DENIED: &str = "ACCESS_DENIED";
    pub const TARGET_MISSING: &str = "TARGET_MISSING";
    pub const LAUNCH_FAILED: &str = "LAUNCH_FAILED";
    pub const LAUNCH_CANCELLED: &str = "LAUNCH_CANCELLED";
    pub const INVALID_ORDER: &str = "INVALID_ORDER";
    pub const APPS_ENUM_FAILED: &str = "APPS_ENUM_FAILED";
    pub const IO_ERROR: &str = "IO_ERROR";
    pub const INTERNAL: &str = "INTERNAL";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AppError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(codes::NOT_FOUND, message)
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_ARGUMENT, message)
    }

    pub fn invalid_name(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_NAME, message)
    }

    pub fn duplicate_name(message: impl Into<String>) -> Self {
        Self::new(codes::DUPLICATE_NAME, message)
    }

    pub fn unsupported_item(message: impl Into<String>) -> Self {
        Self::new(codes::UNSUPPORTED_ITEM, message)
    }

    pub fn shortcut_copy_failed(message: impl Into<String>) -> Self {
        Self::new(codes::SHORTCUT_COPY_FAILED, message)
    }

    pub fn access_denied(message: impl Into<String>) -> Self {
        Self::new(codes::ACCESS_DENIED, message)
    }

    pub fn target_missing(message: impl Into<String>) -> Self {
        Self::new(codes::TARGET_MISSING, message)
    }

    pub fn launch_failed(message: impl Into<String>) -> Self {
        Self::new(codes::LAUNCH_FAILED, message)
    }

    pub fn launch_cancelled(message: impl Into<String>) -> Self {
        Self::new(codes::LAUNCH_CANCELLED, message)
    }

    pub fn invalid_order(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_ORDER, message)
    }

    pub fn apps_enum_failed(message: impl Into<String>) -> Self {
        Self::new(codes::APPS_ENUM_FAILED, message)
    }

    pub fn io_error(message: impl Into<String>) -> Self {
        Self::new(codes::IO_ERROR, message)
    }

    pub fn io(context: &str, err: &std::io::Error) -> Self {
        Self::io_error(context).with_detail(err.to_string())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(codes::INTERNAL, message)
    }

    pub fn not_implemented(module: &str, command: &str) -> Self {
        Self::internal(format!(
            "{command} is not implemented yet (reserved for {module})"
        ))
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "[{}] {} ({})", self.code, self.message, detail),
            None => write!(f, "[{}] {}", self.code, self.message),
        }
    }
}

impl std::error::Error for AppError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_without_detail_when_none() {
        let err = AppError::not_found("folder missing");
        let json = serde_json::to_string(&err).unwrap();
        assert_eq!(json, r#"{"code":"NOT_FOUND","message":"folder missing"}"#);
    }

    #[test]
    fn serializes_detail_when_present() {
        let err = AppError::io_error("write failed").with_detail("disk full");
        let value: serde_json::Value = serde_json::to_value(&err).unwrap();
        assert_eq!(value["code"], "IO_ERROR");
        assert_eq!(value["detail"], "disk full");
    }
}
