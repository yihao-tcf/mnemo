//! 移植自 cc-switch `omp_config`（MIT），只保留 MCP / Skill 管理用到的函数。
#![allow(unused_imports)]


use crate::config::{atomic_write_private, get_home_dir};

use crate::error::AppError;

use indexmap::IndexMap;

use serde_json::Value;

use std::fs;

use std::io::Read;

use std::path::{Path, PathBuf};

use std::sync::Mutex;

pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;

static MCP_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
static TEST_AGENT_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

// ============================================================================
// Path resolution
// ============================================================================

pub(crate) fn get_omp_agent_dir() -> Result<PathBuf, AppError> {
    #[cfg(test)]
    if let Some(path) = TEST_AGENT_DIR
        .lock()
        .expect("lock Oh My Pi test directory")
        .clone()
    {
        return Ok(path);
    }

    if let Some(dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Omp) {
        return Ok(dir);
    }

    get_omp_native_agent_dir()
}

pub(crate) fn get_omp_active_profile() -> Result<Option<String>, AppError> {
    let selected = std::env::var_os("OMP_PROFILE").or_else(|| std::env::var_os("PI_PROFILE"));
    normalize_profile(
        selected
            .as_deref()
            .map(|name| name.to_string_lossy())
            .as_deref(),
    )
}

fn normalize_profile(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let name = raw.unwrap_or_default().trim();
    if name.is_empty() || name == "default" {
        return Ok(None);
    }
    let reserved = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved_device = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (reserved.len() == 4
            && (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && reserved.as_bytes()[3].is_ascii_digit());
    if name.len() > 64
        || !name.as_bytes()[0].is_ascii_lowercase() && !name.as_bytes()[0].is_ascii_digit()
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
        || name.ends_with('.')
        || reserved_device
    {
        return Err(AppError::Config(format!(
            "Invalid Oh My Pi profile: {name}"
        )));
    }
    Ok(Some(name.to_string()))
}

fn native_agent_dir(
    home: &Path,
    config_dir: Option<&str>,
    profile: Option<&str>,
    inherited_profile: Option<&str>,
    agent_dir: Option<&Path>,
) -> Result<PathBuf, AppError> {
    // PI_CONFIG_DIR is a directory name relative to home, as in omp's path.join(home, name).
    let config_dir = config_dir.filter(|name| !name.is_empty()).unwrap_or(".omp");
    let root = home.join(config_dir.trim_start_matches(std::path::MAIN_SEPARATOR));
    if let Some(profile) = profile {
        return Ok(root.join("profiles").join(profile).join("agent"));
    }
    // A parent omp process may have exported its named profile directory.
    // Explicit default mode must ignore that derived override.
    let agent_dir = agent_dir.filter(|agent| {
        inherited_profile
            .is_none_or(|profile| *agent != root.join("profiles").join(profile).join("agent"))
    });
    if let Some(agent) = agent_dir.filter(|path| !path.as_os_str().is_empty()) {
        return if agent.is_absolute() {
            Ok(agent.to_path_buf())
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(agent))
                .map_err(|error| {
                    AppError::Config(format!("Cannot resolve Oh My Pi agent directory: {error}"))
                })
        };
    }
    Ok(root.join("agent"))
}

pub(crate) fn get_omp_native_agent_dir() -> Result<PathBuf, AppError> {
    let profile = get_omp_active_profile()?;
    let config_dir = std::env::var("PI_CONFIG_DIR").ok();
    let agent_dir = std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from);
    let inherited_profile = normalize_profile(std::env::var("PI_PROFILE").ok().as_deref())
        .ok()
        .flatten();
    native_agent_dir(
        &get_home_dir(),
        config_dir.as_deref(),
        profile.as_deref(),
        inherited_profile.as_deref(),
        agent_dir.as_deref(),
    )
}

/// User-level MCP config path (`~/.omp/agent/mcp.json`).
pub(crate) fn get_omp_mcp_path() -> Result<PathBuf, AppError> {
    Ok(get_omp_agent_dir()?.join("mcp.json"))
}

// ============================================================================
// Byte-level I/O
// ============================================================================

pub(crate) fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AppError::io(path, e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("omp.errors.fileTooLarge".into()));
    }
    Ok(Some(bytes))
}

/// Exact bytes are the revision: compare again immediately before the atomic private write.
/// Hold the feature's mutex through this call, including the database commit and rollback.
pub(crate) fn write_and_commit<T>(
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    if after.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("omp.errors.fileTooLarge".into()));
    }
    if read_bytes(path)?.as_deref() != before {
        return Err(AppError::Conflict("omp.errors.externalChange".into()));
    }
    atomic_write_private(path, after)?;
    let rollback = || {
        if read_bytes(path)?.as_deref() != Some(after) {
            return Err(AppError::Conflict("omp.errors.rollbackConflict".into()));
        }
        match before {
            Some(bytes) => atomic_write_private(path, bytes),
            None => fs::remove_file(path).map_err(|e| AppError::io(path, e)),
        }
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(commit));
    match crate::sync_utils::resume_after_rollback(outcome, rollback) {
        Ok(result) => Ok(result),
        Err(error) => {
            rollback()?;
            Err(error)
        }
    }
}

// ============================================================================
// MCP servers (mcp.json)
// ============================================================================

/// Mutate the native MCP document. Other root keys are kept; an external write between the
/// read and the write is refused.
pub(crate) fn update_omp_mcp_document(
    update: impl FnOnce(&mut Value) -> Result<bool, AppError>,
) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MCP_LOCK);
    let path = get_omp_mcp_path()?;
    let before = read_bytes(&path)?;
    let mut document: Value = match &before {
        None => Value::Object(Default::default()),
        Some(bytes) => serde_json::from_slice(bytes)
            .map_err(|_| AppError::Config("omp.errors.invalidMcp".into()))?,
    };
    if !document.is_object() || document.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err(AppError::Config("omp.errors.invalidMcp".into()));
    }
    if update(&mut document)? {
        let mut after = serde_json::to_vec_pretty(&document)
            .map_err(|e| AppError::JsonSerialize { source: e })?;
        after.push(b'\n');
        write_and_commit(&path, before.as_deref(), &after, || Ok(()))?;
    }
    Ok(())
}


/// Whether a YAML line has an anchor, alias, tag or merge key outside quotes and comments.
/// `&`, `*` and `!` are only YAML indicators where a node starts: inside a plain scalar
/// (`name: Search & Fetch`, which serde_yaml and Bun both write unquoted) they are
/// ordinary text.
pub(crate) fn has_yaml_reference_tokens(line: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    // A node may start here: line start, after `:`, a flow opener or `,`, and after a
    // `- `/`? ` entry marker that itself sits where a node starts. Whitespace keeps the
    // state; any other character is node content.
    let mut node_start = true;
    // `#` starts a comment only at line start or after whitespace.
    let mut after_space = true;
    let mut previous = [' '; 2];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && c == '\\' {
            escaped = true;
            continue;
        }
        if quote == Some('\'') && c == '\'' && chars.peek() == Some(&'\'') {
            // `''` is an escaped quote inside a single-quoted scalar.
            chars.next();
            continue;
        }
        if quote == Some(c) {
            quote = None;
            node_start = false;
            after_space = false;
            continue;
        }
        if quote.is_some() {
            continue;
        }
        if c == ':' && previous == ['<', '<'] {
            return true;
        }
        match c {
            '#' if after_space => break,
            '"' | '\'' if node_start => quote = Some(c),
            '&' | '*' | '!' if node_start => return true,
            _ => {}
        }
        previous = [previous[1], c];
        after_space = c.is_whitespace();
        if !c.is_whitespace() {
            let entry_marker = node_start
                && matches!(c, '-' | '?')
                && chars.peek().is_none_or(|next| next.is_whitespace());
            node_start = entry_marker || matches!(c, ':' | '[' | '{' | ',');
        }
    }
    false
}
