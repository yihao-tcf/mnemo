//! Qoder CLI 目录。

#[allow(unused_imports)]
pub(crate) use crate::ccx::qoder::*;
use std::path::PathBuf;

/// Qoder 目录：设置里指定的 → `~/.qoder`（macOS / Windows 都在用户主目录下）
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("qoder").unwrap_or_else(default_data_dir)
}

pub(crate) fn default_data_dir() -> PathBuf {
    crate::config::get_home_dir().join(".qoder")
}
