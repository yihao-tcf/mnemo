//! 设置 → 数据：数据放在哪、各占多大，换位置（可选迁移），诊断日志。
//!
//! 换位置：新位置写进 `~/.mnemo/location.json`，重启后生效（见 `config::get_app_config_dir`）。
//! 迁移时 SQLite 库用备份接口拷（库开着也能拷出一致的副本），其他文件直接复制；旧数据不删。

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::config;

/// 数据目录里的东西：键、文件名、是否可重建
const ENTRIES: [(&str, &str, bool); 9] = [
    ("settings", "settings.json", false),
    ("journal", "mnemo.db", false),
    ("index", "index.db", true),
    ("vectors", "vectors.db", true),
    ("sessionIndex", "session-index.db", true),
    ("usage", "usage.db", false),
    ("pricing", "model-pricing.json", false),
    ("token", "mcp-token", false),
    ("logs", "logs", false),
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataEntry {
    pub key: &'static str,
    pub file: &'static str,
    pub path: String,
    pub exists: bool,
    /// 字节数（库文件含 -wal / -shm；日志目录是全部文件之和）
    pub size: u64,
    pub rebuildable: bool,
}

fn size_of(path: &Path) -> u64 {
    if path.is_dir() {
        return std::fs::read_dir(path).map(|it| it.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0);
    }
    let main = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let side = |suffix: &str| std::fs::metadata(format!("{}{suffix}", path.display())).map(|m| m.len()).unwrap_or(0);
    if path.extension().is_some_and(|e| e == "db") {
        main + side("-wal") + side("-shm")
    } else {
        main
    }
}

fn entries(dir: &Path) -> Vec<DataEntry> {
    ENTRIES
        .iter()
        .map(|(key, file, rebuildable)| {
            let path = dir.join(file);
            DataEntry { key, file, exists: path.exists(), size: size_of(&path), path: path.to_string_lossy().into_owned(), rebuildable: *rebuildable }
        })
        .collect()
}

/// 「数据」页：当前用的目录、重启后会用的目录、默认目录、各项大小、日志
pub fn info() -> Value {
    let current = config::get_app_config_dir();
    let next = config::configured_data_dir().unwrap_or_else(config::default_data_dir);
    let list = entries(&current);
    let total: u64 = list.iter().map(|e| e.size).sum();
    json!({
        "current": current,
        "next": next,
        "default": config::default_data_dir(),
        "pendingRestart": next != current && std::env::var_os("MNEMO_DATA_DIR").is_none(),
        "envOverride": std::env::var("MNEMO_DATA_DIR").ok(),
        "entries": list,
        "total": total,
        "log": {
            "path": crate::diag_log::log_path(),
            "dir": crate::diag_log::log_dir(),
            "size": size_of(&crate::diag_log::log_path()),
        },
    })
}

fn has_data(dir: &Path) -> bool {
    dir.join("mnemo.db").exists() || dir.join("settings.json").exists() || dir.join("index.db").exists()
}

/// SQLite 库用备份接口拷（源库开着、有 WAL 也能得到一致的副本）
fn copy_db(from: &Path, to: &Path) -> Result<(), String> {
    let src = rusqlite::Connection::open_with_flags(from, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())?;
    src.backup(rusqlite::DatabaseName::Main, to, None).map_err(|e| format!("复制 {} 失败：{e}", from.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), &target).map_err(|err| format!("复制 {} 失败：{err}", e.path().display()))?;
        }
    }
    Ok(())
}

/// 换数据目录。`dir` 为空表示恢复默认。`migrate` 时把当前数据复制过去（目标里已有智忆数据时拒绝，免得覆盖）。
/// 返回新的 info；重启后生效
pub fn set_location(dir: Option<&str>, migrate: bool) -> Result<Value, String> {
    let current = config::get_app_config_dir();
    let target = match dir.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => {
            let p = crate::settings::expand_home(d);
            if !p.is_absolute() {
                return Err("请填写完整路径".into());
            }
            p
        }
        None => config::default_data_dir(),
    };
    std::fs::create_dir_all(&target).map_err(|e| format!("无法创建目录 {}：{e}", target.display()))?;
    // 能写才行
    let probe = target.join(".mnemo-write-test");
    std::fs::write(&probe, b"ok").map_err(|e| format!("目录不可写：{e}"))?;
    let _ = std::fs::remove_file(&probe);
    let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(x, y)| x == y);

    if migrate && !same(&target, &current) {
        if has_data(&target) {
            return Err("目标目录里已经有智忆的数据。不迁移、直接使用它，或换一个空目录".into());
        }
        for (_, file, _) in ENTRIES {
            let from = current.join(file);
            if !from.exists() {
                continue;
            }
            let to = target.join(file);
            if from.is_dir() {
                copy_dir(&from, &to)?;
            } else if file.ends_with(".db") {
                copy_db(&from, &to)?;
            } else {
                std::fs::copy(&from, &to).map_err(|e| format!("复制 {} 失败：{e}", from.display()))?;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(target.join("mcp-token"), std::fs::Permissions::from_mode(0o600));
        }
        log::info!("数据已复制到 {}（原目录 {} 保留）", target.display(), current.display());
    }

    // 指针：默认目录就删掉 dataDir
    let pointer = config::location_file();
    if let Some(parent) = pointer.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if same(&target, &config::default_data_dir()) {
        let _ = std::fs::remove_file(&pointer);
    } else {
        let text = serde_json::to_string_pretty(&json!({ "dataDir": target })).map_err(|e| e.to_string())?;
        config::atomic_write(&pointer, text.as_bytes()).map_err(|e| e.to_string())?;
    }
    log::info!("数据目录改为 {}，重启后生效", target.display());
    Ok(info())
}

/// 界面用的统一入口：info / setLocation / logTail / logPath
pub fn dispatch(action: &str, args: &Value) -> Result<Value, String> {
    match action {
        "info" => Ok(info()),
        "setLocation" => set_location(args["dir"].as_str(), args["migrate"].as_bool().unwrap_or(false)),
        "logTail" => Ok(json!({ "lines": crate::diag_log::tail(args["lines"].as_u64().unwrap_or(200).clamp(10, 2000) as usize), "path": crate::diag_log::log_path() })),
        other => Err(format!("不支持的操作：{other}")),
    }
}

/// 在访达 / 资源管理器里显示（只允许数据目录、默认目录里的东西）
pub fn reveal_target(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    let allowed = [config::get_app_config_dir(), config::default_data_dir()];
    if !allowed.iter().any(|d| p.starts_with(d)) {
        return Err("只能打开智忆的数据目录".into());
    }
    let p = if p.exists() { p } else { p.parent().map(Path::to_path_buf).unwrap_or(p) };
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_include_wal_and_dirs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.db"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.path().join("a.db-wal"), vec![0u8; 5]).unwrap();
        std::fs::create_dir_all(dir.path().join("logs")).unwrap();
        std::fs::write(dir.path().join("logs/x.log"), vec![0u8; 7]).unwrap();
        assert_eq!(size_of(&dir.path().join("a.db")), 15);
        assert_eq!(size_of(&dir.path().join("logs")), 7);
    }
}
