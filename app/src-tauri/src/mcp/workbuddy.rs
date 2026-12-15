//! WorkBuddy 的用户级 MCP：`<data dir>/mcp.json`（默认 `~/.workbuddy/mcp.json`）。
//!
//! 格式与 CodeBuddy 相同：`{"mcpServers": {"<name>": {...}}}`。stdio 用
//! `command` / `args` / `env` / `cwd`，远程用 `url` / `headers`，`type` 取 `stdio` /
//! `http` / `sse`（缺省时有 `command` 视为 stdio，有 `url` 视为 http）。WorkBuddy 桌面端
//! 自己的 MCP 设置页读写的也是这个文件，单条用 `disabled: true` 停用；`managedBy:
//! "connector"` 的条目归连接器管理，这里不导入也不覆盖。
//!
//! 写入时只替换传输字段，条目上的其他字段（`timeout`、`description`、`defer_loading`、
//! WorkBuddy 自己的标记等）、用户自己加的服务器和顶层其他字段都原样保留。
use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path, path::PathBuf, sync::Mutex};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
const TRANSPORT_FIELDS: [&str; 7] = ["type", "command", "args", "env", "cwd", "url", "headers"];

pub(crate) fn config_path() -> PathBuf {
    crate::workbuddy_config::data_dir().join("mcp.json")
}

fn read(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"mcpServers": {}})),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Ok(json!({"mcpServers": {}}));
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|_| AppError::Config("Invalid WorkBuddy MCP JSON".into()))?;
    if !value.is_object() || value.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err(AppError::Config(
            "Invalid WorkBuddy mcpServers object".into(),
        ));
    }
    Ok(value)
}

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    sync_and_commit(id, spec, || Ok(()))
}

/// 把库里对 WorkBuddy 开着的 MCP 全部写进当前版本的 mcp.json：切换版本后调用。
/// 只增改，不删新版本里原有的条目（那些可能是用户自己在 WorkBuddy 里加的）。
/// 单条失败不中断其余条目的写入，全部尝试完再汇总错误。
pub fn sync_enabled(state: &AppState) -> Result<(), AppError> {
    let mut errors = Vec::new();
    for server in state.db.get_all_mcp_servers()?.values() {
        if server.apps.workbuddy {
            if let Err(err) = sync(&server.id, Some(&server.server)) {
                errors.push(format!("{}: {err}", server.id));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(errors.join("; ")))
    }
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let path = config_path();
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, spec), commit)
}

fn is_connector(entry: &Value) -> bool {
    entry.get("managedBy").and_then(Value::as_str) == Some("connector")
}

fn sync_file(path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let mut document = read(path)?;
    let present = document
        .get("mcpServers")
        .and_then(|servers| servers.get(id))
        .is_some();
    if spec.is_none() && !present {
        return Ok(());
    }
    if document.get("mcpServers").is_none() {
        document["mcpServers"] = json!({});
    }
    let servers = document["mcpServers"].as_object_mut().unwrap();
    if servers.get(id).is_some_and(is_connector) {
        return Err(AppError::InvalidInput(format!(
            "WorkBuddy MCP server '{id}' is managed by a WorkBuddy connector"
        )));
    }
    match spec {
        Some(spec) => {
            let native = unified_spec(spec);
            super::validation::validate_server_spec(&native)?;
            let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
            let object = merged
                .as_object_mut()
                .ok_or_else(|| AppError::Config("Invalid WorkBuddy MCP entry".into()))?;
            for field in TRANSPORT_FIELDS {
                object.remove(field);
            }
            object.remove("disabled");
            object.extend(native.as_object().cloned().unwrap_or_default());
            servers.insert(id.into(), merged);
        }
        None => {
            servers.remove(id);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }
    let json = serde_json::to_string_pretty(&document)
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    atomic_write_private(path, format!("{json}\n").as_bytes())
}

pub fn import(state: &AppState) -> Result<usize, AppError> {
    let document = read(&config_path())?;
    let (mut existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    let mut skipped = Vec::new();
    for (id, native) in document
        .get("mcpServers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if unreadable.contains(id) {
            skipped.push(format!("'{id}': stored server is unreadable"));
            continue;
        }
        if is_connector(native) {
            continue;
        }
        let spec = transport_spec(native);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}': invalid transport configuration"));
            continue;
        }
        let enabled = native.get("disabled").and_then(Value::as_bool) != Some(true);
        let server = if let Some(mut server) = existing.shift_remove(id) {
            if transport_spec(&server.server) != spec {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            server.apps.workbuddy = enabled;
            server
        } else {
            count += 1;
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps: McpApps {
                    workbuddy: enabled,
                    ..Default::default()
                },
                description: native
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_string),
                homepage: None,
                docs: None,
                tags: vec![],
            }
        };
        state.db.save_mcp_server(&server)?;
    }
    if skipped.is_empty() {
        Ok(count)
    } else {
        Err(AppError::InvalidInput(format!(
            "Imported {count} WorkBuddy MCP servers; skipped {}. Native configurations were preserved.",
            skipped.join("; ")
        )))
    }
}

/// 只保留传输相关字段的统一格式，用于导入和冲突比较。
fn transport_spec(spec: &Value) -> Value {
    let mut spec = unified_spec(spec);
    if let Some(object) = spec.as_object_mut() {
        object.retain(|key, _| TRANSPORT_FIELDS.contains(&key.as_str()));
    }
    spec
}

/// 补齐 `type`：WorkBuddy 和 CC Switch 都用 `stdio` / `http` / `sse`；`streamable-http`
/// 是同一种传输的别名。
fn unified_spec(native: &Value) -> Value {
    let mut spec = native.clone();
    let Some(object) = spec.as_object_mut() else {
        return spec;
    };
    match object.get("type").and_then(Value::as_str) {
        Some("streamable-http" | "streamableHttp" | "remote") => {
            object.insert("type".into(), json!("http"));
        }
        Some(_) => {}
        None if object.contains_key("command") => {
            object.insert("type".into(), json!("stdio"));
        }
        None if object.contains_key("url") => {
            object.insert("type".into(), json!("http"));
        }
        None => {}
    }
    spec
}

