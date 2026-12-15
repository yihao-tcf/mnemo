//! 用系统文件管理器打开目录（移植自 cc-switch `host_open.rs`，MIT）。
use std::path::Path;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

/// 用系统文件管理器打开目录（调用方负责保证目录已存在）。
pub fn open_path(app: &AppHandle, path: &Path) -> Result<(), String> {
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| e.to_string())
}
