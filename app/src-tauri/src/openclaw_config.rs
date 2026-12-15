//! OpenClaw 目录。
use std::path::PathBuf;

/// OpenClaw 目录：设置里指定的 → `~/.openclaw`
pub fn get_openclaw_dir() -> PathBuf {
    crate::settings::override_dir("openclaw").unwrap_or_else(default_openclaw_dir)
}

pub fn default_openclaw_dir() -> PathBuf {
    crate::config::get_home_dir().join(".openclaw")
}
