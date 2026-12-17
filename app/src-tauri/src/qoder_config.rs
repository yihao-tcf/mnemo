//! Qoder CLI 目录。

#[allow(unused_imports)]
pub(crate) use crate::ccx::qoder::*;
use std::path::PathBuf;

/// Qoder 目录：设置里指定的 → `~/.qoder`（macOS / Windows 都在用户主目录下）
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("qoder").filter(|p| !is_cn(p)).unwrap_or_else(default_data_dir)
}

fn is_cn(p: &std::path::Path) -> bool {
    p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".qoder-cn"))
}

pub(crate) fn cn_dir() -> PathBuf {
    crate::settings::override_dir("qoder_cn")
        .or_else(|| crate::settings::override_dir("qoder").filter(|p| is_cn(p)))
        .unwrap_or_else(default_cn_dir)
}

pub(crate) fn default_cn_dir() -> PathBuf {
    crate::config::get_home_dir().join(".qoder-cn")
}

pub(crate) fn default_data_dir() -> PathBuf {
    crate::config::get_home_dir().join(".qoder")
}
