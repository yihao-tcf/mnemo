//! Kimi Code 的会话（移植自 cc-switch）：`<家目录>/sessions/<工作区>/<会话>/agents/main/wire.jsonl`，
//! 元数据在同目录的 `state.json`。家目录有两个：Kimi Code CLI（`~/.kimi-code`）和
//! Kimi 桌面版内置的那一份（`<应用数据>/kimi-desktop/daimon-share/daimon/runtime/kimi-code/home`）。
use super::{blocks, utils};
use crate::kimi_session::RequestIndex;
use crate::session_manager::model::{ContentRef, MessageMeta, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn homes() -> Vec<PathBuf> {
    vec![crate::agent_dirs::data_dir("kimi"), crate::agent_dirs::kimi_desktop_home()]
}

pub(crate) fn session_roots() -> Vec<PathBuf> {
    homes().into_iter().map(|home| home.join("sessions")).collect()
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    let mut sessions: Vec<SessionMeta> = homes().iter().flat_map(|home| scan(home)).collect();
    // 两个家目录指向同一处时（设置里把目录改成了桌面版的）不重复列出
    let mut seen = std::collections::HashSet::new();
    sessions.retain(|s| seen.insert(s.source_path.clone()));
    sessions
}

/// Kimi 桌面版在 `daimon/agents/*/sessions/hosted-logical/conversations.sqlite` 里记了每个会话的
/// 标题和第一句用户原话（wire.jsonl 开头全是注入的系统提示）：kernel_session_id → (标题, 第一句)
fn desktop_titles(home: &Path) -> std::collections::HashMap<String, (String, Option<String>)> {
    let mut map = std::collections::HashMap::new();
    let Some(daimon) = home.parent().and_then(Path::parent).and_then(Path::parent) else {
        return map;
    };
    let Ok(agents) = fs::read_dir(daimon.join("agents")) else {
        return map;
    };
    for agent in agents.flatten() {
        let db = agent.path().join("sessions/hosted-logical/conversations.sqlite");
        if !db.is_file() {
            continue;
        }
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            continue;
        };
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        let Ok(mut stmt) = conn.prepare(
            "SELECT kernel_session_id, title, first_user_text FROM conversations WHERE kernel_session_id IS NOT NULL",
        ) else {
            continue;
        };
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?))
        });
        if let Ok(rows) = rows {
            for (id, title, first) in rows.flatten() {
                map.insert(id, (title.unwrap_or_default(), first.map(|t| clean_user_text(&t)).filter(|t| !t.is_empty())));
            }
        }
    }
    map
}

fn scan(home: &Path) -> Vec<SessionMeta> {
    let mut sessions = Vec::new();
    let desktop = desktop_titles(home);
    let Ok(workspaces) = fs::read_dir(home.join("sessions")) else {
        return sessions;
    };
    for workspace in workspaces.flatten() {
        let Ok(entries) = fs::read_dir(workspace.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let state = [dir.join("state.json"), dir.join("session-meta/state.json")]
                .into_iter()
                .find_map(|path| {
                    fs::read(path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                });
            let Some(state) = state else {
                continue;
            };
            if state.get("archived").and_then(Value::as_bool) == Some(true)
                || state
                    .pointer("/custom/session_kind")
                    .and_then(Value::as_str)
                    == Some("child")
                // 桌面版给对话起标题用的内部会话
                || state.pointer("/custom/sessionKind").and_then(Value::as_str)
                    == Some("conversation-title")
            {
                continue;
            }
            let wire = dir.join("agents/main/wire.jsonl");
            if !wire.is_file() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let command = resume_command(home, &id);
            sessions.push(SessionMeta {
                provider_id: "kimi".into(),
                session_id: id.clone(),
                title: state
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let (title, first) = desktop.get(&id)?;
                        (!title.trim().is_empty() && title != "New conversation")
                            .then(|| title.clone())
                            .or_else(|| first.as_deref().map(|t| utils::truncate_summary(t, utils::TITLE_MAX_CHARS)))
                    }),
                summary: state
                    .get("lastPrompt")
                    .and_then(Value::as_str)
                    .or_else(|| desktop.get(&id).and_then(|(_, first)| first.as_deref()))
                    .map(|text| text.chars().take(200).collect()),
                project_dir: state
                    .get("cwd")
                    .or_else(|| state.get("workDir"))
                    .or_else(|| state.pointer("/custom/cwd"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                created_at: state
                    .get("createdAt")
                    .and_then(utils::parse_timestamp_to_ms),
                last_active_at: state
                    .get("updatedAt")
                    .and_then(utils::parse_timestamp_to_ms),
                source_path: Some(wire.to_string_lossy().into_owned()),
                resume_command: command,
                ..Default::default()
            });
        }
    }
    sessions
}

fn resume_command(home: &Path, id: &str) -> Option<String> {
    if !is_valid_session_id(id) {
        return None;
    }
    #[cfg(windows)]
    let command = format!(
        "$env:KIMI_CODE_HOME = '{}'; kimi --session {id}",
        home.to_string_lossy().replace('\'', "''")
    );
    #[cfg(not(windows))]
    let command = format!(
        "env KIMI_CODE_HOME={} kimi --session {id}",
        crate::session_manager::terminal::shell_escape(&home.to_string_lossy())
    );
    Some(command)
}

/// Kimi 桌面版在用户原话前后注入的 `<system>…</system>`、`<system-reminder>…</system-reminder>`
/// 和 `<meta awareness=… />` 去掉；只剩注入内容的消息整条不展示
pub(crate) fn clean_user_text(text: &str) -> String {
    let mut out = text.to_string();
    for tag in ["system", "system-reminder"] {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some(start) = out.find(&open) {
            match out[start..].find(&close) {
                Some(end) => out.replace_range(start..start + end + close.len(), ""),
                None => break,
            }
        }
    }
    while let Some(start) = out.find("<meta ") {
        match out[start..].find("/>") {
            Some(end) => out.replace_range(start..start + end + 2, ""),
            None => break,
        }
    }
    out.trim().to_string()
}

/// Resolve branch switches before projecting messages, so undone/forked turns stay hidden.
struct BranchSegment {
    start: usize,
    end: usize,
    base: Option<(String, usize)>,
}

fn active_records(records: &[(utils::JsonlSpan, Value)]) -> Result<Vec<usize>, String> {
    let switches: Vec<_> = records
        .iter()
        .enumerate()
        .filter(|(_, (_, record))| record["type"] == "agent.switched")
        .collect();
    let mut active = Vec::new();
    let mut segments = std::collections::HashMap::new();
    let mut branch = "main".to_string();
    let mut start = 0;
    let mut base = None;
    for (index, (_, record)) in switches {
        segments.insert(
            branch,
            BranchSegment {
                start,
                end: index,
                base,
            },
        );
        branch = record
            .get("branch")
            .and_then(Value::as_str)
            .ok_or("Invalid Kimi branch")?
            .into();
        base = Some((
            record
                .pointer("/base/branch")
                .and_then(Value::as_str)
                .ok_or("Invalid Kimi branch base")?
                .into(),
            record
                .pointer("/base/line")
                .and_then(Value::as_u64)
                .ok_or("Invalid Kimi branch line")? as usize,
        ));
        start = index + 1;
    }
    segments.insert(
        branch.clone(),
        BranchSegment {
            start,
            end: records.len(),
            base,
        },
    );
    let mut chain = Vec::new();
    let mut limit = records.len();
    let mut visited = std::collections::HashSet::new();
    loop {
        if !visited.insert(branch.clone()) {
            return Err("Kimi branch chain contains a cycle".into());
        }
        let segment = segments.get(&branch).ok_or("Unknown Kimi branch")?;
        chain.push((segment.start, segment.end.min(limit)));
        if let Some((parent, line)) = &segment.base {
            branch = parent.clone();
            limit = *line;
        } else {
            break;
        }
    }
    for (start, end) in chain.into_iter().rev() {
        active.extend(start..end);
    }
    Ok(active)
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut records = Vec::new();
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut lines = utils::LineSpans::new(std::io::BufReader::new(file));
    while let Some(line) = lines.next_line().map_err(|error| error.to_string())? {
        // Keep physical line positions for agent.switched base.line, including malformed tails.
        records.push((
            line.span,
            serde_json::from_slice::<Value>(line.bytes).unwrap_or(Value::Null),
        ));
    }
    let active = active_records(&records)?;
    let mut requests = RequestIndex::default();
    for index in &active {
        requests.observe(&records[*index].1);
    }
    // Newer files include the committed human projection. Prefer it to the old context stream.
    let has_human = active.iter().any(|index| {
        matches!(
            records[*index].1["type"].as_str(),
            Some("agent.message.appended" | "human.agent.message.appended")
        )
    });
    let mut messages = Vec::new();
    for index in active {
        let (span, record) = &records[index];
        let kind = record["type"].as_str().unwrap_or_default();
        let (entry, pointer) = if has_human
            && matches!(
                kind,
                "agent.message.appended" | "human.agent.message.appended"
            ) {
            (&record["message"], "/message/message")
        } else if !has_human && kind == "context.append_message" {
            (record, "/message")
        } else {
            continue;
        };
        let Some(raw) = record.pointer(pointer) else {
            continue;
        };
        let Some(role @ ("user" | "assistant" | "tool" | "system")) = raw["role"].as_str() else {
            continue;
        };
        let mut message_blocks = Vec::new();
        let reference = |pointer: String| {
            Some(ContentRef::Jsonl {
                offset: span.offset,
                len: span.len,
                pointer,
            })
        };
        if role == "tool" {
            let text = utils::extract_text(&raw["content"]);
            message_blocks.push(blocks::tool_result_block(
                raw["toolCallId"].as_str().unwrap_or_default(),
                ToolStatus::Success,
                &text,
                || reference(format!("{pointer}/content")),
            ));
        } else {
            for (i, part) in raw["content"].as_array().into_iter().flatten().enumerate() {
                match part["type"].as_str() {
                    Some("text") => {
                        if let Some(text) = part["text"].as_str() {
                            if role == "user" {
                                let text = clean_user_text(text);
                                if !text.is_empty() {
                                    message_blocks.push(SessionBlock::text(text));
                                }
                            } else {
                                message_blocks.push(SessionBlock::text(text));
                            }
                        }
                    }
                    Some("think") => message_blocks.push(blocks::thinking_block(
                        part["think"].as_str().unwrap_or_default(),
                        None,
                        None,
                        || reference(format!("{pointer}/content/{i}/think")),
                    )),
                    _ => {}
                }
            }
            for (i, call) in raw["toolCalls"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let input = blocks::parse_arguments(&call["arguments"]);
                message_blocks.push(blocks::tool_call_block(
                    blocks::ToolSource::Generic,
                    call["id"].as_str().unwrap_or_default(),
                    call["name"].as_str().unwrap_or_default(),
                    &input,
                    || reference(format!("{pointer}/toolCalls/{i}/arguments")),
                ));
            }
        }
        if message_blocks.is_empty() {
            continue;
        }
        let mut message = SessionMessage::from_blocks(
            role,
            record.get("time").and_then(utils::parse_timestamp_to_ms),
            message_blocks,
        );
        let meta = &entry["meta"];
        message.injected = role == "system"
            || matches!(
                meta.pointer("/origin/kind")
                    .or_else(|| raw.pointer("/origin/kind"))
                    .and_then(Value::as_str),
                Some("injection" | "system_trigger" | "retry" | "compaction_summary")
            );
        if let Some(usage) = meta.get("usage") {
            message.meta = Some(MessageMeta {
                model: requests.model(meta).map(str::to_owned),
                input_tokens: usage["inputOther"].as_u64(),
                output_tokens: usage["output"].as_u64(),
                cache_read_tokens: usage["inputCacheRead"].as_u64(),
                cache_write_tokens: usage["inputCacheCreation"].as_u64(),
                duration_ms: requests
                    .get(meta)
                    .and_then(|info| (info.latency_ms > 0).then_some(info.latency_ms as u64)),
                ..Default::default()
            });
        }
        messages.push(message);
    }
    blocks::assign_turn_ids(&mut messages);
    Ok(messages)
}

fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Mirror Kimi Code's native delete: remove `sessions/<workspace>/<id>/`, then append the
/// `{sessionId, deleted}` tombstone to `session_index.jsonl` and drop an `.index-dirty` mark
/// so a running Kimi reconciles its index. Kimi also compacts stale index entries on its own,
/// so the index updates are best-effort once the directory is gone.
pub fn delete_session(root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    if !is_valid_session_id(session_id) {
        return Err("Invalid Kimi session ID".into());
    }
    let session_dir = path
        .strip_prefix(root)
        .ok()
        .filter(|rel| {
            let parts: Vec<_> = rel.components().map(|c| c.as_os_str()).collect();
            parts.len() == 5 && parts[2..] == ["agents", "main", "wire.jsonl"]
        })
        .and_then(|_| path.ancestors().nth(3))
        .ok_or_else(|| format!("Unexpected Kimi session source: {}", path.display()))?;
    if session_dir.file_name().and_then(|name| name.to_str()) != Some(session_id) {
        return Err(format!(
            "Kimi session directory does not match session ID: {}",
            session_dir.display()
        ));
    }
    fs::remove_dir_all(session_dir).map_err(|e| {
        format!(
            "Failed to delete Kimi session directory {}: {e}",
            session_dir.display()
        )
    })?;

    if let Err(e) = append_index_tombstone(root, session_id) {
        log::warn!("Failed to record Kimi session deletion in session_index.jsonl: {e}");
    }
    let mark = root.join(".index-dirty").join(format!(
        "{session_id}.{}",
        chrono::Utc::now().timestamp_millis()
    ));
    if let Err(e) =
        fs::create_dir_all(root.join(".index-dirty")).and_then(|_| fs::write(&mark, b""))
    {
        log::warn!("Failed to mark Kimi session index dirty: {e}");
    }
    Ok(true)
}

fn append_index_tombstone(root: &Path, session_id: &str) -> std::io::Result<()> {
    use std::io::Write;
    let Some(home) = root.parent() else {
        return Ok(());
    };
    let line = serde_json::json!({ "sessionId": session_id, "deleted": true });
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("session_index.jsonl"))?;
    writeln!(file, "{line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_injections_are_stripped_from_user_text() {
        let raw = "<system>\n<system-reminder>用户正在通过 RC 远程</system-reminder>\n</system>\n\n<meta awareness=\"low\" timestamp=\"2026-11-20 20:29\" />\n帮我看一下标签接口";
        assert_eq!(clean_user_text(raw), "帮我看一下标签接口");
        assert_eq!(clean_user_text("<system-reminder>only</system-reminder>"), "");
    }
    use serde_json::json;
    #[test]
    fn kimi_sessions_use_native_state_and_committed_messages_once() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("sessions/wd_project_123/session-1");
        fs::create_dir_all(dir.join("agents/main")).unwrap();
        fs::write(dir.join("state.json"), json!({"title":"Project","cwd":"/project","createdAt":1700000000000i64,"updatedAt":1700000001000i64}).to_string()).unwrap();
        let wire = dir.join("agents/main/wire.jsonl");
        let lines = [
            json!({"type":"metadata","protocol_version":"1.5"}),
            json!({"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":"duplicate"}]}}),
            json!({"type":"agent.message.appended","message":{"message":{"role":"user","content":[{"type":"text","text":"Fix this"}]}}}),
            json!({"type":"agent.message.appended","message":{"message":{"role":"assistant","content":[{"type":"text","text":"Fixed"}],"toolCalls":[]},"meta":{"model":{"provider":"custom","model":"vendor/model"},"usage":{"inputOther":10,"output":20,"inputCacheRead":30,"inputCacheCreation":0}}}}),
        ];
        fs::write(
            &wire,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let sessions = scan(home.path());
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].project_dir.as_deref(), Some("/project"));
        let messages = load_messages(&wire).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "Fix this");
        assert_eq!(
            messages[1].meta.as_ref().unwrap().model.as_deref(),
            Some("vendor/model")
        );
    }

    #[test]
    fn kimi_branch_switch_omits_abandoned_messages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let message = |text| json!({"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":text}]}});
        let lines = [
            message("keep"),
            message("undone"),
            json!({"type":"agent.switched","branch":"fork","base":{"branch":"main","line":1}}),
            message("replacement"),
        ];
        fs::write(
            &path,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let messages = load_messages(&path).unwrap();
        assert_eq!(
            messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            vec!["keep", "replacement"]
        );
    }

    #[test]
    fn kimi_session_reader_resolves_model_from_matching_historical_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let lines = [
            json!({"type":"context.append_loop_event","event":{"type":"step.begin","uuid":"step","turnId":"0","step":1}}),
            json!({"type":"llm.request","agentId":"main","kind":"loop","turnStep":"0.1","model":"actual-model"}),
            json!({"type":"llm.request","kind":"compaction","model":"summary-model"}),
            json!({"type":"agent.message.appended","message":{"message":{"role":"assistant","content":[{"type":"text","text":"Result"}]},"meta":{"messageId":"response","model":{"model":"agent-loop","provider":"agent-loop"},"usage":{"inputOther":10,"output":900}}}}),
            json!({"type":"context.append_loop_event","event":{"type":"step.end","uuid":"step","messageId":"response","llmFirstTokenLatencyMs":1000,"llmStreamDurationMs":9000}}),
        ];
        fs::write(
            &path,
            lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let messages = load_messages(&path).unwrap();
        assert_eq!(messages.len(), 1);
        let meta = messages[0].meta.as_ref().unwrap();
        assert_eq!(meta.model.as_deref(), Some("actual-model"));
        assert_eq!(meta.duration_ms, Some(10_000));
        assert_eq!(meta.output_tokens, Some(900));
    }

    #[test]
    fn kimi_delete_removes_session_dir_and_records_tombstone() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("sessions");
        let dir = root.join("wd_project_123/session_abc-1");
        let sibling = root.join("wd_project_123/session_keep");
        fs::create_dir_all(dir.join("agents/main")).unwrap();
        fs::create_dir_all(sibling.join("agents/main")).unwrap();
        let wire = dir.join("agents/main/wire.jsonl");
        fs::write(
            &wire, "{}
",
        )
        .unwrap();
        fs::write(
            sibling.join("agents/main/wire.jsonl"),
            "{}
",
        )
        .unwrap();
        fs::write(
            home.path().join("session_index.jsonl"),
            "{\"sessionId\":\"session_abc-1\",\"sessionDir\":\"x\",\"workDir\":\"/p\"}
",
        )
        .unwrap();

        assert!(delete_session(&root, &wire, "session_abc-1").unwrap());

        assert!(!dir.exists());
        assert!(sibling.exists());
        let index = fs::read_to_string(home.path().join("session_index.jsonl")).unwrap();
        let last: Value = serde_json::from_str(index.lines().last().unwrap()).unwrap();
        assert_eq!(last, json!({"sessionId":"session_abc-1","deleted":true}));
        let marks: Vec<_> = fs::read_dir(root.join(".index-dirty"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(marks.len(), 1);
        assert!(marks[0].starts_with("session_abc-1."));
    }

    #[test]
    fn kimi_delete_rejects_unexpected_layout_or_mismatched_id() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("sessions");
        let dir = root.join("wd_project_123/session_abc");
        fs::create_dir_all(dir.join("agents/sub")).unwrap();
        let sub_wire = dir.join("agents/sub/wire.jsonl");
        fs::write(
            &sub_wire, "{}
",
        )
        .unwrap();
        fs::create_dir_all(dir.join("agents/main")).unwrap();
        let wire = dir.join("agents/main/wire.jsonl");
        fs::write(
            &wire, "{}
",
        )
        .unwrap();

        assert!(delete_session(&root, &sub_wire, "session_abc").is_err());
        assert!(delete_session(&root, &wire, "session_other").is_err());
        assert!(delete_session(&root, &wire, "../session_abc").is_err());
        assert!(delete_session(&root.join("wd_project_123"), &wire, "session_abc").is_err());
        assert!(dir.exists());
        assert!(!home.path().join("session_index.jsonl").exists());
    }
}
