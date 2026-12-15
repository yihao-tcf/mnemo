use crate::app_config::{AppType, McpApps, McpServer};
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use crate::qoder_config::{current_edition, settings_write_lock as write_lock, QoderEdition};
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path};

const TRANSPORT_FIELDS: [&str; 8] = [
    "command",
    "args",
    "env",
    "url",
    "headers",
    "type",
    "transport",
    "cwd",
];

fn read(path: &Path) -> Result<JsoncDocument, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let document = JsoncDocument::parse(text.trim_start_matches('\u{feff}'))?;
    if document.root_key_count("mcpServers")? > 1
        || document
            .value()
            .get("mcpServers")
            .is_some_and(|v| !v.is_object())
    {
        return Err(AppError::Config(
            "Invalid Qoder CLI mcpServers object".into(),
        ));
    }
    Ok(document)
}

/// MCP 只写设备上选中的那个版本（`qoderEdition`）；切换版本时由设置保存重新投影。
fn settings_path(edition: QoderEdition) -> std::path::PathBuf {
    crate::qoder_config::edition_data_dir(edition).join("settings.json")
}

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let edition = current_edition();
    let _guard = write_lock(edition)
        .lock()
        .map_err(|e| AppError::Message(e.to_string()))?;
    sync_file(&settings_path(edition), id, spec)
}

/// 把库里对 Qoder 开着的 MCP 全部写进当前版本的 settings.json：切换版本后调用。
/// 只增改，不删新版本里原有的条目（那些可能是用户自己在 Qoder 里加的）。
pub fn sync_enabled(state: &AppState) -> Result<(), AppError> {
    for server in state.db.get_all_mcp_servers()?.values() {
        if server.apps.qoder {
            sync(&server.id, Some(&server.server))?;
        }
    }
    Ok(())
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let edition = current_edition();
    let _guard = write_lock(edition)
        .lock()
        .map_err(|e| AppError::Message(e.to_string()))?;
    let path = settings_path(edition);
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, spec), commit)
}

fn sync_file(path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let mut source = read(path)?;
    let mut document = source.value().clone();
    if document.get("mcpServers").is_none() {
        document["mcpServers"] = json!({});
    }
    let servers = document["mcpServers"].as_object_mut().unwrap();
    if let Some(spec) = spec {
        super::validation::validate_server_spec(&unified_spec(spec))?;
        let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
        let object = merged
            .as_object_mut()
            .ok_or_else(|| AppError::Config("Invalid Qoder CLI MCP entry".into()))?;
        let native = unified_spec(spec);
        for field in TRANSPORT_FIELDS {
            if field == "cwd" && native["type"] == "stdio" && native.get("cwd").is_none() {
                continue;
            }
            object.remove(field);
        }
        // 不写 `disabled`：Qoder 里自己停用的条目保持停用，缺省就是启用
        object.extend(native.as_object().unwrap().clone());
        servers.insert(id.into(), merged);
    } else {
        servers.remove(id);
    }
    crate::qoder_config::write_settings(path, &mut source, &mut document)
}

pub fn import(state: &AppState) -> Result<usize, AppError> {
    let app = &AppType::Qoder;
    let source = read(&settings_path(current_edition()))?;
    let document = source.value();
    let mut existing = state.db.get_all_mcp_servers()?;
    let mut count = 0;
    let mut skipped = Vec::new();
    for (id, native) in document["mcpServers"].as_object().into_iter().flatten() {
        let mut spec = unified_spec(native);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}': invalid transport configuration"));
            continue;
        }
        let enabled = native
            .get("disabled")
            .and_then(Value::as_bool)
            .map(|disabled| !disabled)
            .unwrap_or(true);
        spec.as_object_mut().unwrap().remove("disabled");
        let server = if let Some(mut server) = existing.shift_remove(id) {
            if transport_spec(&server.server) != transport_spec(&spec) {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            server.apps.set_enabled_for(app, enabled);
            server
        } else {
            count += 1;
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps: {
                    let mut apps = McpApps::default();
                    apps.set_enabled_for(app, enabled);
                    apps
                },
                description: None,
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
            "Imported {count} Qoder CLI MCP servers; skipped {}. Native configurations were preserved.",
            skipped.join("; ")
        )))
    }
}

fn transport_spec(spec: &Value) -> Value {
    let mut spec = unified_spec(spec);
    if let Some(object) = spec.as_object_mut() {
        object.retain(|key, _| TRANSPORT_FIELDS.contains(&key.as_str()));
    }
    spec
}

fn unified_spec(native: &Value) -> Value {
    let mut spec = native.clone();
    if let Some(object) = spec.as_object_mut() {
        if let Some(transport) = object.remove("transport") {
            object.insert("type".into(), transport);
        }
    }
    if spec["type"] == "streamable-http"
        || (spec.is_object() && spec.get("type").is_none() && spec.get("url").is_some())
    {
        spec["type"] = json!("http");
    } else if spec.is_object() && spec.get("type").is_none() && spec.get("command").is_some() {
        spec["type"] = json!("stdio");
    }
    spec
}

