//! 移植自 cc-switch `codebuddy_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]

use crate::config::{atomic_write_private, get_home_dir};

use crate::error::AppError;

use crate::jsonc_document::JsoncDocument;

use indexmap::IndexMap;

use serde_json::{json, Value};

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// CodeBuddy 配置目录：优先使用设置里的 `codebuddy_config_dir`，其次 `CODEBUDDY_CONFIG_DIR`，默认 `~/.codebuddy`。
pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Codebuddy) {
        return dir;
    }
    explicit_data_dir(std::env::var("CODEBUDDY_CONFIG_DIR").ok().as_deref())
        .unwrap_or_else(|| get_home_dir().join(".codebuddy"))
}

fn explicit_data_dir(value: Option<&str>) -> Option<PathBuf> {
    value
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}
