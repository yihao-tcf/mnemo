//! 移植自 cc-switch `qoder_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports, dead_code)]

use crate::qoder_config::*;

pub use crate::settings::QoderEdition;

use crate::{
    config::{atomic_write_private, get_home_dir},
    error::AppError,
    jsonc_document::JsoncDocument,
};

use serde_json::Value;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

static GLOBAL_SETTINGS_LOCK: Mutex<()> = Mutex::new(());

static CN_SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// 当前管理的版本：智忆只有一个 Qoder 目录设置，目录名是 `.qoder-cn` 时按国内版处理
pub fn current_edition() -> QoderEdition {
    let dir = crate::qoder_config::data_dir();
    if dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(".qoder-cn")) {
        QoderEdition::Cn
    } else {
        QoderEdition::Global
    }
}

pub(crate) fn settings_write_lock(edition: QoderEdition) -> &'static Mutex<()> {
    match edition {
        QoderEdition::Cn => &CN_SETTINGS_LOCK,
        QoderEdition::Global => &GLOBAL_SETTINGS_LOCK,
    }
}

pub fn edition_data_dir(edition: QoderEdition) -> PathBuf {
    let _ = edition;
    crate::qoder_config::data_dir()
}

/// 保序写回 settings.json：只改 `next` 和原文档不同的地方，注释和其余字段原样保留。
/// 调用方持有该版本的写锁，失败时自己负责回滚。
pub(crate) fn write_settings(
    path: &Path,
    document: &mut JsoncDocument,
    next: &mut Value,
) -> Result<(), AppError> {
    if document.apply(next)? {
        atomic_write_private(path, document.validated_source()?.as_bytes())?;
    }
    Ok(())
}

/// Qoder can disable a skill in settings even when its directory exists.
/// Clear only this skill's user-level disable markers when CC Switch enables it,
/// and roll settings back if the directory/database update fails.
pub(crate) fn enable_skill_and_commit<T>(
    edition: QoderEdition,
    directory: &str,
    commit: impl FnOnce() -> Result<T, crate::error::AppError>,
) -> Result<T, crate::error::AppError> {
    let _guard = settings_write_lock(edition)
        .lock()
        .map_err(|error| AppError::Message(error.to_string()))?;
    let path = edition_data_dir(edition).join("settings.json");
    enable_skill_file_and_commit(&path, directory, commit)
}

fn enable_skill_file_and_commit<T>(
    path: &std::path::Path,
    directory: &str,
    commit: impl FnOnce() -> Result<T, crate::error::AppError>,
) -> Result<T, crate::error::AppError> {
    crate::mcode_config::write_and_commit(
        path,
        || {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => "{}".into(),
                Err(error) => return Err(AppError::io(path, error)),
            };
            let mut document = JsoncDocument::parse(text.trim_start_matches('\u{feff}'))?;
            for key in ["skills", "skillOverrides"] {
                if document.root_key_count(key)? > 1
                    || document
                        .value()
                        .get(key)
                        .is_some_and(|value| !value.is_object())
                {
                    return Err(AppError::Config(format!("Invalid Qoder {key} settings")));
                }
            }
            if document
                .value()
                .pointer("/skills/disabled")
                .is_some_and(|value| !value.is_array())
            {
                return Err(AppError::Config(
                    "Qoder skills.disabled must be an array".into(),
                ));
            }
            let mut next = document.value().clone();
            let name = std::path::Path::new(directory)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(directory);
            if let Some(disabled) = next
                .pointer_mut("/skills/disabled")
                .and_then(serde_json::Value::as_array_mut)
            {
                disabled.retain(|item| {
                    item.as_str()
                        .is_none_or(|item| item != directory && item != name)
                });
            }
            if let Some(overrides) = next
                .get_mut("skillOverrides")
                .and_then(serde_json::Value::as_object_mut)
            {
                for key in [directory, name] {
                    if overrides.get(key).and_then(serde_json::Value::as_str) == Some("off") {
                        overrides.remove(key);
                    }
                }
            }
            write_settings(path, &mut document, &mut next)
        },
        commit,
    )
}
