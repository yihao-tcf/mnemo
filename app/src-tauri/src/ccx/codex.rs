//! 移植自 cc-switch `codex_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports, dead_code)]

use crate::codex_config::*;

use std::collections::HashSet;

use std::path::{Path, PathBuf};

use crate::config::{
    atomic_write, delete_file, get_home_dir, path_is_within, read_json_file,
    write_json_file_private, write_text_file_private,
};

use crate::error::AppError;


use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

use serde::{Deserialize, Serialize};

use serde_json::{json, Value};

use std::fs;

use std::process::{Command, Stdio};

use toml_edit::DocumentMut;

/// 读取 `~/.codex/config.toml`，若不存在返回空字符串
pub fn read_codex_config_text() -> Result<String, AppError> {
    let path = get_codex_config_path();
    if path.exists() {
        std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))
    } else {
        Ok(String::new())
    }
}

/// 对非空的 TOML 文本进行语法校验
pub fn validate_config_toml(text: &str) -> Result<(), AppError> {
    if text.trim().is_empty() {
        return Ok(());
    }
    toml::from_str::<toml::Table>(text)
        .map(|_| ())
        .map_err(|e| AppError::toml(Path::new("config.toml"), e))
}

/// 读取并校验 `~/.codex/config.toml`，返回文本（可能为空）
pub fn read_and_validate_codex_config_text() -> Result<String, AppError> {
    let s = read_codex_config_text()?;
    validate_config_toml(&s)?;
    Ok(s)
}
