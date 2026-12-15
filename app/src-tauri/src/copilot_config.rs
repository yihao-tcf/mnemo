//! 移植自 cc-switch `copilot_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]


use std::collections::HashSet;

use std::fs;

use std::path::{Path, PathBuf};

use std::sync::Mutex;

use indexmap::IndexMap;

use serde_json::{json, Map, Value};

use crate::config::{get_home_dir, stage_write};

use crate::error::AppError;

/// Copilot 配置目录：优先使用设置里的 `copilot_config_dir`，其次 `COPILOT_HOME`，默认 `~/.copilot`。
pub fn copilot_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Copilot) {
        return dir;
    }
    std::env::var_os("COPILOT_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| get_home_dir().join(".copilot"))
}

pub fn settings_path() -> PathBuf {
    copilot_dir().join("settings.json")
}

pub fn mcp_config_path() -> PathBuf {
    copilot_dir().join("mcp-config.json")
}

pub fn skills_dir() -> PathBuf {
    copilot_dir().join("skills")
}

/// 读 `settings.json`：Copilot 写的是 JSON，但用户手改时可能带注释，按 JSON5 兜底。
/// 文件不存在时返回 `None`；内容坏了报错，不当作空文件。
pub(crate) fn read_settings_document() -> Result<Option<Value>, AppError> {
    read_json_document(&settings_path())
}

pub(crate) fn read_json_document(path: &Path) -> Result<Option<Value>, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    if text.trim().is_empty() {
        return Ok(Some(json!({})));
    }
    let value: Value = serde_json::from_str(&text)
        .or_else(|_| json5::from_str(&text))
        .map_err(|e| {
            AppError::Config(format!("Invalid Copilot CLI JSON {}: {e}", path.display()))
        })?;
    if !value.is_object() {
        return Err(AppError::Config(format!(
            "Copilot CLI {} must be a JSON object",
            path.display()
        )));
    }
    Ok(Some(value))
}
