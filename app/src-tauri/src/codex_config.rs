//! Codex 目录与配置文件

#[allow(unused_imports)]
pub(crate) use crate::ccx::codex::*;
use std::path::PathBuf;

use crate::config::get_home_dir;
use crate::error::AppError;

/// Codex 目录：设置里指定的 → `CODEX_HOME` → `~/.codex`
pub fn get_codex_config_dir() -> PathBuf {
    crate::settings::override_dir("codex")
        .unwrap_or_else(default_codex_config_dir)
}

pub fn default_codex_config_dir() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| get_home_dir().join(".codex"))
}

pub fn get_codex_config_path() -> PathBuf {
    get_codex_config_dir().join("config.toml")
}

pub fn read_codex_config_text() -> Result<String, AppError> {
    let path = get_codex_config_path();
    if path.exists() {
        std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))
    } else {
        Ok(String::new())
    }
}
