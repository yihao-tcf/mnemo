//! Cursor 编辑器聊天面板（Composer / Agent 面板）的记录：
//! `<应用数据目录>/Cursor/User/globalStorage/state.vscdb` 的 `cursorDiskKV` 表（键值表，值是 JSON）。
//! - `composerData:<id>`：一个对话（name、createdAt、lastUpdatedAt、workspaceIdentifier）。
//!   消息顺序在 `fullConversationHeadersOnly`（旧一些的版本），或分块存在 `composerConvHeaders:<id>:000000…`；
//!   更早的版本把整段对话内联在 `conversation` 里。
//! - `bubbleId:<id>:<bubbleId>`：一条消息。`type` 1 是用户、2 是 AI；AI 的一条要么是正文，
//!   要么是思考（`thinking.text`），要么是一次工具调用（`toolFormerData`：name、params、result、status）。
//!
//! 只读打开（Cursor 运行时也能读）。同一个对话在 agent-transcripts 里也有转写，这里信息更全
//! （有工具结果、时间和模型），所以 `cursor.rs` 会优先用这里的，转写只补这里没有的对话。
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{types::Value as SqlValue, Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

use super::blocks::{assign_turn_ids, thinking_block, tool_call_block, tool_result_block, ToolSource};
use super::utils::{truncate_summary, ScanStatus, TITLE_MAX_CHARS};
use crate::session_manager::model::{ContentRef, MessageMeta, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

const TABLE: &str = "cursorDiskKV";

/// Cursor 编辑器的全局状态库（macOS 在 ~/Library/Application Support，Windows 在 %APPDATA%，Linux 在 ~/.config）
pub(crate) fn db_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(crate::config::get_home_dir)
        .join("Cursor")
        .join("User")
        .join("globalStorage")
        .join("state.vscdb")
}

pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    super::qwenwork::parse_sqlite_source(source)
}

/// 回取全文时的归属检查：只能读这个对话自己的行
pub(crate) fn row_belongs(key: &str, composer_id: &str) -> bool {
    key == format!("composerData:{composer_id}") || key.starts_with(&format!("bubbleId:{composer_id}:"))
}

fn open(db: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Ok(conn)
}

fn sql_json(value: SqlValue) -> Option<Value> {
    match value {
        SqlValue::Text(text) => serde_json::from_str(&text).ok(),
        SqlValue::Blob(bytes) => serde_json::from_slice(&bytes).ok(),
        _ => None,
    }
}

fn get_json(conn: &Connection, key: &str) -> Option<Value> {
    conn.query_row(&format!("SELECT value FROM {TABLE} WHERE key = ?1"), [key], |row| row.get::<_, SqlValue>(0))
        .optional()
        .ok()
        .flatten()
        .and_then(sql_json)
}

/// 键以 `prefix` 开头的所有行（按键排序）；用范围查询走主键索引
fn rows_with_prefix(conn: &Connection, prefix: &str) -> rusqlite::Result<Vec<(String, Value)>> {
    let Some(last) = prefix.chars().last() else { return Ok(Vec::new()) };
    let upper = format!("{}{}", &prefix[..prefix.len() - last.len_utf8()], char::from_u32(last as u32 + 1).unwrap_or(last));
    let mut stmt = conn.prepare(&format!("SELECT key, value FROM {TABLE} WHERE key >= ?1 AND key < ?2 ORDER BY key"))?;
    let rows = stmt.query_map([prefix, upper.as_str()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, SqlValue>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (k, v) = row?;
        if let Some(v) = sql_json(v) {
            out.push((k, v));
        }
    }
    Ok(out)
}

fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn bubble_ts(bubble: &Value) -> Option<i64> {
    bubble
        .get("startedAtMs")
        .and_then(Value::as_i64)
        .or_else(|| str_at(bubble, "/createdAt").and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis()))
        .or_else(|| bubble.get("createdAt").and_then(Value::as_i64))
}

/// 一条消息和它在库里的位置（回取全文用）
struct Bubble {
    key: String,
    /// 行内 JSON Pointer 前缀：单独存的气泡是空串，内联在 composerData 里的是 `/conversation/<i>`
    prefix: String,
    value: Value,
}

/// 按对话顺序取出全部消息
fn load_bubbles(conn: &Connection, composer_id: &str, data: &Value) -> Vec<Bubble> {
    if let Some(inline) = data.get("conversation").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return inline
            .iter()
            .enumerate()
            .map(|(i, value)| Bubble { key: format!("composerData:{composer_id}"), prefix: format!("/conversation/{i}"), value: value.clone() })
            .collect();
    }
    let fetch = |bubble_id: &str| {
        let key = format!("bubbleId:{composer_id}:{bubble_id}");
        get_json(conn, &key).map(|value| Bubble { key, prefix: String::new(), value })
    };
    let ids = header_ids(conn, composer_id, data);
    if !ids.is_empty() {
        return ids.iter().filter_map(|id| fetch(id)).collect();
    }
    // 没有顺序表：取出这个对话的全部气泡，按时间排
    let mut bubbles: Vec<Bubble> = rows_with_prefix(conn, &format!("bubbleId:{composer_id}:"))
        .unwrap_or_default()
        .into_iter()
        .map(|(key, value)| Bubble { key, prefix: String::new(), value })
        .collect();
    bubbles.sort_by_key(|b| bubble_ts(&b.value).unwrap_or(i64::MAX));
    bubbles
}

/// 消息顺序表里的气泡 id 和类型
fn headers(conn: &Connection, composer_id: &str, data: &Value) -> Vec<(String, i64)> {
    let collect = |items: &[Value]| -> Vec<(String, i64)> {
        items
            .iter()
            .filter_map(|h| Some((h.get("bubbleId")?.as_str()?.to_string(), h.get("type").and_then(Value::as_i64).unwrap_or(0))))
            .collect()
    };
    if let Some(items) = data.get("fullConversationHeadersOnly").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return collect(items);
    }
    rows_with_prefix(conn, &format!("composerConvHeaders:{composer_id}:"))
        .unwrap_or_default()
        .iter()
        .flat_map(|(_, chunk)| collect(chunk.as_array().map(Vec::as_slice).unwrap_or_default()))
        .collect()
}

fn header_ids(conn: &Connection, composer_id: &str, data: &Value) -> Vec<String> {
    headers(conn, composer_id, data).into_iter().map(|(id, _)| id).collect()
}

/// 第一条有内容的用户消息（扫描列表用，只读用户气泡）
fn first_prompt(conn: &Connection, composer_id: &str, data: &Value) -> Option<String> {
    let text = |bubble: &Value| str_at(bubble, "/text").map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let is_user = |bubble: &Value| bubble.get("type").and_then(Value::as_i64) == Some(1);
    if let Some(inline) = data.get("conversation").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return inline.iter().filter(|b| is_user(b)).find_map(text);
    }
    let heads = headers(conn, composer_id, data);
    if !heads.is_empty() {
        return heads
            .iter()
            .filter(|(_, kind)| *kind == 1)
            .find_map(|(id, _)| get_json(conn, &format!("bubbleId:{composer_id}:{id}")).as_ref().and_then(text));
    }
    load_bubbles(conn, composer_id, data).iter().filter(|b| is_user(&b.value)).find_map(|b| text(&b.value))
}

/// 对话所在的工作区目录：composerData 里有 uri 就用；只有工作区 id 时去 workspaceStorage/<id>/workspace.json 查
fn workspace_dir(db: &Path, data: &Value) -> Option<String> {
    if let Some(path) = str_at(data, "/workspaceIdentifier/uri/fsPath") {
        return Some(path.to_string());
    }
    let id = str_at(data, "/workspaceIdentifier/id").filter(|id| *id != "empty-window")?;
    let file = db.parent()?.parent()?.join("workspaceStorage").join(id).join("workspace.json");
    let json: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let folder = json.get("folder").and_then(Value::as_str)?;
    url::Url::parse(folder).ok()?.to_file_path().ok().map(|p| p.to_string_lossy().into_owned())
}

/// 扫描结果按库文件（含 WAL）的修改时间和大小缓存，库没变就不重读
type ScanKey = Vec<(u64, i64)>;
static SCAN_CACHE: Mutex<Option<(PathBuf, ScanKey, Vec<SessionMeta>)>> = Mutex::new(None);

fn scan_key(db: &Path) -> ScanKey {
    [db.to_path_buf(), PathBuf::from(format!("{}-wal", db.display()))]
        .iter()
        .map(|p| {
            std::fs::metadata(p)
                .map(|m| {
                    let modified = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    (m.len(), modified)
                })
                .unwrap_or((0, 0))
        })
        .collect()
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let db = db_path();
    if !db.is_file() {
        return Vec::new();
    }
    let key = scan_key(&db);
    if let Ok(cache) = SCAN_CACHE.lock() {
        if let Some((path, cached_key, sessions)) = cache.as_ref() {
            if *path == db && *cached_key == key {
                return sessions.clone();
            }
        }
    }
    match scan_db(&db) {
        Ok(sessions) => {
            if let Ok(mut cache) = SCAN_CACHE.lock() {
                *cache = Some((db, key, sessions.clone()));
            }
            sessions
        }
        Err(e) => {
            status.incomplete = true;
            log::warn!("读取 Cursor 聊天面板记录失败 {}: {e}", db.display());
            Vec::new()
        }
    }
}

fn scan_db(db: &Path) -> rusqlite::Result<Vec<SessionMeta>> {
    let conn = open(db)?;
    // 子 Agent 的对话挂在主对话下，不单独列出（旧版没有这张表）
    let subagents: HashSet<String> = conn
        .prepare("SELECT composerId FROM composerHeaders WHERE isSubagent = 1")
        .and_then(|mut stmt| stmt.query_map([], |row| row.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    let mut sessions = Vec::new();
    for (key, data) in rows_with_prefix(&conn, "composerData:")? {
        let id = key.trim_start_matches("composerData:").to_string();
        if subagents.contains(&id) || data.get("subagentInfo").is_some_and(|v| !v.is_null()) {
            continue;
        }
        let Some(prompt) = first_prompt(&conn, &id, &data) else { continue };
        let title = str_at(&data, "/name").map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&prompt).to_string();
        let created = data.get("createdAt").and_then(Value::as_i64);
        sessions.push(SessionMeta {
            provider_id: super::cursor::PROVIDER_ID.into(),
            session_id: id.clone(),
            title: Some(truncate_summary(&title, TITLE_MAX_CHARS)),
            summary: Some(truncate_summary(&prompt, 200)),
            project_dir: workspace_dir(db, &data),
            created_at: created,
            last_active_at: data.get("lastUpdatedAt").and_then(Value::as_i64).or(created),
            source_path: Some(format!("sqlite:{}:{id}", db.to_string_lossy())),
            ..Default::default()
        });
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.last_active_at));
    Ok(sessions)
}

/// 工具结果：常见工具取主要字段（终端输出、文件内容、搜索结果），其他原样
fn result_text(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::String(text)) => text,
        Ok(Value::Object(map)) => {
            for field in ["output", "contents", "content", "text", "error"] {
                if let Some(text) = map.get(field).and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                    return text.to_string();
                }
            }
            if let Some(refs) = map.get("references").and_then(Value::as_array) {
                let chunks: Vec<&str> = refs.iter().filter_map(|r| r.get("chunk").and_then(Value::as_str)).collect();
                if !chunks.is_empty() {
                    return chunks.join("\n\n");
                }
            }
            serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| raw.to_string())
        }
        _ => raw.to_string(),
    }
}

fn tool_input(tool: &Value) -> Value {
    let parsed = ["params", "rawArgs"]
        .iter()
        .find_map(|field| tool.get(*field).and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok()))
        .unwrap_or(Value::Null);
    match parsed {
        Value::Object(mut map) => {
            map.remove("toolCallId");
            Value::Object(map)
        }
        other => other,
    }
}

fn without_redacted(text: &str) -> String {
    text.lines().filter(|l| l.trim() != "[REDACTED]").collect::<Vec<_>>().join("\n").trim().to_string()
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db, composer_id) = parse_sqlite_source(source).ok_or("无效的 Cursor 会话来源")?;
    let conn = open(&db).map_err(|e| format!("无法打开 Cursor 数据库: {e}"))?;
    let data = get_json(&conn, &format!("composerData:{composer_id}")).ok_or("会话已不存在")?;
    let mut messages = Vec::new();
    let mut model: Option<String> = None;
    for bubble in load_bubbles(&conn, &composer_id, &data) {
        push_bubble(&mut messages, &bubble, &mut model);
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn push_bubble(out: &mut Vec<SessionMessage>, bubble: &Bubble, model: &mut Option<String>) {
    let value = &bubble.value;
    let ts = bubble_ts(value);
    let id = str_at(value, "/bubbleId").map(str::to_string).unwrap_or_else(|| bubble.key.clone());
    let pointer = |p: &str| ContentRef::Sqlite {
        table: TABLE.into(),
        id: bubble.key.clone(),
        column: "value".into(),
        pointer: format!("{}{p}", bubble.prefix),
    };
    let mut push = |role: &str, blocks: Vec<SessionBlock>, meta: Option<MessageMeta>| {
        if blocks.is_empty() {
            return;
        }
        let mut message = SessionMessage::from_blocks(role, ts, blocks);
        message.id = Some(if role == "tool" { format!("{id}#result") } else { id.clone() });
        message.meta = meta;
        out.push(message);
    };
    match value.get("type").and_then(Value::as_i64) {
        Some(1) => {
            if let Some(name) = str_at(value, "/modelInfo/modelName").filter(|m| !m.is_empty() && *m != "default") {
                *model = Some(name.to_string());
            }
            let text = str_at(value, "/text").unwrap_or_default().trim();
            if !text.is_empty() {
                push("user", vec![SessionBlock::text(text.to_string())], None);
            }
        }
        Some(2) => {
            let mut blocks = Vec::new();
            if let Some(thinking) = str_at(value, "/thinking/text").filter(|t| !t.trim().is_empty()) {
                let duration = value.get("thinkingDurationMs").and_then(Value::as_u64);
                blocks.push(thinking_block(thinking, None, duration, || Some(pointer("/thinking/text"))));
            }
            let text = without_redacted(str_at(value, "/text").unwrap_or_default());
            if !text.is_empty() {
                blocks.push(SessionBlock::text(text));
            }
            let tool = value.get("toolFormerData").filter(|t| t.is_object());
            let mut result = None;
            if let Some(tool) = tool {
                let name = str_at(tool, "/name").unwrap_or("tool");
                let call_id = str_at(tool, "/toolCallId").map(str::to_string).unwrap_or_else(|| id.clone());
                let arg_pointer = if tool.get("params").and_then(Value::as_str).is_some() {
                    "/toolFormerData/params"
                } else {
                    "/toolFormerData/rawArgs"
                };
                blocks.push(tool_call_block(ToolSource::Generic, call_id.clone(), name, &tool_input(tool), || {
                    Some(pointer(arg_pointer))
                }));
                let status = match str_at(tool, "/status") {
                    Some("completed") => ToolStatus::Success,
                    Some("error") => ToolStatus::Error,
                    _ => ToolStatus::Unknown,
                };
                if let Some(raw) = str_at(tool, "/result").filter(|r| !r.trim().is_empty()) {
                    result = Some(tool_result_block(call_id, status, &result_text(raw), || Some(pointer("/toolFormerData/result"))));
                }
            }
            let meta = model.clone().map(|m| MessageMeta { model: Some(m), ..Default::default() });
            push("assistant", blocks, meta);
            if let Some(result) = result {
                push("tool", vec![result], None);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(conn: &Connection, key: &str, value: Value) {
        conn.execute("INSERT INTO cursorDiskKV VALUES (?1, ?2)", rusqlite::params![key, value.to_string()]).unwrap();
    }

    #[test]
    fn composer_bubbles_in_header_order() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("state.vscdb");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);").unwrap();
        kv(&conn, "composerData:c1", serde_json::json!({
            "name": "排查告警", "createdAt": 1793842759000i64, "lastUpdatedAt": 1793842799000i64,
            "workspaceIdentifier": {"id": "w", "uri": {"fsPath": "/work/proj"}},
            "fullConversationHeadersOnly": []
        }));
        kv(&conn, "composerConvHeaders:c1:000000", serde_json::json!([
            {"bubbleId": "u1", "type": 1}, {"bubbleId": "a1", "type": 2}, {"bubbleId": "a2", "type": 2}
        ]));
        kv(&conn, "composerConvHeaders:c1:000001", serde_json::json!([{"bubbleId": "a3", "type": 2}]));
        kv(&conn, "bubbleId:c1:u1", serde_json::json!({"type": 1, "bubbleId": "u1", "text": "为什么只发了恢复短信", "modelInfo": {"modelName": "grok-4.7"}, "createdAt": "2026-11-05T01:39:19.394Z"}));
        kv(&conn, "bubbleId:c1:a1", serde_json::json!({"type": 2, "bubbleId": "a1", "thinking": {"text": "先查日志"}, "thinkingDurationMs": 900}));
        kv(&conn, "bubbleId:c1:a2", serde_json::json!({"type": 2, "bubbleId": "a2", "toolFormerData": {
            "toolCallId": "t1", "name": "run_terminal_command_v2", "status": "completed",
            "params": "{\"command\":\"ls\",\"toolCallId\":\"t1\"}", "result": "{\"output\":\"a.log\\n\",\"rejected\":false}"}}));
        kv(&conn, "bubbleId:c1:a3", serde_json::json!({"type": 2, "bubbleId": "a3", "text": "是告警规则的问题\n\n[REDACTED]"}));
        // 另一个对话：只有草稿，没有用户消息，不列出
        kv(&conn, "composerData:draft", serde_json::json!({"fullConversationHeadersOnly": []}));
        drop(conn);

        let sessions = scan_db(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title.as_deref(), Some("排查告警"));
        assert_eq!(sessions[0].summary.as_deref(), Some("为什么只发了恢复短信"));
        assert_eq!(sessions[0].project_dir.as_deref(), Some("/work/proj"));

        let messages = load_messages_sqlite(sessions[0].source_path.as_deref().unwrap()).unwrap();
        let roles: Vec<_> = messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "assistant", "tool", "assistant"]);
        assert_eq!(messages[0].ts, Some(1793842759394));
        assert_eq!(messages[2].meta.as_ref().and_then(|m| m.model.as_deref()), Some("grok-4.7"));
        assert!(matches!(&messages[3].blocks[0], SessionBlock::ToolResult { .. }));
        assert!(matches!(&messages[4].blocks[0], SessionBlock::Text { text, .. } if text == "是告警规则的问题"));
        assert!(row_belongs("bubbleId:c1:a2", "c1"));
        assert!(!row_belongs("bubbleId:c10:a2", "c1"));
    }

    #[test]
    fn inline_conversation_and_result_text() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("state.vscdb");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);").unwrap();
        kv(&conn, "composerData:old", serde_json::json!({"createdAt": 1700000000000i64, "conversation": [
            {"type": 1, "bubbleId": "u", "text": "旧版对话"}, {"type": 2, "bubbleId": "a", "text": "好"}
        ]}));
        drop(conn);
        let sessions = scan_db(&db).unwrap();
        assert_eq!(sessions[0].title.as_deref(), Some("旧版对话"));
        let messages = load_messages_sqlite(sessions[0].source_path.as_deref().unwrap()).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(result_text(r#"{"contents":"Error: File not found","totalLinesInFile":0}"#), "Error: File not found");
    }
}

