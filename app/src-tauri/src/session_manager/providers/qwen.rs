//! Qwen Code 的会话：`<qwen>/projects/<编码后的工作目录>/chats/<会话 id>.jsonl`
//! （1.0 预览版没有 `chats/` 这一层，直接放在项目目录下）。`QWEN_HOME` 可改 `~/.qwen`。
//!
//! 每行一条记录：`uuid`、`parentUuid`、`sessionId`、`timestamp`、`cwd`、`type`
//! （user / assistant / tool_result / system），正文在 `message`（Gemini 的 `Content.parts`：
//! `text`、带 `thought: true` 的思考、`functionCall`、`functionResponse`）。
//! - 带 `subtype` 的 user 记录（通知、斜杠命令、子 Agent 消息等）不是用户原话，不展示；
//! - `isSidechain` 是子 Agent 的内部消息，不进主会话；
//! - 标题：`<id>.title.json` 的 `displayName` → `system/custom_title` → 第一条用户消息。
//!
//! 旧版沿用 Gemini CLI 的 `tmp/<哈希>/chats/session-*.json`，不读。分支（rewind）按文件顺序全取。
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

use super::blocks::{assign_turn_ids, thinking_block, tool_call_block, tool_result_block, ToolSource};
use super::utils::{
    for_each_jsonl_value, parse_timestamp_to_ms, path_basename, read_head_tail_lines, truncate_summary, FileParseCache,
    ScanStatus, TITLE_MAX_CHARS,
};
use crate::session_manager::model::{MessageMeta, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "qwen";

static PARSE_CACHE: LazyLock<FileParseCache> = LazyLock::new(FileParseCache::new);

pub fn session_roots() -> Vec<PathBuf> {
    vec![crate::agent_dirs::data_dir("qwen").join("projects")]
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut files = Vec::new();
    for root in session_roots() {
        if !root.is_dir() {
            continue;
        }
        for project in status.entries(&root) {
            let project = project.path();
            if !status.is_dir(&project) {
                continue;
            }
            for dir in [project.join("chats"), project.clone()] {
                if !dir.is_dir() {
                    continue;
                }
                for entry in status.entries(&dir) {
                    let path = entry.path();
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                    // 旁边的 .ledger.jsonl 等不是会话
                    if name.ends_with(".jsonl") && name.matches('.').count() == 1 {
                        files.push(path);
                    }
                }
            }
        }
    }
    PARSE_CACHE.scan_with_status(files, parse_session, status)
}

/// 真正的用户原话：没有 subtype（或是对话中途插入的用户消息），也不是子 Agent 的
fn is_user_prompt(record: &Value) -> bool {
    record.get("type").and_then(Value::as_str) == Some("user")
        && matches!(record.get("subtype").and_then(Value::as_str), None | Some("mid_turn_user_message"))
        && record.get("isSidechain").and_then(Value::as_bool) != Some(true)
}

fn parts(record: &Value) -> &[Value] {
    record.pointer("/message/parts").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// 非思考的文本段拼起来
fn plain_text(record: &Value) -> String {
    parts(record)
        .iter()
        .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn parse_session(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    let (head, tail) = read_head_tail_lines(path, 60, 60)?;
    let records = || head.iter().chain(tail.iter()).filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let mut session_id = None;
    let mut cwd = None;
    let mut created_at = None;
    let mut first_prompt = None;
    let mut custom_title = None;
    let mut has_conversation = false;
    for record in records() {
        session_id = session_id.or_else(|| record.get("sessionId").and_then(Value::as_str).map(str::to_string));
        cwd = cwd.or_else(|| record.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string));
        created_at = created_at.or_else(|| record.get("timestamp").and_then(parse_timestamp_to_ms));
        if record.get("subtype").and_then(Value::as_str) == Some("custom_title") {
            if let Some(title) = record.pointer("/systemPayload/customTitle").and_then(Value::as_str) {
                custom_title = Some(title.to_string()); // 后写的覆盖先写的
            }
        }
        if is_user_prompt(&record) {
            has_conversation = true;
            if first_prompt.is_none() {
                first_prompt = Some(plain_text(&record)).filter(|t| !t.is_empty());
            }
        }
    }
    if !has_conversation {
        return Ok(None);
    }
    let last_active_at = tail
        .iter()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok()?.get("timestamp").and_then(parse_timestamp_to_ms));
    let Some(session_id) = session_id.or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_string)) else {
        return Ok(None);
    };
    let sidecar = path.with_file_name(format!("{session_id}.title.json"));
    let sidecar_title = std::fs::read(&sidecar)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.get("displayName").and_then(Value::as_str).map(str::to_string))
        .filter(|t| !t.trim().is_empty());
    let title = sidecar_title
        .or(custom_title)
        .or_else(|| first_prompt.clone())
        .or_else(|| cwd.as_deref().and_then(path_basename))
        .map(|t| truncate_summary(&t, TITLE_MAX_CHARS));
    Ok(Some(SessionMeta {
        provider_id: PROVIDER_ID.into(),
        resume_command: session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
            .then(|| format!("qwen --resume {session_id}")),
        session_id,
        title,
        summary: first_prompt.map(|t| truncate_summary(&t, 200)),
        project_dir: cwd,
        created_at,
        last_active_at: last_active_at.or(created_at),
        source_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }))
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut messages = Vec::new();
    for_each_jsonl_value(path, |span, record| {
        if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        let ts = record.get("timestamp").and_then(parse_timestamp_to_ms);
        let id = record.get("uuid").and_then(Value::as_str).map(str::to_string);
        match record.get("type").and_then(Value::as_str) {
            Some("user") if is_user_prompt(&record) => {
                let text = plain_text(&record);
                if !text.is_empty() {
                    let mut message = SessionMessage::from_blocks("user", ts, vec![SessionBlock::text(text)]);
                    message.id = id;
                    messages.push(message);
                }
            }
            Some("assistant") => {
                let mut blocks = Vec::new();
                for (index, part) in parts(&record).iter().enumerate() {
                    let pointer = |field: &str| span.content_ref(format!("/message/parts/{index}/{field}"));
                    if let Some(call) = part.get("functionCall") {
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let call_id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("{}-{index}", id.as_deref().unwrap_or("call")));
                        let args = call.get("args").cloned().unwrap_or(Value::Null);
                        blocks.push(tool_call_block(ToolSource::Gemini, call_id, name, &args, || {
                            Some(pointer("functionCall/args"))
                        }));
                    } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                        if text.trim().is_empty() {
                            continue;
                        }
                        if part.get("thought").and_then(Value::as_bool) == Some(true) {
                            blocks.push(thinking_block(text, None, None, || Some(pointer("text"))));
                        } else {
                            blocks.push(SessionBlock::text(text.to_string()));
                        }
                    }
                }
                if !blocks.is_empty() {
                    let mut message = SessionMessage::from_blocks("assistant", ts, blocks);
                    message.id = id;
                    message.meta = record
                        .get("model")
                        .and_then(Value::as_str)
                        .map(|model| MessageMeta { model: Some(model.to_string()), ..Default::default() });
                    messages.push(message);
                }
            }
            Some("tool_result") => {
                let result = record.get("toolCallResult");
                let response = parts(&record).iter().find_map(|p| p.get("functionResponse"));
                let call_id = result
                    .and_then(|r| r.get("callId"))
                    .or_else(|| response.and_then(|r| r.get("id")))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_default();
                let status = match result.and_then(|r| r.get("status")).and_then(Value::as_str) {
                    Some("success") => ToolStatus::Success,
                    Some("error") | Some("cancelled") => ToolStatus::Error,
                    _ if result.and_then(|r| r.get("error")).is_some_and(|e| !e.is_null()) => ToolStatus::Error,
                    _ => ToolStatus::Unknown,
                };
                let (text, pointer) = match result.and_then(|r| r.get("resultDisplay")) {
                    Some(Value::String(text)) if !text.is_empty() => (text.clone(), "/toolCallResult/resultDisplay".to_string()),
                    _ => {
                        let output = response.and_then(|r| r.get("response")).cloned().unwrap_or(Value::Null);
                        let index = parts(&record).iter().position(|p| p.get("functionResponse").is_some()).unwrap_or(0);
                        match output.get("output") {
                            Some(Value::String(s)) => (s.clone(), format!("/message/parts/{index}/functionResponse/response/output")),
                            _ if output.is_null() => (String::new(), format!("/message/parts/{index}/functionResponse/response")),
                            _ => (serde_json::to_string_pretty(&output).unwrap_or_default(), format!("/message/parts/{index}/functionResponse/response")),
                        }
                    }
                };
                if call_id.is_empty() && text.is_empty() {
                    return Ok(());
                }
                let mut message = SessionMessage::from_blocks(
                    "tool",
                    ts,
                    vec![tool_result_block(call_id, status, &text, || Some(span.content_ref(pointer)))],
                );
                message.id = id;
                messages.push(message);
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
    fn qwen_records_become_messages() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("projects").join("-work-proj").join("chats");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s-1.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"uuid":"u1","parentUuid":null,"sessionId":"s-1","timestamp":"2026-12-07T01:00:00Z","type":"user","cwd":"/work/proj","message":{"role":"user","parts":[{"text":"列出文件"}]}}"#, "\n",
                r#"{"uuid":"u0","sessionId":"s-1","timestamp":"2026-12-07T01:00:00Z","type":"user","subtype":"slash_command","cwd":"/work/proj","message":{"role":"user","parts":[{"text":"/help"}]}}"#, "\n",
                r#"{"uuid":"a1","parentUuid":"u1","sessionId":"s-1","timestamp":"2026-12-07T01:00:01Z","type":"assistant","model":"qwen3-coder","cwd":"/work/proj","message":{"role":"model","parts":[{"text":"想一下","thought":true},{"text":"好的"},{"functionCall":{"id":"c1","name":"list_directory","args":{"path":"/work/proj"}}}]}}"#, "\n",
                r#"{"uuid":"t1","parentUuid":"a1","sessionId":"s-1","timestamp":"2026-12-07T01:00:02Z","type":"tool_result","cwd":"/work/proj","message":{"role":"user","parts":[{"functionResponse":{"id":"c1","name":"list_directory","response":{"output":"a.txt"}}}]},"toolCallResult":{"callId":"c1","status":"success","resultDisplay":"a.txt"}}"#, "\n",
                r#"{"uuid":"x1","sessionId":"s-1","timestamp":"2026-12-07T01:00:03Z","type":"system","subtype":"custom_title","cwd":"/work/proj","systemPayload":{"customTitle":"看文件"}}"#, "\n",
            ),
        )
        .unwrap();
        let meta = parse_session(&path).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("看文件"));
        assert_eq!(meta.summary.as_deref(), Some("列出文件"));
        assert_eq!(meta.project_dir.as_deref(), Some("/work/proj"));
        let messages = load_messages(&path).unwrap();
        let roles: Vec<_> = messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool"]);
        assert_eq!(messages[1].blocks.len(), 3);
    }
}
