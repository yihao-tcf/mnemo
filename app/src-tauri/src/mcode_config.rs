//! 移植自 cc-switch `mcode_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]

use crate::config::{atomic_write_private, get_home_dir};

use crate::error::AppError;

use indexmap::IndexMap;

use serde_json::Value;

use std::{
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Mcode) {
        return dir;
    }
    explicit_data_dir(
        std::env::var("MINIMAX_DATA_DIR").ok().as_deref(),
        std::env::var("MAVIS_DATA_DIR").ok().as_deref(),
    )
    .unwrap_or_else(|| get_home_dir().join(".minimax"))
}

fn explicit_data_dir(minimax: Option<&str>, mavis: Option<&str>) -> Option<PathBuf> {
    [minimax, mavis]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|path| !path.is_empty())
        .map(PathBuf::from)
}

// Callers hold their feature lock across the native write, database commit and
// rollback. A commit callback must return immediately after committing; an
// already committed database transaction cannot be undone by file rollback.
pub(crate) fn write_and_commit<T>(
    path: &Path,
    write: impl FnOnce() -> Result<(), AppError>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    fn snapshot(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(AppError::io(path, error)),
        }
    }
    let target = crate::config::resolve_symlink_target(path);
    let previous = snapshot(path)?;
    let mut written = None;
    // The write callback can itself publish one file before a later step panics.
    // Keep the existing error behavior, but protect both callbacks on unwind.
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<_, AppError> {
        write()?;
        written = match snapshot(path) {
            Ok(snapshot) => Some(snapshot),
            // The write already succeeded. A failed revision read must also
            // restore the file instead of skipping the database commit alone.
            Err(error) => return Ok(Err(error)),
        };
        Ok(commit())
    }));
    let rollback = || {
        // Once write returned, do not overwrite a later external edit made
        // during commit. A panicking write has no returned revision to compare.
        if let Some(expected) = &written {
            if snapshot(path)? != *expected {
                return Err(AppError::Conflict(format!(
                    "Config changed after CC Switch wrote it; refusing to roll back {}",
                    path.display()
                )));
            }
        }
        match previous.as_deref() {
            // 沿用文件现有权限：私有写入已是 0600，定价文件这类仍是 0644。
            Some(bytes) if target.exists() => crate::config::atomic_write(path, bytes),
            Some(bytes) => atomic_write_private(path, bytes),
            None => match fs::remove_file(&target) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(AppError::io(&target, error))
                }
                _ => Ok(()),
            },
        }
    };
    // The inner result separates write validation errors from commit errors.
    let result = crate::sync_utils::resume_after_rollback(outcome, rollback)?;
    match result {
        Ok(result) => Ok(result),
        Err(error) => {
            if let Err(rollback_error) = rollback() {
                return Err(AppError::Message(format!(
                    "Config update failed ({error}); restoring {} also failed: {rollback_error}",
                    path.display()
                )));
            }
            Err(error)
        }
    }
}

fn read(path: &Path) -> Result<serde_yaml::Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(AppError::Message(format!(
                "Cannot read MCode configuration: {e}"
            )))
        }
    };
    let value: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|_| AppError::Config("Invalid MCode YAML configuration".into()))?;
    if value.is_null() {
        return Ok(serde_yaml::Value::Mapping(Default::default()));
    }
    if !value.is_mapping() {
        return Err(AppError::Config(
            "MCode configuration must be a mapping".into(),
        ));
    }
    Ok(value)
}

// MCode's proper-lockfile uses the same atomic directory lock.
struct ConfigLock(PathBuf);

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn update(path: &Path, id: &str, provider: Option<Value>) -> Result<(), AppError> {
    write_entry(path, id, provider, false)
}

/// `create_only` rejects a key that already exists, checked while holding MCode's lock.
fn write_entry(
    path: &Path,
    id: &str,
    provider: Option<Value>,
    create_only: bool,
) -> Result<(), AppError> {
    fs::create_dir_all(path.parent().expect("MCode configuration directory"))
        .map_err(|e| AppError::Message(format!("Cannot create MCode directory: {e}")))?;
    let path = if path.exists() {
        fs::canonicalize(path).map_err(|e| AppError::Message(e.to_string()))?
    } else {
        path.to_path_buf()
    };
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    if let Err(error) = fs::create_dir(&lock_path) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(AppError::io(&lock_path, error));
        }
        let stale = fs::metadata(&lock_path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(10));
        if !stale {
            return Err(AppError::Conflict(
                "MCode configuration is busy; retry after MCode finishes saving".into(),
            ));
        }
        fs::remove_dir(&lock_path).map_err(|e| AppError::io(&lock_path, e))?;
        fs::create_dir(&lock_path).map_err(|e| AppError::io(&lock_path, e))?;
    }
    let _lock = ConfigLock(lock_path);
    let mut document = read(&path)?;
    let prefix = format!("custom_provider:{id}/");
    if ["defaultModel", "defaultLightModel"].iter().any(|field| {
        let selected = document
            .get(*field)
            .and_then(serde_yaml::Value::as_str)
            .and_then(|model| model.strip_prefix(&prefix));
        selected.is_some_and(|model| {
            !provider.as_ref().is_some_and(|provider| {
                provider.get("enabled") != Some(&Value::Bool(false))
                    && provider
                        .get("models")
                        .and_then(|models| models.get(model))
                        .is_some_and(|model| {
                            model.is_object() && model.get("enabled") != Some(&Value::Bool(false))
                        })
            })
        })
    }) {
        return Err(AppError::InvalidInput(
            "Select another default model in MCode before removing this model or provider".into(),
        ));
    }
    let root = document.as_mapping_mut().expect("Validated mapping");
    let entry = root
        .entry("custom_provider".into())
        .or_insert_with(|| serde_yaml::Value::Mapping(Default::default()));
    if entry.is_null() {
        *entry = serde_yaml::Value::Mapping(Default::default());
    }
    let providers = entry
        .as_mapping_mut()
        .ok_or_else(|| AppError::Config("Invalid MCode custom_provider configuration".into()))?;
    if create_only && providers.contains_key(serde_yaml::Value::from(id)) {
        return Err(AppError::InvalidInput(format!(
            "MCode provider key '{id}' already exists"
        )));
    }
    if providers
        .get(serde_yaml::Value::from(id))
        .and_then(|value| value.get("kind"))
        .and_then(serde_yaml::Value::as_str)
        .is_some_and(|kind| kind != "custom")
    {
        return Err(AppError::InvalidInput(
            "MCode owns this account provider".into(),
        ));
    }
    if let Some(provider) = provider {
        providers.insert(
            id.into(),
            serde_yaml::to_value(provider)
                .map_err(|_| AppError::Config("Invalid MCode provider".into()))?,
        );
    } else {
        providers.remove(serde_yaml::Value::from(id));
    }
    let yaml = serde_yaml::to_string(&document)
        .map_err(|_| AppError::Config("Cannot serialize MCode configuration".into()))?;
    atomic_write_private(&path, yaml.as_bytes())
}
