//! 千问办公（QwenWork）目录。
//! 会话以 `agents.db` 为准：macOS `~/Library/Application Support/QwenWorkCN/data/agents.db`，
//! Windows `%APPDATA%\QwenWorkCN\data\agents.db`。
use std::path::PathBuf;

/// 数据目录（`agents.db` 所在目录）：设置里指定的 → 系统应用数据目录下的 `QwenWorkCN/data`
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("qwenwork").unwrap_or_else(default_data_dir)
}

/// macOS：`~/Library/Application Support`；Windows：`%APPDATA%`（Roaming）；Linux：`~/.config`
pub(crate) fn default_data_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| crate::config::get_home_dir())
        .join("QwenWorkCN")
        .join("data")
}

pub(crate) fn db_path() -> PathBuf {
    data_dir().join("agents.db")
}
