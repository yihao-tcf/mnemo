//! DeepSeek Harness 目录

#[allow(unused_imports)]
pub(crate) use crate::ccx::dsh::*;
use std::path::PathBuf;

/// DeepSeek Harness 目录：设置里指定的 → `DSH_HOME` → `~/.dsh`
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("dsh").unwrap_or_else(default_data_dir)
}

pub(crate) fn default_data_dir() -> PathBuf {
    std::env::var_os("DSH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config::get_home_dir().join(".dsh"))
}
