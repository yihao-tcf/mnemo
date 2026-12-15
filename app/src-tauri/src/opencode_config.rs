//! OpenCode 目录（只用来找会话）。
//! OpenCode 用 xdg-basedir，所有平台默认都在 `~/.local/share/opencode`。

#[allow(unused_imports)]
pub(crate) use crate::ccx::opencode::*;
use std::path::PathBuf;

/// OpenCode 数据目录：设置里指定的 → `XDG_DATA_HOME/opencode` → `~/.local/share/opencode`
pub fn get_opencode_data_dir() -> PathBuf {
    crate::settings::override_dir("opencode").unwrap_or_else(default_data_dir)
}

pub fn default_data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(|xdg| PathBuf::from(xdg).join("opencode"))
        .unwrap_or_else(|| crate::config::get_home_dir().join(".local").join("share").join("opencode"))
}

/// SQLite 数据库：`OPENCODE_DB`（相对路径基于数据目录）→ 数据目录下的 `opencode.db`
pub fn get_opencode_db_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("OPENCODE_DB").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(custom);
        return if path.is_absolute() { path } else { get_opencode_data_dir().join(path) };
    }
    get_opencode_data_dir().join("opencode.db")
}
