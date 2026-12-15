//! 移植自 cc-switch `agy_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports, dead_code)]

use crate::agy_config::*;


use std::fs;

use std::path::{Path, PathBuf};

use std::process::Command;

use std::sync::{LazyLock, Mutex};

use std::time::{Duration, Instant};

use serde::Serialize;

use serde_json::{json, Value};

use crate::config::{
    atomic_write_private, get_app_config_dir, get_home_dir, write_text_file, ConfigStatus,
};

use crate::error::AppError;

use crate::sync_utils::MutexExt;

/// 设置里为 Antigravity 指定的覆盖根目录（规范化掉 `antigravity-cli` / `antigravity` /
/// `config` 子目录）；未设置时返回 `None`（使用原生默认 `~/.gemini`）。
pub(crate) fn override_root_dir() -> Option<PathBuf> {
    crate::settings::get_override_dir(&crate::app_config::AppType::Agy)
        .map(|dir| agy_root_from_override(&dir))
}

/// Antigravity 根目录：优先使用设置里的 `agy_config_dir`（指向 `antigravity-cli` /
/// `antigravity` / `config` 子目录时自动回退到其上级目录），未设置时为 `~/.gemini`。
pub(crate) fn agy_root_dir() -> PathBuf {
    override_root_dir().unwrap_or_else(|| get_home_dir().join(".gemini"))
}

fn agy_root_from_override(dir: &Path) -> PathBuf {
    let is_subdir = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "antigravity-cli" | "antigravity" | "config"));
    if is_subdir {
        if let Some(parent) = dir.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            return parent.to_path_buf();
        }
    }
    dir.to_path_buf()
}

/// `~/.gemini/config`：CLI、桌面版和 IDE 共用的 MCP / Skills / 提示词 / 插件配置目录。
pub fn customizations_dir() -> PathBuf {
    agy_root_dir().join("config")
}
