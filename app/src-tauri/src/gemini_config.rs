//! 移植自 cc-switch `gemini_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]

use crate::config::{get_home_dir, write_text_file};

use crate::error::AppError;

use serde_json::Value;

use std::collections::HashMap;

use std::fs;

use std::path::PathBuf;

/// 获取 Gemini 配置目录路径（支持设置覆盖）
pub fn get_gemini_dir() -> PathBuf {
    if let Some(custom) = crate::settings::get_override_dir(&crate::app_config::AppType::Gemini) {
        return custom;
    }

    get_home_dir().join(".gemini")
}

/// 获取 Gemini settings.json 文件路径
///
/// 返回路径：`~/.gemini/settings.json`（与 `.env` 文件同级）
pub fn get_gemini_settings_path() -> PathBuf {
    get_gemini_dir().join("settings.json")
}
