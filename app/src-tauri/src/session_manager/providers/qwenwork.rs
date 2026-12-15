//! 千问办公（QwenWork）。
//!
//! 会话、标题和按顺序排好的消息以 `agents.db` 为准（项目目录下的 JSONL 混有只给模型看的注入内容，
//! 不拿来兜底）。一个子会话（`sub_chats`）是一个智忆会话：
//! - `sourcePath`：`sqlite:<agents.db>:<sub_chats.id>`；
//! - 标题：`sub_chats.name` → `chats.name` → 第一条用户消息；工作目录：`chats.worktree_path`；
//! - 已删除的对话（`chats.deleted_at`）和没有用户消息的会话不列出。
//!
//! `messages.parts` 是 AI SDK 风格的分段：`text`、`tool-<工具名>`（`input` / `output` / `state`），
//! 思考是 `tool-Thinking`（正文在 `input.text`）。用户文本里的 `@[mcp-server:…]`、`@[image:…]`、
//! `@[file:…]` 是结构化标记，去掉。
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

use super::blocks::{assign_turn_ids, thinking_block, tool_call_block, tool_result_block, ToolSource};
use super::utils::{truncate_summary, ScanStatus, TITLE_MAX_CHARS};
use crate::session_manager::model::{ContentRef, MessageMeta, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "qwenwork";

pub fn session_roots() -> Vec<PathBuf> {
    vec![crate::qwenwork_config::data_dir()]
}

/// `sqlite:<db>:<sub_chat_id>` → (db, sub_chat_id)。Windows 路径里有盘符冒号，按最后一个冒号分。
pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    let rest = source.strip_prefix("sqlite:")?;
    let sep = rest.rfind(':')?;
    let id = &rest[sep + 1..];
    (!id.is_empty() && sep > 0).then(|| (PathBuf::from(&rest[..sep]), id.to_string()))
}

fn source_path(db: &Path, sub_chat_id: &str) -> String {
    format!("sqlite:{}:{sub_chat_id}", db.to_string_lossy())
}

fn open(db: &Path) -> rusqlite::Result<Connection> {
    // 千问办公运行时数据库处于 WAL 模式；只读打开即可读到已提交的内容，不加锁、不写入
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Ok(conn)
}

/// 秒 / 毫秒统一成毫秒
fn to_ms(ts: Option<i64>) -> Option<i64> {
    ts.filter(|t| *t > 0).map(|t| if t < 100_000_000_000 { t * 1000 } else { t })
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let db = crate::qwenwork_config::db_path();
    if !db.is_file() {
        return Vec::new();
    }
    scan_db(&db).unwrap_or_else(|e| {
        status.incomplete = true;
        log::warn!("读取千问办公会话失败 {}: {e}", db.display());
        Vec::new()
    })
}

fn scan_db(db: &Path) -> rusqlite::Result<Vec<SessionMeta>> {
    let conn = open(db)?;
    let mut stmt = conn.prepare(
        "SELECT sc.id, sc.name, sc.created_at, sc.updated_at, c.name, c.worktree_path,
                (SELECT m.parts FROM messages m
                  WHERE m.sub_chat_id = sc.id AND m.role = 'user'
                  ORDER BY m.sequence LIMIT 1)
           FROM sub_chats sc JOIN chats c ON c.id = sc.chat_id
          WHERE c.deleted_at IS NULL
          ORDER BY sc.updated_at DESC, sc.id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut sessions = Vec::new();
    for row in rows.flatten() {
        let (id, sub_name, created, updated, chat_name, cwd, first_parts) = row;
        // 没有用户消息的会话（刚开就关的）不列出
        let Some(prompt) = first_parts.as_deref().map(user_text).filter(|t| !t.is_empty()) else {
            continue;
        };
        let title = [sub_name, chat_name]
            .into_iter()
            .flatten()
            .map(|t| t.trim().to_string())
            .find(|t| !t.is_empty())
            .unwrap_or_else(|| prompt.lines().next().unwrap_or_default().to_string());
        sessions.push(SessionMeta {
            provider_id: PROVIDER_ID.into(),
            session_id: id.clone(),
            title: Some(truncate_summary(&title, TITLE_MAX_CHARS)),
            summary: Some(truncate_summary(&prompt, 200)),
            project_dir: cwd.filter(|c| !c.trim().is_empty()),
            created_at: to_ms(created),
            last_active_at: to_ms(updated).or(to_ms(created)),
            source_path: Some(source_path(db, &id)),
            ..Default::default()
        });
    }
    Ok(sessions)
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db, sub_chat_id) = parse_sqlite_source(source).ok_or("无效的千问办公会话来源")?;
    let conn = open(&db).map_err(|e| format!("无法打开千问办公数据库: {e}"))?;
    let exists = conn
        .query_row("SELECT 1 FROM sub_chats WHERE id = ?1", [&sub_chat_id], |_| Ok(()))
        .optional()
        .map_err(|e| format!("读取千问办公会话失败: {e}"))?;
    if exists.is_none() {
        return Err("会话已不存在".into());
    }
    let mut stmt = conn
        .prepare(
            "SELECT id, role, parts, metadata, created_at FROM messages
              WHERE sub_chat_id = ?1 ORDER BY sequence, created_at",
        )
        .map_err(|e| format!("读取千问办公消息失败: {e}"))?;
    let rows = stmt
        .query_map([&sub_chat_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(|e| format!("读取千问办公消息失败: {e}"))?;
    let mut messages = Vec::new();
    for (row_id, role, parts, metadata, created) in rows.flatten() {
        let parts: Value = parts.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
        let metadata: Value = metadata.as_deref().and_then(|m| serde_json::from_str(m).ok()).unwrap_or(Value::Null);
        push_row(&mut messages, &row_id, &role, &parts, &metadata, to_ms(created));
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

/// 一行消息展开成智忆消息：用户行 → 一条用户消息；助手行按分段顺序展开，
/// 每个工具调用之后接一条工具结果消息（和其他 Agent 的轨迹结构一致）
fn push_row(out: &mut Vec<SessionMessage>, row_id: &str, role: &str, parts: &Value, metadata: &Value, ts: Option<i64>) {
    let items = parts.as_array().map(Vec::as_slice).unwrap_or_default();
    match role {
        "user" => {
            let text = user_text_from(items);
            if !text.is_empty() {
                let mut message = SessionMessage::from_blocks("user", ts, vec![SessionBlock::text(text)]);
                message.id = Some(row_id.to_string());
                out.push(message);
            }
        }
        "assistant" => {
            let model = metadata.get("modelId").and_then(Value::as_str).map(str::to_string);
            let mut blocks: Vec<SessionBlock> = Vec::new();
            let flush = |blocks: &mut Vec<SessionBlock>, out: &mut Vec<SessionMessage>| {
                if !blocks.is_empty() {
                    let mut message = SessionMessage::from_blocks("assistant", ts, std::mem::take(blocks));
                    message.id = Some(row_id.to_string());
                    message.meta = model.clone().map(|model| MessageMeta { model: Some(model), ..Default::default() });
                    out.push(message);
                }
            };
            for (index, part) in items.iter().enumerate() {
                let kind = part.get("type").and_then(Value::as_str).unwrap_or_default();
                let pointer = |field: &str| ContentRef::Sqlite {
                    table: "messages".into(),
                    id: row_id.to_string(),
                    column: "parts".into(),
                    pointer: format!("/{index}/{field}"),
                };
                if kind == "text" {
                    let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
                    if !text.trim().is_empty() {
                        blocks.push(SessionBlock::text(text.to_string()));
                    }
                } else if kind == "tool-Thinking" {
                    let text = part.pointer("/input/text").and_then(Value::as_str).unwrap_or_default();
                    if !text.trim().is_empty() {
                        blocks.push(thinking_block(text, None, None, || Some(pointer("input/text"))));
                    }
                } else if let Some(tool) = kind.strip_prefix("tool-") {
                    let name = part.get("toolName").and_then(Value::as_str).unwrap_or(tool);
                    let call_id = part
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{row_id}-{index}"));
                    let input = part.get("input").cloned().unwrap_or(Value::Null);
                    blocks.push(tool_call_block(ToolSource::Generic, call_id.clone(), name, &input, || {
                        Some(pointer("input"))
                    }));
                    let (status, text, field) = tool_outcome(part);
                    if status == ToolStatus::Unknown && text.is_empty() {
                        continue; // 还在流式输入，没有结果
                    }
                    flush(&mut blocks, out);
                    let mut result = SessionMessage::from_blocks(
                        "tool",
                        ts,
                        vec![tool_result_block(call_id, status, &text, || field.map(pointer))],
                    );
                    result.id = Some(format!("{row_id}:{index}"));
                    out.push(result);
                }
                // permission-result 等其他分段：不展示
            }
            flush(&mut blocks, out);
        }
        _ => {}
    }
}

/// 工具结果：状态、文本、在分段里的字段名（取全文用）
fn tool_outcome(part: &Value) -> (ToolStatus, String, Option<&'static str>) {
    let status = match part.get("state").and_then(Value::as_str) {
        Some("output-available") => ToolStatus::Success,
        Some("output-error") => ToolStatus::Error,
        _ => ToolStatus::Unknown,
    };
    for field in ["output", "result", "errorText"] {
        match part.get(field) {
            Some(Value::String(text)) if !text.is_empty() => return (status, text.clone(), Some(field)),
            Some(Value::Null) | None => {}
            Some(value) => return (status, serde_json::to_string_pretty(value).unwrap_or_default(), Some(field)),
        }
    }
    (status, String::new(), None)
}

fn user_text(parts_json: &str) -> String {
    let parts: Value = serde_json::from_str(parts_json).unwrap_or(Value::Null);
    user_text_from(parts.as_array().map(Vec::as_slice).unwrap_or_default())
}

fn user_text_from(items: &[Value]) -> String {
    let text = items
        .iter()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    strip_markers(&text).trim().to_string()
}

/// 去掉 `@[mcp-server:…]`、`@[image:…]`、`@[file:…]` 结构化标记
fn strip_markers(text: &str) -> String {
    const KINDS: [&str; 3] = ["mcp-server:", "image:", "file:"];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("@[") {
        let after = &rest[start + 2..];
        match (KINDS.iter().any(|k| after.starts_with(k)), after.find(']')) {
            (true, Some(end)) => {
                out.push_str(&rest[..start]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..start + 2]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> PathBuf {
        let db = dir.join("agents.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id TEXT PRIMARY KEY, name TEXT, worktree_path TEXT, deleted_at INTEGER);
             CREATE TABLE sub_chats (id TEXT PRIMARY KEY, name TEXT, chat_id TEXT, created_at INTEGER, updated_at INTEGER);
             CREATE TABLE messages (id TEXT PRIMARY KEY, sub_chat_id TEXT, sequence INTEGER, role TEXT, parts TEXT, metadata TEXT, created_at INTEGER);
             INSERT INTO chats VALUES ('c1', '整理桌面', '/work/proj', NULL), ('c2', '已删除', '/x', 1790000000), ('c3', '空', '/y', NULL);
             INSERT INTO sub_chats VALUES ('s1', '', 'c1', 1790060043, 1790060100), ('s2', 'gone', 'c2', 1, 2), ('s3', 'empty', 'c3', 1, 2);",
        )
        .unwrap();
        let rows = [
            ("m1", 0, "user", r#"[{"type":"text","text":"@[mcp-server:fs] 看一下桌面"}]"#, "{}"),
            (
                "m2",
                1,
                "assistant",
                r#"[{"type":"tool-Thinking","toolCallId":"t0","toolName":"Thinking","input":{"text":"先列目录"}},
                    {"type":"text","id":"p1","text":"我来看看。"},
                    {"type":"tool-Bash","toolCallId":"t1","toolName":"Bash","input":{"command":"ls ~/Desktop"},"state":"output-available","output":"a.docx"},
                    {"type":"text","id":"f1","text":"桌面上有 a.docx。"}]"#,
                r#"{"modelId":"pro","finalTextId":"f1"}"#,
            ),
            ("m3", 0, "user", r#"[{"type":"text","text":"x"}]"#, "{}"),
        ];
        for (id, seq, role, parts, meta) in rows {
            let sub = if id == "m3" { "s2" } else { "s1" };
            conn.execute(
                "INSERT INTO messages VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1790060050)",
                rusqlite::params![id, sub, seq, role, parts, meta],
            )
            .unwrap();
        }
        db
    }

    #[test]
    fn scans_live_sessions_with_titles_and_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let db = fixture(temp.path());
        let sessions = scan_db(&db).unwrap();
        assert_eq!(sessions.len(), 1, "已删除和没有用户消息的不列出");
        let s = &sessions[0];
        assert_eq!(s.title.as_deref(), Some("整理桌面"));
        assert_eq!(s.summary.as_deref(), Some("看一下桌面"));
        assert_eq!(s.project_dir.as_deref(), Some("/work/proj"));
        assert_eq!(s.created_at, Some(1_790_060_043_000));
        assert_eq!(parse_sqlite_source(s.source_path.as_deref().unwrap()), Some((db, "s1".to_string())));
    }

    #[test]
    fn expands_parts_into_trajectory() {
        let temp = tempfile::tempdir().unwrap();
        let db = fixture(temp.path());
        let messages = load_messages_sqlite(&source_path(&db, "s1")).unwrap();
        let roles: Vec<_> = messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
        assert!(matches!(&messages[0].blocks[0], SessionBlock::Text { text, .. } if text == "看一下桌面"));
        assert!(matches!(messages[1].blocks[0], SessionBlock::Thinking { .. }));
        assert!(matches!(messages[1].blocks[2], SessionBlock::ToolCall { .. }));
        assert!(matches!(&messages[2].blocks[0], SessionBlock::ToolResult { status: ToolStatus::Success, preview, .. } if preview == "a.docx"));
        assert_eq!(messages[3].meta.as_ref().and_then(|m| m.model.as_deref()), Some("pro"));
    }

    #[test]
    fn windows_paths_keep_drive_colon() {
        assert_eq!(
            parse_sqlite_source(r"sqlite:C:\Users\u\AppData\Roaming\QwenWorkCN\data\agents.db:abc"),
            Some((PathBuf::from(r"C:\Users\u\AppData\Roaming\QwenWorkCN\data\agents.db"), "abc".into()))
        );
    }
}
