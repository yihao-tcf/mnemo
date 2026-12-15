//! Cursor（编辑器的 Agent 和 cursor-agent CLI）的会话转写：
//! `~/.cursor/projects/<编码后的工作目录>/agent-transcripts/<id>/<id>.jsonl`（旧版是 `agent-transcripts/<id>.jsonl`）。
//!
//! 每行 `{role, message: {content: [...]}}`，内容块和 Claude 相同（`text`、`tool_use`）；
//! 另有 `{type: "turn_ended", status}` 之类的状态行，跳过。转写里没有工具结果，也没有时间戳：
//! 用户消息开头的 `<timestamp>…</timestamp>` 是唯一的时间来源，正文在 `<user_query>` 里。
//! 思考被 Cursor 替换成了 `[REDACTED]`，去掉。
//!
//! 编辑器聊天面板的记录在 `state.vscdb`（见 [`super::cursor_editor`]），有工具结果和时间；
//! 同一个对话两边都有时用那边的，这里的转写只补那边没有的对话。
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

use super::blocks::{assign_turn_ids, tool_call_block, ToolSource};
use super::utils::{for_each_jsonl_value, path_basename, truncate_summary, FileParseCache, ScanStatus, TITLE_MAX_CHARS};
use crate::session_manager::model::SessionBlock;
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "cursor";

static PARSE_CACHE: LazyLock<FileParseCache> = LazyLock::new(FileParseCache::new);

pub fn session_roots() -> Vec<PathBuf> {
    vec![crate::agent_dirs::data_dir("cursor").join("projects")]
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut sessions = super::cursor_editor::scan_sessions_with_status(status);
    let known: std::collections::HashSet<String> = sessions.iter().map(|s| s.session_id.clone()).collect();
    sessions.extend(scan_transcripts(status).into_iter().filter(|s| !known.contains(&s.session_id)));
    sessions
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    super::cursor_editor::load_messages_sqlite(source)
}

fn scan_transcripts(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut files = Vec::new();
    for root in session_roots() {
        if !root.is_dir() {
            continue;
        }
        for project in status.entries(&root) {
            let transcripts = project.path().join("agent-transcripts");
            if !transcripts.is_dir() {
                continue;
            }
            for entry in status.entries(&transcripts) {
                let path = entry.path();
                if path.is_dir() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let file = path.join(format!("{name}.jsonl"));
                    if file.is_file() {
                        files.push(file);
                    }
                } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    files.push(path);
                }
            }
        }
    }
    PARSE_CACHE.scan_with_status(files, parse_session, status)
}

/// 会话所属的项目目录名（`projects/<这一段>/agent-transcripts/...`）
fn project_slug(path: &Path) -> Option<String> {
    path.ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "agent-transcripts"))?
        .parent()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// 从用户消息里取出时间（毫秒）和正文
fn split_user_text(raw: &str) -> (Option<i64>, String) {
    let ts = between(raw, "<timestamp>", "</timestamp>").and_then(parse_cursor_time);
    let body = between(raw, "<user_query>", "</user_query>").map(str::to_string).unwrap_or_else(|| {
        match (raw.find("<timestamp>"), raw.find("</timestamp>")) {
            (Some(start), Some(end)) if end > start => format!("{}{}", &raw[..start], &raw[end + "</timestamp>".len()..]),
            _ => raw.to_string(),
        }
    });
    (ts, body.trim().to_string())
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

/// `Thursday, Oct 29, 2026, 3:19 PM (UTC+8)` / `(UTC+5:30)` → 毫秒
fn parse_cursor_time(text: &str) -> Option<i64> {
    let text = text.trim();
    let (main, zone) = match text.rfind(" (UTC") {
        Some(i) => (&text[..i], text[i + 5..].trim_end_matches(')')),
        None => (text, ""),
    };
    let naive = chrono::NaiveDateTime::parse_from_str(main, "%A, %b %d, %Y, %I:%M %p").ok()?;
    let offset_secs: i32 = if zone.is_empty() {
        0
    } else {
        let mut parts = zone.split(':');
        let hours: i32 = parts.next()?.parse().ok()?;
        let mins: i32 = match parts.next() {
            Some(m) if !m.is_empty() => m.parse().ok()?,
            _ => 0,
        };
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        hours * 3600 + sign * mins.abs() * 60
    };
    let offset = chrono::FixedOffset::east_opt(offset_secs)?;
    Some(naive.and_local_timezone(offset).single()?.timestamp_millis())
}

fn content_items(record: &Value) -> &[Value] {
    record.pointer("/message/content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn joined_text(record: &Value) -> String {
    content_items(record)
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn without_redacted(text: &str) -> String {
    text.lines().filter(|l| l.trim() != "[REDACTED]").collect::<Vec<_>>().join("\n").trim().to_string()
}

fn parse_session(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    let mut first = None;
    let mut first_ts = None;
    let mut last_ts = None;
    for_each_jsonl_value(path, |_, record| {
        if record.get("role").and_then(Value::as_str) == Some("user") {
            let (ts, body) = split_user_text(&joined_text(&record));
            if first.is_none() && !body.is_empty() {
                first = Some(body);
            }
            first_ts = first_ts.or(ts);
            last_ts = ts.or(last_ts);
        }
        Ok(())
    })
    .map_err(std::io::Error::other)?;
    let Some(first) = first else { return Ok(None) };
    let modified = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let project_dir = project_slug(path).and_then(|slug| crate::agent_memory::decode_dashed_path(&slug));
    let Some(session_id) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
        return Ok(None);
    };
    let title = truncate_summary(&first, TITLE_MAX_CHARS);
    Ok(Some(SessionMeta {
        provider_id: PROVIDER_ID.into(),
        session_id,
        title: if title.is_empty() { project_dir.as_deref().and_then(path_basename) } else { Some(title) },
        summary: Some(truncate_summary(&first, 200)),
        project_dir,
        created_at: first_ts.or(modified),
        last_active_at: modified.max(last_ts),
        source_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }))
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut messages = Vec::new();
    let mut line = 0usize;
    for_each_jsonl_value(path, |span, record| {
        line += 1;
        match record.get("role").and_then(Value::as_str) {
            Some("user") => {
                let (ts, body) = split_user_text(&joined_text(&record));
                if !body.is_empty() {
                    let mut message = SessionMessage::from_blocks("user", ts, vec![SessionBlock::text(body)]);
                    message.id = Some(format!("l{line}"));
                    messages.push(message);
                }
            }
            Some("assistant") => {
                let mut blocks = Vec::new();
                for (index, item) in content_items(&record).iter().enumerate() {
                    match item.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let text = without_redacted(item.get("text").and_then(Value::as_str).unwrap_or_default());
                            if !text.is_empty() {
                                blocks.push(SessionBlock::text(text));
                            }
                        }
                        Some("tool_use") => {
                            let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let id = item
                                .get("id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("l{line}-{index}"));
                            let input = item.get("input").cloned().unwrap_or(Value::Null);
                            blocks.push(tool_call_block(ToolSource::Claude, id, name, &input, || {
                                Some(span.content_ref(format!("/message/content/{index}/input")))
                            }));
                        }
                        _ => {}
                    }
                }
                if !blocks.is_empty() {
                    let mut message = SessionMessage::from_blocks("assistant", None, blocks);
                    message.id = Some(format!("l{line}"));
                    messages.push(message);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    assign_turn_ids(&mut messages);
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_transcripts_parse_queries_and_tools() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("projects").join("empty-window").join("agent-transcripts").join("abc");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("abc.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Thursday, Oct 29, 2026, 3:19 PM (UTC+8)</timestamp>\n<user_query>\n查一下 SQL\n</user_query>"}]}}"#, "\n",
                r#"{"role":"assistant","message":{"content":[{"type":"text","text":"好的\n\n[REDACTED]"},{"type":"tool_use","name":"Grep","input":{"pattern":"audit"}}]}}"#, "\n",
                r#"{"type":"turn_ended","status":"success"}"#, "\n",
            ),
        )
        .unwrap();
        let meta = parse_session(&path).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("查一下 SQL"));
        assert_eq!(meta.created_at, Some(1793258340000));
        let messages = load_messages(&path).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].blocks.len(), 2);
        assert!(matches!(&messages[1].blocks[0], SessionBlock::Text { text, .. } if text == "好的"));
    }
}
