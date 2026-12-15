//! 目录与文件工具。数据目录可以在「设置 → 数据」里改（见 `get_app_config_dir`）。

#[allow(unused_imports)]
pub(crate) use crate::ccx::config::*;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::AppError;

pub fn get_home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| {
        log::warn!("无法获取用户主目录，回退到当前目录");
        PathBuf::from(".")
    })
}

/// Claude Code 配置目录：设置里指定的 → `CLAUDE_CONFIG_DIR` → `~/.claude`
pub fn get_claude_config_dir() -> PathBuf {
    crate::settings::override_dir("claude")
        .unwrap_or_else(default_claude_config_dir)
}

/// 不看设置时的目录（环境变量 → 默认），设置页用来提示「恢复默认」后是哪里
pub fn default_claude_config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| get_home_dir().join(".claude"))
}

/// 默认数据目录 `~/.mnemo`。自定义位置也记在这里的 `location.json` 里（数据目录可以搬走，指针不能跟着搬）
pub fn default_data_dir() -> PathBuf {
    get_home_dir().join(".mnemo")
}

pub fn location_file() -> PathBuf {
    default_data_dir().join("location.json")
}

/// 用户在「设置 → 数据」里指定的数据目录（没指定或无效时为 None）
pub fn configured_data_dir() -> Option<PathBuf> {
    let text = fs::read_to_string(location_file()).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let dir = value["dataDir"].as_str().map(str::trim).filter(|d| !d.is_empty())?;
    let path = crate::settings::expand_home(dir);
    path.is_absolute().then_some(path)
}

/// 进程启动后第一次取到的数据目录。改位置要重启才生效：好几个库在运行期间一直开着，
/// 中途换目录会一半写旧库一半写新库。按 HOME 区分缓存（测试会换临时 HOME）
static DATA_DIR: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);

/// 智忆自己的数据目录（设置、检索索引、标注、向量、缓存、日志）：`MNEMO_DATA_DIR` → 设置里指定的 → `~/.mnemo`
pub fn get_app_config_dir() -> PathBuf {
    let home = get_home_dir();
    let mut cache = DATA_DIR.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((h, dir)) = cache.as_ref() {
        if *h == home {
            return dir.clone();
        }
    }
    let dir = std::env::var_os("MNEMO_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(configured_data_dir)
        .unwrap_or_else(default_data_dir);
    *cache = Some((home, dir.clone()));
    dir
}

/// Windows 上判断路径是否在 WSL 共享（`\\wsl$\...`）里；其他平台恒为 false
pub(crate) fn is_wsl_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            return match prefix.kind() {
                Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
                    let s = server.to_string_lossy();
                    s.eq_ignore_ascii_case("wsl$") || s.eq_ignore_ascii_case("wsl.localhost")
                }
                _ => false,
            };
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub(crate) fn sqlite_unsupported_in_temp_dir() -> bool {
    let temp = std::env::temp_dir();
    let unsupported = is_wsl_path(&temp);
    if unsupported {
        eprintln!(
            "temp dir {} is a WSL share where SQLite cannot lock; skipping",
            temp.display()
        );
    }
    unsupported
}

/// 上游的 JSON 原子写入。智忆只读，只有移植来、未启用的删除代码会引用它
pub fn write_json_file<T: serde::Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(data).map_err(|e| AppError::Message(e.to_string()))?;
    atomic_write(path, &bytes)
}

/// 上游的私有权限写入。智忆只读，只有移植来、未启用的删除代码会引用它
pub fn atomic_write_private(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write(path, data)
}

/// 先写同目录临时文件再改名，避免写到一半的文件被读到；
/// 临时文件名带进程号和递增序号防同进程并发写冲突；若目标本身是软链接则写入其真实目标以保留软链接
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AppError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let target = if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    let file_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));
    {
        let mut file = fs::File::create(&tmp).map_err(|e| AppError::io(&tmp, e))?;
        if let Err(e) = file.write_all(data).and_then(|_| file.sync_all()) {
            let _ = fs::remove_file(&tmp);
            return Err(AppError::io(&tmp, e));
        }
    }
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::io(&target, e)
    })
}
