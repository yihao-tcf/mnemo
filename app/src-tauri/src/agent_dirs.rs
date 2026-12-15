//! 第二批接入的 Agent 的目录：Kimi Code、GitHub Copilot CLI、MiniMax Code、Pi、Qwen Code、Cursor、Kiro、Octop。
//! 都是「设置里指定的 → 环境变量 → 用户主目录下的默认位置」，macOS 和 Windows 相同。
use std::path::PathBuf;

/// 当前生效的目录：设置里指定的 → 默认
pub(crate) fn data_dir(id: &str) -> PathBuf {
    crate::settings::override_dir(id).unwrap_or_else(|| default_dir(id))
}

fn env_dir(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from))
}

/// 不指定时的目录
pub(crate) fn default_dir(id: &str) -> PathBuf {
    let home = crate::config::get_home_dir();
    match id {
        // 新版是 ~/.kimi-code；只装过旧版时用 ~/.kimi
        "kimi" => env_dir(&["KIMI_CODE_HOME"]).unwrap_or_else(|| {
            let new = home.join(".kimi-code");
            let old = home.join(".kimi");
            if !new.exists() && old.join("sessions").is_dir() {
                old
            } else {
                new
            }
        }),
        "copilot" => env_dir(&["COPILOT_HOME"]).unwrap_or_else(|| home.join(".copilot")),
        "mcode" => env_dir(&["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"]).unwrap_or_else(|| home.join(".minimax")),
        "pi" => env_dir(&["PI_CODING_AGENT_DIR"]).unwrap_or_else(|| home.join(".pi").join("agent")),
        "qwen" => env_dir(&["QWEN_HOME"]).unwrap_or_else(|| home.join(".qwen")),
        "cursor" => home.join(".cursor"),
        "kiro" => env_dir(&["KIRO_HOME"]).unwrap_or_else(|| home.join(".kiro")),
        "octop" => home.join(".octop"),
        _ => home,
    }
}

/// Kimi 桌面版内置的 Kimi Code 家目录（会话格式和 Kimi Code CLI 相同）
pub(crate) fn kimi_desktop_home() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(crate::config::get_home_dir)
        .join("kimi-desktop")
        .join("daimon-share")
        .join("daimon")
        .join("runtime")
        .join("kimi-code")
        .join("home")
}
