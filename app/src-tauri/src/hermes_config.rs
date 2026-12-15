//! Hermes 目录。

#[allow(unused_imports)]
pub(crate) use crate::ccx::hermes::*;
use std::path::PathBuf;
#[cfg(any(target_os = "windows", test))]
use std::path::Path;

/// Hermes 目录：设置里指定的 → `HERMES_HOME` → 平台默认
pub fn get_hermes_dir() -> PathBuf {
    crate::settings::override_dir("hermes").unwrap_or_else(default_dir)
}

/// 不看设置时的目录：`HERMES_HOME`（trim 后非空，原样使用）→ 平台默认
pub fn default_dir() -> PathBuf {
    if let Some(raw) = std::env::var_os("HERMES_HOME") {
        let value = raw.to_string_lossy();
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    platform_default_dir()
}

/// Windows：`%LOCALAPPDATA%\hermes`（缺失时 `~\AppData\Local\hermes`）
#[cfg(target_os = "windows")]
fn platform_default_dir() -> PathBuf {
    windows_local_hermes_dir(std::env::var_os("LOCALAPPDATA").as_deref(), &crate::config::get_home_dir())
}

/// macOS / Linux：`~/.hermes`
#[cfg(not(target_os = "windows"))]
fn platform_default_dir() -> PathBuf {
    crate::config::get_home_dir().join(".hermes")
}

#[cfg(any(target_os = "windows", test))]
fn windows_local_hermes_dir(localappdata: Option<&std::ffi::OsStr>, home: &Path) -> PathBuf {
    localappdata
        .map(|value| value.to_string_lossy().trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Local"))
        .join("hermes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_default_uses_localappdata_or_falls_back() {
        let home = Path::new("/home/u");
        assert_eq!(
            windows_local_hermes_dir(Some(std::ffi::OsStr::new(" C:/L ")), home),
            PathBuf::from("C:/L").join("hermes")
        );
        assert_eq!(
            windows_local_hermes_dir(None, home),
            home.join("AppData").join("Local").join("hermes")
        );
    }
}
