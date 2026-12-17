//! Qoder、千问办公、Hermes、OpenClaw 的会话用量导入。
//!
//! 写法照 `session_usage_workbuddy.rs`：每条请求一行写进 `proxy_request_logs`，
//! `provider_id` 用 `_<agent>_session` 占位（`usage_stats::provider_name_coalesce` 里映射成
//! 「<Agent> (Session)」），输入按「新输入」口径存（`input_token_semantics = FRESH`）。
//!
//! 解析用 `file_requests`：Qoder 记录与 Claude Code 同格式，
//! 按 `message.id` 去重；其余来自会话解析器给出的每条助手消息的用量。
//! 文件按「修改时间 + 大小」判断有没有变，变了整份重读；请求 id 固定，重读不会重复入库。
//! ZCode 只是外壳，它的会话由 Claude Code / Codex 的导入计入。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{cost_columns, metadata_modified_nanos, update_sync_state_on_conn, SessionSyncResult, SyncCursors},
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    usage_stats::find_model_pricing,
};
use crate::session_manager::{self, SessionMeta};
use chrono::DateTime;
use rust_decimal::Decimal;
use serde_json::Value;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 智忆独有、需要这里导入的 Agent
pub(crate) const MNEMO_APPS: &[&str] = &["qoder", "qoder_cn", "qwenwork", "hermes", "openclaw"];

/// 游标键前缀；改了解析口径时递增，让已同步过的文件重读（已入库的请求由主键挡住）
const CURSOR_PREFIX: &str = "mnemo:v1:";

/// 会话列表复用多久以内的扫描结果
const SESSION_REUSE: Duration = Duration::from_secs(120);

pub(crate) fn sync_mnemo_usage(db: &Database, cursors: &SyncCursors) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    if let Err(error) = import_legacy_cache(db, &mut result) {
        result.errors.push(format!("导入旧 Token 用量缓存失败: {error}"));
    }
    let sessions = session_manager::recent_sessions(SESSION_REUSE);
    for session in sessions.iter() {
        let app = session.provider_id.as_str();
        if !MNEMO_APPS.contains(&app) {
            continue;
        }
        for (path, sidechain) in session_files(session) {
            // SQLite 来源（`sqlite:<库>:<会话>`）按库文件判断变化
            let source = path.to_string_lossy().to_string();
            let stat_path = sqlite_db(&path).unwrap_or_else(|| path.clone());
            let Ok(meta) = std::fs::metadata(&stat_path) else { continue };
            let modified = metadata_modified_nanos(&meta);
            let size = meta.len() as i64;
            let key = format!("{CURSOR_PREFIX}{app}:{source}");
            if cursors
                .get(&key)
                .is_some_and(|c| c.last_modified == modified && c.last_line_offset == size)
            {
                continue;
            }
            // 子 Agent 记录的用量算父会话的
            let session_id = session
                .parent_session_id
                .clone()
                .filter(|_| session.relation.as_deref() == Some("subagent"))
                .unwrap_or_else(|| session.session_id.clone());
            match sync_file(db, app, &path, sidechain, &session_id, &key, modified, size) {
                Ok(part) => result.merge(part),
                Err(error) => result.errors.push(format!("{app} session {}: {error}", path.display())),
            }
        }
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn sync_file(
    db: &Database,
    app: &str,
    path: &std::path::Path,
    sidechain: bool,
    session_id: &str,
    key: &str,
    modified: i64,
    size: i64,
) -> Result<SessionSyncResult, AppError> {
    let requests = file_requests(app, path, sidechain);
    let data_source = format!("{app}_session");
    let provider_id = format!("_{app}_session");
    let mut result = SessionSyncResult { files_scanned: 1, ..Default::default() };
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    for r in requests {
        if r.ts <= 0 {
            continue;
        }
        let request_id = match &r.key {
            Some(k) => format!("{app}:{session_id}:{k}"),
            None => format!(
                "{app}:{session_id}:{}:{}:{}:{}:{}:{}",
                r.ts, r.model, r.fresh_input, r.output, r.cache_read, r.cache_write
            ),
        };
        let inserted = insert_request(&tx, app, &provider_id, &data_source, session_id, &request_id, &r)?;
        if inserted {
            result.imported += 1;
        } else {
            result.skipped += 1;
        }
    }
    update_sync_state_on_conn(&tx, key, modified, size)?;
    tx.commit()?;
    Ok(result)
}

// ─── 旧缓存迁移 ────────────────────────────────────────────────────────────

const LEGACY_IMPORTED_KEY: &str = "mnemo_legacy_usage_cache_imported";

/// 一次性迁移：智忆原先的 Token 用量面板把每个文件的请求缓存在 `usage-cache.db`，
/// 原文件被 Agent 清理（如 Claude Code 默认 30 天删除旧会话）后的历史用量只在那里。
/// 这些请求导入用量库；原文件还在的由各导入器正常读取，不在这里导。
fn import_legacy_cache(db: &Database, result: &mut SessionSyncResult) -> Result<(), AppError> {
    if db.get_setting(LEGACY_IMPORTED_KEY)?.is_some() {
        return Ok(());
    }
    let legacy = crate::config::get_app_config_dir().join("usage-cache.db");
    if legacy.exists() {
        let source = rusqlite::Connection::open_with_flags(&legacy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut files = source.prepare("SELECT path, provider, session_key FROM usage_file")?;
        let gone: Vec<(String, String, String)> = files
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .filter_map(Result::ok)
            .filter(|(path, ..)| {
                let path = PathBuf::from(path);
                !sqlite_db(&path).unwrap_or(path).exists()
            })
            .collect();
        let mut requests = source.prepare(
            "SELECT ord, key, ts, model, fresh_input, output, cache_read, cache_write FROM usage_request WHERE path = ?1",
        )?;
        let mut conn = lock_conn!(db.conn);
        let tx = conn.transaction()?;
        for (path, app, session_key) in gone {
            let (provider_id, data_source) = match app.as_str() {
                "claude" => ("_session".to_string(), "session_log".to_string()),
                other => (format!("_{other}_session"), format!("{other}_session")),
            };
            let session_id = session_key.splitn(3, ':').nth(1).unwrap_or_default().to_string();
            let rows = requests.query_map([&path], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    Request {
                        key: None,
                        ts: row.get(2)?,
                        model: row.get(3)?,
                        fresh_input: row.get::<_, i64>(4)? as u64,
                        output: row.get::<_, i64>(5)? as u64,
                        cache_read: row.get::<_, i64>(6)? as u64,
                        cache_write: row.get::<_, i64>(7)? as u64,
                    },
                ))
            })?;
            for (ord, key, r) in rows.filter_map(Result::ok) {
                let request_id = match key {
                    Some(key) => format!("legacy:{app}:{key}"),
                    None => format!("legacy:{app}:{path}#{ord}"),
                };
                if insert_request(&tx, &app, &provider_id, &data_source, &session_id, &request_id, &r)? {
                    result.imported += 1;
                }
            }
        }
        tx.commit()?;
    }
    db.set_setting(LEGACY_IMPORTED_KEY, &chrono::Utc::now().timestamp_millis().to_string())
}

/// 写一条请求；已有同 id 的返回 false
fn insert_request(
    tx: &rusqlite::Transaction<'_>,
    app: &str,
    provider_id: &str,
    data_source: &str,
    session_id: &str,
    request_id: &str,
    r: &Request,
) -> Result<bool, AppError> {
    let clamp = |n: u64| n.min(u32::MAX as u64) as u32;
    let model = if r.model.is_empty() { "unknown".to_string() } else { r.model.clone() };
    let usage = TokenUsage {
        input_tokens: clamp(r.fresh_input),
        output_tokens: clamp(r.output),
        cache_read_tokens: clamp(r.cache_read),
        cache_creation_tokens: clamp(r.cache_write),
        cache_creation_1h_tokens: 0,
        model: Some(model.clone()),
        message_id: None,
    };
    let amounts = cost_columns(app, &usage, find_model_pricing(tx, &model).as_ref(), Decimal::ONE);
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, session_id, provider_type, is_streaming, cost_multiplier, created_at, data_source, input_token_semantics
        ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, 200, ?14, ?15, 1, '1', ?16, ?15, ?17)",
        rusqlite::params![
            request_id,
            provider_id,
            app,
            model,
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_creation_tokens,
            amounts[0],
            amounts[1],
            amounts[2],
            amounts[3],
            amounts[4],
            session_id,
            data_source,
            r.ts / 1000,
            INPUT_TOKEN_SEMANTICS_FRESH,
        ],
    )?;
    Ok(inserted > 0)
}

// ─── 解析（原 `usage_overview.rs`） ─────────────────────────────────────────

/// 一次模型请求的用量（输入已去掉缓存部分）
#[derive(Debug, Clone, Default, PartialEq)]
struct Request {
    /// 去重用的键；没有可靠标识时为空
    key: Option<String>,
    /// 毫秒时间戳；没有时间的记录不计入
    ts: i64,
    model: String,
    fresh_input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

fn sqlite_db(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    let rest = text.strip_prefix("sqlite:")?;
    Some(PathBuf::from(&rest[..rest.rfind(':')?]))
}

fn parse_ts(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis()),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

/// Claude Code 的一行：assistant 行的 `message.usage`
fn claude_line(line: &str, allow_sidechain: bool) -> Option<Request> {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    if !allow_sidechain && value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let message = value.get("message")?;
    let usage = message.get("usage")?;
    let model = message.get("model").and_then(Value::as_str).unwrap_or_default();
    // 本地合成的提示（如中断、额度用尽）不是真实请求
    if model == "<synthetic>" {
        return None;
    }
    let ts = parse_ts(value.get("timestamp"))?;
    let n = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    // 全零的用量是没上报（如 Qoder CLI），不算一次请求
    if ["input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"]
        .iter()
        .all(|key| n(key) == 0)
    {
        return None;
    }
    let id = message
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| value.get("uuid").and_then(Value::as_str))
        .unwrap_or_default();
    Some(Request {
        key: (!id.is_empty()).then(|| format!("claude:{id}")),
        ts,
        model: model.to_string(),
        fresh_input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
    })
}

/// 同一个 `message.id` 只留一份：用最后一行的用量，时间取第一次出现的
fn merge_claude(requests: &mut Vec<Request>, index: &mut HashMap<String, usize>, request: Request) {
    match request.key.as_ref().and_then(|k| index.get(k)) {
        Some(&i) => {
            let ts = requests[i].ts;
            requests[i] = Request { ts, ..request };
        }
        None => {
            if let Some(key) = &request.key {
                index.insert(key.clone(), requests.len());
            }
            requests.push(request);
        }
    }
}

/// 其余 Agent（DeepSeek Harness、WorkBuddy、OpenCode、Hermes、OpenClaw、Antigravity、千问办公）：
/// 直接用解析器的结果，每条助手消息带用量与模型（输入已是不含缓存的口径）
fn meta_requests(provider: &str, path: &Path) -> Vec<Request> {
    let Ok(messages) = session_manager::load_messages(provider, &path.to_string_lossy()) else {
        return Vec::new();
    };
    messages
        .iter()
        .filter_map(|m| {
            let meta = m.meta.as_ref()?;
            if meta.input_tokens.is_none() && meta.output_tokens.is_none() {
                return None;
            }
            Some(Request {
                key: m.id.as_ref().map(|id| format!("{provider}:{id}")),
                ts: m.ts?,
                model: meta.model.clone().unwrap_or_else(|| "unknown".into()),
                fresh_input: meta.input_tokens.unwrap_or(0),
                output: meta.output_tokens.unwrap_or(0),
                cache_read: meta.cache_read_tokens.unwrap_or(0),
                cache_write: meta.cache_write_tokens.unwrap_or(0),
            })
        })
        .collect()
}

/// 整份读一个文件的请求：Qoder（Claude Code 格式）逐行读，其余用会话解析器的结果
fn file_requests(provider: &str, path: &Path, allow_sidechain: bool) -> Vec<Request> {
    if matches!(provider, "qoder" | "qoder_cn") && sqlite_db(path).is_none() {
        let Ok(file) = std::fs::File::open(path) else { return Vec::new() };
        let mut requests = Vec::new();
        let mut index = HashMap::new();
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if let Some(r) = claude_line(&line, allow_sidechain) {
                merge_claude(&mut requests, &mut index, r);
            }
        }
        requests
    } else {
        meta_requests(provider, path)
    }
}

/// 一个会话要读的文件：主记录，Claude 再加上它的子 Agent 记录
fn session_files(session: &SessionMeta) -> Vec<(PathBuf, bool)> {
    let Some(source) = session.source_path.as_deref() else { return Vec::new() };
    let path = PathBuf::from(source);
    let subagent = session.relation.as_deref() == Some("subagent");
    let mut files = vec![(path.clone(), subagent)];
    if matches!(session.provider_id.as_str(), "claude" | "qoder" | "qoder_cn") && !subagent {
        let dir = path.with_extension("").join("subagents");
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut extra: Vec<_> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "jsonl"))
                .collect();
            extra.sort();
            files.extend(extra.into_iter().map(|p| (p, true)));
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_claude(reader: impl BufRead, allow_sidechain: bool) -> Vec<Request> {
        let mut requests = Vec::new();
        let mut index = HashMap::new();
        for line in reader.lines().map_while(Result::ok) {
            if let Some(r) = claude_line(&line, allow_sidechain) {
                merge_claude(&mut requests, &mut index, r);
            }
        }
        requests
    }

    #[test]
    fn claude_counts_each_response_once_and_skips_synthetic() {
        let usage = r#""usage":{"input_tokens":3,"output_tokens":10,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}"#;
        let ts = r#""timestamp":"2026-11-20T08:00:00Z""#;
        let log = format!(
            "{{\"type\":\"assistant\",{ts},\"message\":{{\"id\":\"msg_1\",\"model\":\"claude-opus-5-5\",{usage}}}}}\n\
             {{\"type\":\"assistant\",{ts},\"message\":{{\"id\":\"msg_1\",\"model\":\"claude-opus-5-5\",{usage}}}}}\n\
             {{\"type\":\"assistant\",{ts},\"isSidechain\":true,\"message\":{{\"id\":\"msg_s\",\"model\":\"m\",{usage}}}}}\n\
             {{\"type\":\"assistant\",{ts},\"message\":{{\"id\":\"msg_x\",\"model\":\"<synthetic>\",{usage}}}}}\n\
             {{\"type\":\"assistant\",{ts},\"message\":{{\"id\":\"msg_2\",\"model\":\"claude-opus-5-5\",{usage}}}}}\n"
        );
        let main = parse_claude(log.as_bytes(), false);
        assert_eq!(main.len(), 2);
        assert_eq!(main[0].key.as_deref(), Some("claude:msg_1"));
        assert_eq!((main[0].fresh_input, main[0].cache_read, main[0].cache_write), (3, 100, 20));
        // 子 Agent 文件里的行全是 sidechain
        assert_eq!(parse_claude(log.as_bytes(), true).len(), 3);
    }

    #[test]
    fn imported_requests_are_priced_and_counted_once() {
        let db = Database::memory().unwrap();
        let r = Request {
            key: Some("claude:msg_1".into()),
            ts: 1_763_625_600_000,
            model: "claude-sonnet-4-5".into(),
            fresh_input: 1_000_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        };
        {
            let mut conn = db.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            for _ in 0..2 {
                insert_request(&tx, "qoder", "_qoder_session", "qoder_session", "s1", "qoder:s1:claude:msg_1", &r).unwrap();
            }
            tx.commit().unwrap();
        }
        let summary = db.get_usage_summary(None, None, None, None, None).unwrap();
        assert_eq!(summary.total_requests, 1);
        assert_eq!(summary.total_input_tokens, 1_000_000);
        // 内置定价里有 Sonnet 4.5（输入 $3 / 百万）
        assert_eq!(summary.total_cost.parse::<f64>().unwrap(), 3.0);
        let providers = db.get_provider_stats(None, None, None, None, None).unwrap();
        assert_eq!(providers[0].provider_name, "Qoder (Session)");
    }
}
