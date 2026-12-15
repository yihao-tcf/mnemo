//! Kiro 的会话，两处：
//! - Kiro Crew 看板里的对话：`<kiro>/crew/sessions/*.jsonl`，首行 `_type: metadata`（title、project、created_at），
//!   之后每行 `{role, content, ts}`；`role: error` 是 Crew 自己的报错，不展示。
//! - Kiro CLI 3.0：`<kiro>/sessions/<工作区哈希>/sess_*/messages.jsonl` + `session.json`（title、workspacePaths、
//!   createdAt、lastModifiedAt）。每行 `{id, timestamp, payload: {type, content, ...}}`。
//!   由 Crew 拉起的 CLI 会话（`agentMode` 以 kirocrew 开头）开头塞了几万字的系统提示，内容和看板对话重复，不列出。
//!
//! `KIRO_HOME` 可改 `~/.kiro`。Kiro IDE 的聊天在编辑器的 globalStorage 里，没有接。
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

use super::blocks::{assign_turn_ids, thinking_block, tool_call_block, tool_result_block, ToolSource};
use super::utils::{for_each_jsonl_value, parse_timestamp_to_ms, truncate_summary, FileParseCache, ScanStatus, TITLE_MAX_CHARS};
use crate::session_manager::model::{SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "kiro";

static PARSE_CACHE: LazyLock<FileParseCache> = LazyLock::new(FileParseCache::new);

pub fn session_roots() -> Vec<PathBuf> {
    let dir = crate::agent_dirs::data_dir("kiro");
    vec![dir.join("sessions"), dir.join("crew").join("sessions")]
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let dir = crate::agent_dirs::data_dir("kiro");
    let mut files = Vec::new();
    let crew = dir.join("crew").join("sessions");
    if crew.is_dir() {
        for entry in status.entries(&crew) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
    }
    let cli = dir.join("sessions");
    if cli.is_dir() {
        for workspace in status.entries(&cli) {
            if !workspace.path().is_dir() {
                continue;
            }
            for session in status.entries(&workspace.path()) {
                let file = session.path().join("messages.jsonl");
                if file.is_file() {
                    files.push(file);
                }
            }
        }
    }
    PARSE_CACHE.scan_with_status(files, parse_session, status)
}

fn is_crew_file(path: &Path) -> bool {
    path.parent().and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n == "crew")
}

fn parse_session(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    if is_crew_file(path) {
        parse_crew(path)
    } else {
        parse_cli(path)
    }
}

fn parse_crew(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    let mut meta = Value::Null;
    let mut first = None;
    let mut first_ts = None;
    let mut last_ts = None;
    for_each_jsonl_value(path, |_, record| {
        if record.get("_type").and_then(Value::as_str) == Some("metadata") {
            meta = record;
            return Ok(());
        }
        let ts = record.get("ts").and_then(parse_timestamp_to_ms);
        if matches!(record.get("role").and_then(Value::as_str), Some("user" | "assistant")) {
            first_ts = first_ts.or(ts);
            last_ts = ts.or(last_ts);
        }
        if first.is_none() && record.get("role").and_then(Value::as_str) == Some("user") {
            first = record.get("content").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        }
        Ok(())
    })
    .map_err(std::io::Error::other)?;
    let Some(first) = first else { return Ok(None) };
    let project = meta.get("project").and_then(Value::as_str).map(str::to_string);
    let title = meta
        .get("title")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| first.clone());
    let Some(session_id) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
        return Ok(None);
    };
    Ok(Some(SessionMeta {
        provider_id: PROVIDER_ID.into(),
        session_id,
        title: Some(truncate_summary(&title, TITLE_MAX_CHARS)),
        summary: Some(truncate_summary(&first, 200)),
        project_dir: project,
        created_at: meta.get("created_at").and_then(parse_timestamp_to_ms).or(first_ts),
        last_active_at: last_ts.or(first_ts),
        source_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// CLI 会话的用户原话：去掉 Crew 注入的 `[AGENT SYSTEM PROMPT] … [END AGENT SYSTEM PROMPT]`
fn user_text(content: &str) -> String {
    const END: &str = "[END AGENT SYSTEM PROMPT]";
    let text = if content.trim_start().starts_with("[AGENT SYSTEM PROMPT]") {
        content.rfind(END).map(|i| &content[i + END.len()..]).unwrap_or_default()
    } else {
        content
    };
    text.trim().to_string()
}

fn parse_cli(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    let Some(dir) = path.parent() else { return Ok(None) };
    let session = read_json(&dir.join("session.json")).unwrap_or(Value::Null);
    if session.get("agentMode").and_then(Value::as_str).is_some_and(|m| m.starts_with("kirocrew")) {
        return Ok(None);
    }
    let mut first = None;
    let mut first_ts = None;
    let mut last_ts = None;
    for_each_jsonl_value(path, |_, record| {
        let ts = record.get("timestamp").and_then(parse_timestamp_to_ms);
        first_ts = first_ts.or(ts);
        last_ts = ts.or(last_ts);
        if first.is_none() && record.pointer("/payload/type").and_then(Value::as_str) == Some("user") {
            first = record.pointer("/payload/content").and_then(Value::as_str).map(user_text).filter(|t| !t.is_empty());
        }
        Ok(())
    })
    .map_err(std::io::Error::other)?;
    let Some(first) = first else { return Ok(None) };
    let Some(id) = session
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return Ok(None);
    };
    let project = session.pointer("/workspacePaths/0").and_then(Value::as_str).map(str::to_string);
    let title = session
        .get("title")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty() && !t.starts_with('['))
        .map(str::to_string)
        .unwrap_or_else(|| first.clone());
    Ok(Some(SessionMeta {
        provider_id: PROVIDER_ID.into(),
        resume_command: id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .then(|| format!("kiro-cli chat --resume-id {id}")),
        session_id: id,
        title: Some(truncate_summary(&title, TITLE_MAX_CHARS)),
        summary: Some(truncate_summary(&first, 200)),
        project_dir: project,
        created_at: session.get("createdAt").and_then(parse_timestamp_to_ms).or(first_ts),
        last_active_at: session.get("lastModifiedAt").and_then(parse_timestamp_to_ms).max(last_ts),
        source_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }))
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut messages = Vec::new();
    let mut line = 0usize;
    let crew = is_crew_file(path);
    for_each_jsonl_value(path, |span, record| {
        line += 1;
        let id = Some(format!("l{line}"));
        if crew {
            let ts = record.get("ts").and_then(parse_timestamp_to_ms);
            let role = record.get("role").and_then(Value::as_str).unwrap_or_default();
            let text = record.get("content").and_then(Value::as_str).unwrap_or_default().trim();
            if matches!(role, "user" | "assistant") && !text.is_empty() {
                let mut message = SessionMessage::from_blocks(role, ts, vec![SessionBlock::text(text.to_string())]);
                message.id = id;
                messages.push(message);
            }
            return Ok(());
        }
        let ts = record.get("timestamp").and_then(parse_timestamp_to_ms);
        let Some(payload) = record.get("payload") else { return Ok(()) };
        let kind = payload.get("type").and_then(Value::as_str).unwrap_or_default();
        let content = payload.get("content");
        let mut push = |role: &str, block: SessionBlock| {
            let mut message = SessionMessage::from_blocks(role, ts, vec![block]);
            message.id = id.clone();
            messages.push(message);
        };
        match kind {
            "user" => {
                let text = content.and_then(Value::as_str).map(user_text).unwrap_or_default();
                if !text.is_empty() {
                    push("user", SessionBlock::text(text));
                }
            }
            "assistant" => {
                let text = content.and_then(Value::as_str).unwrap_or_default();
                if text.trim().is_empty() || text.trim() == "..." {
                    return Ok(());
                }
                if payload.get("operationType").and_then(Value::as_str) == Some("Reasoning") {
                    push("assistant", thinking_block(text, None, None, || Some(span.content_ref("/payload/content"))));
                } else {
                    push("assistant", SessionBlock::text(text.to_string()));
                }
            }
            // 工具调用 / 结果：字段名在不同版本里不统一，按常见的几种取
            k if k.contains("tool") => {
                let call_id = ["toolUseId", "toolCallId", "id", "callId"]
                    .iter()
                    .find_map(|key| payload.get(*key).and_then(Value::as_str))
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("l{line}"));
                let input = payload.get("input").or_else(|| payload.get("args")).or_else(|| payload.get("arguments"));
                let result = payload.get("result").or_else(|| payload.get("output")).or(content);
                if k.contains("result") || (input.is_none() && result.is_some()) {
                    let text = match result {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
                        None => String::new(),
                    };
                    let status = match payload.get("status").and_then(Value::as_str) {
                        Some("success") | Some("ok") => ToolStatus::Success,
                        Some("error") | Some("failed") => ToolStatus::Error,
                        _ => ToolStatus::Unknown,
                    };
                    push("tool", tool_result_block(call_id, status, &text, || None));
                } else {
                    let name = payload.get("name").or_else(|| payload.get("toolName")).and_then(Value::as_str).unwrap_or("tool");
                    let input = input.cloned().unwrap_or(Value::Null);
                    push("assistant", tool_call_block(ToolSource::Generic, call_id, name, &input, || None));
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
    fn crew_chats_and_cli_sessions_are_read() {
        let temp = tempfile::tempdir().unwrap();
        let crew = temp.path().join("crew").join("sessions");
        std::fs::create_dir_all(&crew).unwrap();
        let chat = crew.join("dashboard_chat-1.jsonl");
        std::fs::write(
            &chat,
            concat!(
                r#"{"_type":"metadata","created_at":"2026-11-06T12:41:17+08:00","title":"问候","project":"/work/crew"}"#, "\n",
                r#"{"role":"user","content":"你好","ts":"2026-11-06T05:21:27Z"}"#, "\n",
                r#"{"role":"error","content":"session expired"}"#, "\n",
                r#"{"role":"assistant","content":"你好！","ts":"2026-11-06T05:21:30Z"}"#, "\n",
            ),
        )
        .unwrap();
        let meta = parse_session(&chat).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("问候"));
        assert_eq!(meta.project_dir.as_deref(), Some("/work/crew"));
        assert_eq!(load_messages(&chat).unwrap().len(), 2);

        let sess = temp.path().join("sessions").join("abcd").join("sess_1");
        std::fs::create_dir_all(&sess).unwrap();
        std::fs::write(sess.join("session.json"), r#"{"id":"sess_1","title":"","workspacePaths":["/work/p"],"agentMode":"vibe"}"#).unwrap();
        let file = sess.join("messages.jsonl");
        std::fs::write(
            &file,
            concat!(
                r#"{"id":"1","timestamp":"2026-11-06T04:42:25Z","payload":{"type":"user","content":"改一下 README"}}"#, "\n",
                r#"{"id":"2","timestamp":"2026-11-06T04:42:26Z","payload":{"type":"assistant","content":"...","operationType":"Reasoning"}}"#, "\n",
                r#"{"id":"3","timestamp":"2026-11-06T04:42:27Z","payload":{"type":"assistant","content":"好的","operationType":"Say"}}"#, "\n",
            ),
        )
        .unwrap();
        let meta = parse_session(&file).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("改一下 README"));
        assert_eq!(meta.resume_command.as_deref(), Some("kiro-cli chat --resume-id sess_1"));
        assert_eq!(load_messages(&file).unwrap().len(), 2);

        std::fs::write(sess.join("session.json"), r#"{"id":"sess_1","agentMode":"kirocrew-mate"}"#).unwrap();
        assert!(parse_session(&file).unwrap().is_none());
    }
}
