//! 移植自 cc-switch `kimi_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]

use crate::config::{atomic_write_private, get_home_dir};

use crate::error::AppError;

use indexmap::IndexMap;

use serde_json::{json, Value};

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Kimi) {
        return dir;
    }
    std::env::var_os("KIMI_CODE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| get_home_dir().join(".kimi-code"))
}
