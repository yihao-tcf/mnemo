//! 移植自 cc-switch `grok_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]

use serde_json::{json, Value};

use std::fs;

use std::path::PathBuf;

use crate::config::get_home_dir;

use crate::error::AppError;

/// Grok Build configuration directory (`~/.grok`).
pub fn get_grok_config_dir() -> PathBuf {
    crate::settings::get_override_dir(&crate::app_config::AppType::GrokBuild)
        .unwrap_or_else(|| get_home_dir().join(".grok"))
}

/// Grok Build live configuration path (`~/.grok/config.toml`).
pub fn get_grok_config_path() -> PathBuf {
    get_grok_config_dir().join("config.toml")
}
