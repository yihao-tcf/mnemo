//! Antigravity 目录。

#[allow(unused_imports)]
pub(crate) use crate::ccx::agy::*;
use std::path::{Path, PathBuf};

/// Antigravity CLI 目录：设置里指定的 → `~/.gemini/antigravity-cli`；
/// IDE 写在同级的 `antigravity/`（见 `providers::agy::session_roots`）
pub fn agy_dir() -> PathBuf {
    crate::settings::override_dir("agy").unwrap_or_else(default_agy_dir)
}

pub fn default_agy_dir() -> PathBuf {
    crate::config::get_home_dir().join(".gemini").join("antigravity-cli")
}

/// cc-switch 为 API Key 供应商建的私有 `--gemini_dir` 的上级目录（`~/.cc-switch/agy`），
/// 用 cc-switch 切换过 Key 的用户，会话在这里
pub fn key_profiles_root() -> PathBuf {
    crate::config::get_home_dir().join(".cc-switch").join("agy")
}

/// 会话页的恢复命令
pub fn resume_command(gemini_dir: Option<&Path>, conversation: &str) -> String {
    match gemini_dir {
        Some(dir) => format!(
            "agy {} --conversation={conversation}",
            shell_word(&format!("--gemini_dir={}", dir.to_string_lossy()))
        ),
        None => format!("agy --conversation={conversation}"),
    }
}

/// shell 里的一个词：只含安全字符时原样写，否则加单引号
fn shell_word(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '='));
    if plain {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}
