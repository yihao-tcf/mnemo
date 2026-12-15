//! Octop 的会话：`~/.octop/octop.db`（明文 SQLite，WAL）。
//! - `threads`：一个对话（thread_id、agent_id、title、created_at / last_active，秒）；
//! - `thread_messages`：按 `seq` 排好的消息，`message_json` 是 LangChain 的序列化格式
//!   `{type: human | ai | tool, data: {content, tool_calls, tool_call_id, status, additional_kwargs.reasoning_content}}`。
//!
//! `sourcePath` 是 `sqlite:<octop.db>:<thread_id>`；工作目录记成该 Agent 的目录 `~/.octop/agents/<agent_id>`，
//! 界面上同一个 Agent 的对话归在一起。
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

use super::blocks::{assign_turn_ids, thinking_block, tool_call_block, tool_result_block, ToolSource};
use super::utils::{extract_text, truncate_summary, ScanStatus, TITLE_MAX_CHARS};
use crate::session_manager::model::{ContentRef, MessageMeta, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "octop";

pub fn session_roots() -> Vec<PathBuf> {
    vec![crate::agent_dirs::data_dir("octop")]
}

pub(crate) fn db_path() -> PathBuf {
    crate::agent_dirs::data_dir("octop").join("octop.db")
}

pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    super::qwenwork::parse_sqlite_source(source)
}

fn open(db: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Ok(conn)
}

fn to_ms(ts: Option<i64>) -> Option<i64> {
    ts.filter(|t| *t > 0).map(|t| if t < 100_000_000_000 { t * 1000 } else { t })
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let db = db_path();
    if !db.is_file() {
        return Vec::new();
    }
    scan_db(&db).unwrap_or_else(|e| {
        status.incomplete = true;
        log::warn!("读取 Octop 会话失败 {}: {e}", db.display());
        Vec::new()
    })
}

fn human_text(message_json: &str) -> String {
    serde_json::from_str::<Value>(message_json)
        .ok()
        .and_then(|v| v.pointer("/data/content").map(extract_text))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn scan_db(db: &Path) -> rusqlite::Result<Vec<SessionMeta>> {
    let conn = open(db)?;
    let agents_dir = db.parent().map(|d| d.join("agents"));
    let mut stmt = conn.prepare(
        "SELECT t.thread_id, t.agent_id, t.title, t.created_at, t.last_active,
                (SELECT m.message_json FROM thread_messages m
                  WHERE m.thread_id = t.thread_id AND m.role = 'human' ORDER BY m.seq LIMIT 1)
           FROM threads t ORDER BY t.last_active DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<i64>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut sessions = Vec::new();
    for (thread_id, agent_id, title, created, active, first) in rows.flatten() {
        let Some(prompt) = first.as_deref().map(human_text).filter(|t| !t.is_empty()) else {
            continue;
        };
        let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| prompt.clone());
        sessions.push(SessionMeta {
            provider_id: PROVIDER_ID.into(),
            session_id: thread_id.clone(),
            title: Some(truncate_summary(&title, TITLE_MAX_CHARS)),
            summary: Some(truncate_summary(&prompt, 200)),
            project_dir: agents_dir.as_ref().map(|d| d.join(&agent_id).to_string_lossy().into_owned()),
            created_at: to_ms(created),
            last_active_at: to_ms(active).or(to_ms(created)),
            source_path: Some(format!("sqlite:{}:{thread_id}", db.to_string_lossy())),
            ..Default::default()
        });
    }
    Ok(sessions)
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db, thread_id) = parse_sqlite_source(source).ok_or("无效的 Octop 会话来源")?;
    let conn = open(&db).map_err(|e| format!("无法打开 Octop 数据库: {e}"))?;
    let exists = conn
        .query_row("SELECT 1 FROM threads WHERE thread_id = ?1", [&thread_id], |_| Ok(()))
        .optional()
        .map_err(|e| format!("读取 Octop 会话失败: {e}"))?;
    if exists.is_none() {
        return Err("会话已不存在".into());
    }
    let mut stmt = conn
        .prepare("SELECT id, role, message_json, created_at FROM thread_messages WHERE thread_id = ?1 ORDER BY seq")
        .map_err(|e| format!("读取 Octop 消息失败: {e}"))?;
    let rows = stmt
        .query_map([&thread_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, Option<i64>>(3)?))
        })
        .map_err(|e| format!("读取 Octop 消息失败: {e}"))?;
    let mut messages = Vec::new();
    for (row_id, role, json, created) in rows.flatten() {
        let value: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
        push_row(&mut messages, row_id, &role, &value, to_ms(created));
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn push_row(out: &mut Vec<SessionMessage>, row_id: i64, role: &str, value: &Value, ts: Option<i64>) {
    let data = value.get("data").unwrap_or(&Value::Null);
    let pointer = |p: &str| ContentRef::Sqlite {
        table: "thread_messages".into(),
        id: row_id.to_string(),
        column: "message_json".into(),
        pointer: format!("/data/{p}"),
    };
    let mut push = |role: &str, blocks: Vec<SessionBlock>, meta: Option<MessageMeta>| {
        if blocks.is_empty() {
            return;
        }
        let mut message = SessionMessage::from_blocks(role, ts, blocks);
        message.id = Some(row_id.to_string());
        message.meta = meta;
        out.push(message);
    };
    let text = data.get("content").map(extract_text).unwrap_or_default();
    match role {
        "human" => {
            if !text.trim().is_empty() {
                push("user", vec![SessionBlock::text(text.trim().to_string())], None);
            }
        }
        "ai" => {
            let mut blocks = Vec::new();
            if let Some(reasoning) = data.pointer("/additional_kwargs/reasoning_content").and_then(Value::as_str) {
                if !reasoning.trim().is_empty() {
                    blocks.push(thinking_block(reasoning, None, None, || Some(pointer("additional_kwargs/reasoning_content"))));
                }
            }
            if !text.trim().is_empty() {
                blocks.push(SessionBlock::text(text.trim().to_string()));
            }
            for (index, call) in data.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate() {
                let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                let id = call.get("id").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("{row_id}-{index}"));
                let args = call.get("args").cloned().unwrap_or(Value::Null);
                blocks.push(tool_call_block(ToolSource::Generic, id, name, &args, || Some(pointer(&format!("tool_calls/{index}/args")))));
            }
            let model = data.pointer("/response_metadata/model_name").and_then(Value::as_str);
            push("assistant", blocks, model.map(|m| MessageMeta { model: Some(m.to_string()), ..Default::default() }));
        }
        "tool" => {
            let call_id = data.get("tool_call_id").and_then(Value::as_str).unwrap_or_default().to_string();
            let status = match data.get("status").and_then(Value::as_str) {
                Some("success") => ToolStatus::Success,
                Some("error") => ToolStatus::Error,
                _ => ToolStatus::Unknown,
            };
            push("tool", vec![tool_result_block(call_id, status, &text, || Some(pointer("content")))], None);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octop_threads_and_langchain_messages() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("octop.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE threads (thread_id TEXT, agent_id TEXT, title TEXT, created_at INTEGER, last_active INTEGER);
               CREATE TABLE thread_messages (id INTEGER PRIMARY KEY, thread_id TEXT, seq INTEGER, role TEXT, message_json TEXT, created_at INTEGER);
               INSERT INTO threads VALUES ('thr_1', 'main', '功能咨询', 1793771740, 1793771746);
               INSERT INTO thread_messages VALUES (1, 'thr_1', 1, 'human', '{"type":"human","data":{"content":"你能做什么"}}', 1793771740496);
               INSERT INTO thread_messages VALUES (2, 'thr_1', 2, 'ai', '{"type":"ai","data":{"content":"","additional_kwargs":{"reasoning_content":"想想"},"tool_calls":[{"name":"ls","args":{"path":"/"},"id":"c1"}],"response_metadata":{"model_name":"m1"}}}', 1793771741000);
               INSERT INTO thread_messages VALUES (3, 'thr_1', 3, 'tool', '{"type":"tool","data":{"content":"a b","tool_call_id":"c1","status":"success"}}', 1793771742000);
               INSERT INTO thread_messages VALUES (4, 'thr_1', 4, 'ai', '{"type":"ai","data":{"content":"很多事"}}', 1793771743000);"#,
        )
        .unwrap();
        drop(conn);
        let sessions = scan_db(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title.as_deref(), Some("功能咨询"));
        assert_eq!(sessions[0].created_at, Some(1793771740000));
        let messages = load_messages_sqlite(sessions[0].source_path.as_deref().unwrap()).unwrap();
        let roles: Vec<_> = messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
        assert_eq!(messages[1].blocks.len(), 2);
    }
}
