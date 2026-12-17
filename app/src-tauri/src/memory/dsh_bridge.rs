//! DSH Desktop 原生召回桥插件（`mnemo-dsh-bridge`）。
//!
//! DSH Desktop 的官方 Claude 兼容钩子桥用沙箱内 shell 执行命令，Windows 上沙箱
//! 禁止写工作区以外的路径，`mnemo-mcp recall-hook` 无法打开 `~/.mnemo/mnemo.db`
//! 而静默失败。这里改为一个 DSH 原生 Cordis 插件：直接读取 desktop profile 里的
//! `mnemo-hooks.json`，用 Node `child_process` 在沙箱外运行钩子命令，再把
//! `hookSpecificOutput.additionalContext` 注入会话（`agent/created` 与
//! `agent/pre-step` 两个时机）。
//!
//! 插件装在 `<profile>/node_modules/mnemo-dsh-bridge/`，profile 的
//! `cordis.patch.yml` 里登记一条 `mnemo-recall-bridge` 条目指向 `mnemo-hooks.json`；
//! 旧版 `@deepseek-ai/dsh-hooks-claude-code` 的同配置条目会被原地替换。

use std::path::PathBuf;

pub const PLUGIN_NAME: &str = crate::dsh_config::MNEMO_BRIDGE_PLUGIN;
pub const PACKAGE_JSON: &str = include_str!("dsh_bridge_plugin/package.json");
pub const INDEX_MJS: &str = include_str!("dsh_bridge_plugin/index.mjs");

fn profile_dir() -> PathBuf {
    crate::dsh_config::profile_dir("desktop")
}

fn hooks_path() -> PathBuf {
    profile_dir().join("mnemo-hooks.json")
}

fn patch_path() -> PathBuf {
    crate::dsh_config::profile_path("desktop")
}

fn plugin_dir() -> PathBuf {
    profile_dir().join("node_modules").join(PLUGIN_NAME)
}

fn plugin_files_exist() -> bool {
    let dir = plugin_dir();
    dir.join("index.mjs").is_file() && dir.join("package.json").is_file()
}

/// 插件文件是否与当前内置版本一致（升级智忆后需要刷新）。
pub fn up_to_date() -> bool {
    let dir = plugin_dir();
    std::fs::read_to_string(dir.join("index.mjs")).ok().as_deref() == Some(INDEX_MJS)
        && std::fs::read_to_string(dir.join("package.json")).ok().as_deref() == Some(PACKAGE_JSON)
}

/// 磁盘上的桥是否可用：插件文件存在，且 profile 里恰好一条启用的桥条目指向 hooks 配置。
pub fn installed() -> bool {
    if !plugin_files_exist() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(patch_path()) else { return false };
    crate::dsh_config::bridge_entry_installed(&text, &hooks_path().to_string_lossy())
}

fn backup_patch(path: &PathBuf) -> Result<(), String> {
    if path.exists() {
        let bak = PathBuf::from(format!("{}.mnemo-bak", path.display()));
        if !bak.exists() {
            std::fs::copy(path, &bak).map_err(|e| format!("备份 {} 失败：{e}", path.display()))?;
        }
    }
    Ok(())
}

/// 写入桥插件文件并确保 profile 里登记了桥条目。DSH Desktop 需要重启后才会加载。
pub fn install() -> Result<(), String> {
    if !profile_dir().is_dir() {
        return Err("没有找到 DSH Desktop 的 desktop profile 目录，请先启动一次 DSH Desktop".into());
    }
    let dir = plugin_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    for (name, body) in [("package.json", PACKAGE_JSON), ("index.mjs", INDEX_MJS)] {
        let path = dir.join(name);
        crate::config::atomic_write(&path, body.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    let expected = hooks_path().to_string_lossy().into_owned();
    let path = patch_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let next = crate::dsh_config::set_bridge_entry(&text, &expected).map_err(|e| format!("更新 {} 失败：{e}", path.display()))?;
    if next != text {
        backup_patch(&path)?;
        crate::config::atomic_write(&path, next.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    Ok(())
}

/// 移除桥条目和插件文件（不动 mnemo-hooks.json，那是调用方管的）。
pub fn remove() -> Result<(), String> {
    let path = patch_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        let expected = hooks_path().to_string_lossy().into_owned();
        if let Ok(next) = crate::dsh_config::remove_bridge_entry(&text, &expected) {
            if next != text {
                crate::config::atomic_write(&path, next.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
            }
        }
    }
    let dir = plugin_dir();
    if dir.is_dir() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}
