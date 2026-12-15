//! WorkBuddy 目录。

use std::path::PathBuf;

/// WorkBuddy 数据目录：设置里指定的 → `WORKBUDDY_CONFIG_DIR` → `~/.workbuddy`
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("workbuddy").unwrap_or_else(default_data_dir)
}

pub(crate) fn default_data_dir() -> PathBuf {
    std::env::var("WORKBUDDY_CONFIG_DIR")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config::get_home_dir().join(".workbuddy"))
}
