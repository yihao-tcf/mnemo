//! OpenCode 会话用量导入：从 `opencode.db` 的会话和 assistant 消息里取 tokens / cost / model，写进 `proxy_request_logs`。
//!
//! OpenCode V2 把会话数据迁移到 `session_v2` / `session_message` 并冻结 V1
//! 表。用户继续使用 1.x 时仍会写入 V1，因此两套表共存时合并读取。已扫描过的
//! 库从识别出混合布局前最后一次成功扫描时开始计数，不回填旧版本漏算的历史；
//! 从没扫描过的库和单一布局一样，首次扫描导入全部历史。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::opencode_config::get_opencode_db_path;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    cost_columns, metadata_modified_nanos, update_sync_state, SessionSyncResult,
};
use crate::services::usage_stats::{find_model_pricing, should_skip_session_insert, DedupKey};
use rust_decimal::Decimal;
use std::collections::HashSet;
use std::fs;
use std::time::SystemTime;

/// 从 opencode message.data JSON 中提取的 token 和费用数据
struct OpenCodeMessageData {
    input_tokens: u32,
    output_tokens: u32,
    reasoning_tokens: u32,
    cache_read_tokens: u32,
    cache_write_tokens: u32,
    cost: f64,
    model_id: String,
    timestamp_ms: i64,
    /// 耗时终点优先取 time.streamed（流式结束，不含工具执行），缺失或异常时
    /// 退回 time.completed；离线回填只有整条消息的起止时间，没有首字时间，
    /// 所以 latency 有值而 first_token_ms 恒为空
    latency_ms: i64,
}

struct OpenCodeMessageQueryResult {
    messages: Vec<(String, OpenCodeMessageData)>,
    has_incomplete_usage: bool,
}

/// OpenCode 数据库的存储布局。
///
/// V1 使用 `session` / `message` 表；V2（OpenCode 2.x）把会话数据迁移到
/// `session_v2` / `session_message`。迁移后继续运行 1.x 时，V1 也可能更新。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCodeSchema {
    V1,
    V2,
    Mixed,
}

/// 两套完整的会话/消息表共存时同时读取，不能把残留 V2 表当作活跃版本。
fn detect_schema(conn: &rusqlite::Connection) -> Result<OpenCodeSchema, AppError> {
    if sqlite_table_exists(conn, "session_v2")? && sqlite_table_exists(conn, "session_message")? {
        if sqlite_table_exists(conn, "session")? && sqlite_table_exists(conn, "message")? {
            Ok(OpenCodeSchema::Mixed)
        } else {
            Ok(OpenCodeSchema::V2)
        }
    } else {
        Ok(OpenCodeSchema::V1)
    }
}

fn sqlite_table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询表 {table} 失败: {error}")))
}

/// 同步 OpenCode 使用数据
pub(crate) fn sync_opencode_usage(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_opencode_usage_from_path_with_cursors(db, &get_opencode_db_path(), cursors)
}

#[cfg(test)]
fn sync_opencode_usage_from_path(
    db: &Database,
    db_path: &std::path::Path,
) -> Result<SessionSyncResult, AppError> {
    sync_opencode_usage_from_path_with_cursors(
        db,
        db_path,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

fn sync_opencode_usage_from_path_with_cursors(
    db: &Database,
    db_path: &std::path::Path,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    if !db_path.exists() {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 0,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let db_path_str = db_path.to_string_lossy().to_string();

    // 检查文件修改时间。
    // opencode 的数据库运行在 WAL 模式：新提交先落在 -wal 文件里，
    // 主库文件只有在 checkpoint 时才更新。因此必须同时考虑 -wal 的
    // mtime，否则会在 checkpoint 之前漏掉刚写入的会话。
    let metadata = fs::metadata(db_path)
        .map_err(|e| AppError::Config(format!("无法读取 opencode.db 元数据: {e}")))?;
    let mut file_modified = metadata_modified_nanos(&metadata);

    let wal_path = db_path.with_extension("db-wal");
    if let Ok(wal_meta) = fs::metadata(&wal_path) {
        file_modified = file_modified.max(metadata_modified_nanos(&wal_meta));
    }

    // 打开 opencode 的 SQLite 数据库（只读）
    let opencode_conn =
        rusqlite::Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| AppError::Database(format!("无法打开 opencode.db: {e}")))?;
    let schema = detect_schema(&opencode_conn)?;

    // 混合布局只统计起点之后更新的消息（毫秒，与 time_updated 同单位）：
    // 不回填旧版本漏算的历史，也避免明细已汇总删除的旧消息被重新导入而重复计数。
    // 必须在 mtime 提前返回之前固定，确保首次识别时就记下起点。
    let mixed_cutoff_ms = if schema == OpenCodeSchema::Mixed {
        let cutoff_key = format!("{db_path_str}:mixed-v1-v2-since");
        match cursors.get(&cutoff_key) {
            Some(cursor) => cursor.last_modified,
            None => {
                // 已扫描过的库从上次成功扫描时的文件 mtime（纳秒）起算：升级前
                // 刚写入、旧版本本应按 V2 导入的用量不能被起点挡掉。
                // 从没成功扫描过的库起点为 0：和单一布局的首次扫描一样导入全部
                // 历史，此时还没有被汇总删除的明细，不会重复计数。
                let cutoff_ms = match cursors.get(&db_path_str) {
                    Some(cursor) if cursor.last_modified > 0 => cursor.last_modified / 1_000_000,
                    _ => 0,
                };
                update_sync_state(db, &cutoff_key, cutoff_ms, 0)?;
                cutoff_ms
            }
        }
    } else {
        0
    };

    let last_modified = cursors.get(&db_path_str).map_or(0, |c| c.last_modified);

    // 文件未变化则跳过
    if file_modified <= last_modified {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 1,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 1,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };
    let mut has_sync_errors = false;

    // 查询所有会话
    let sessions = query_sessions(&opencode_conn, schema)?;

    for (session_id, time_updated) in &sessions {
        // 检查会话是否需要重新同步
        let sync_key = format!("{db_path_str}:{session_id}");
        let sess_last_modified = cursors
            .get(&sync_key)
            .map_or(0, |c| c.last_modified)
            .max(mixed_cutoff_ms);
        if *time_updated <= sess_last_modified {
            continue; // 会话未更新（或混合布局下起点之后未更新），跳过
        }

        let mut session_had_error = false;

        // 查询该会话的所有 assistant 消息
        let mut session_has_incomplete_usage = false;
        match query_assistant_messages(&opencode_conn, schema, session_id, mixed_cutoff_ms) {
            Ok(query_result) => {
                session_has_incomplete_usage = query_result.has_incomplete_usage;
                for (message_id, msg_data) in &query_result.messages {
                    let request_id = format!("opencode_session:{session_id}:{message_id}");

                    match insert_opencode_message(db, &request_id, msg_data, session_id) {
                        Ok(true) => result.imported += 1,
                        Ok(false) => result.skipped += 1,
                        Err(e) => {
                            let msg = format!("OpenCode 消息插入失败 {request_id}: {e}");
                            log::warn!("[OPENCODE-SYNC] {msg}");
                            result.errors.push(msg);
                            result.skipped += 1;
                            session_had_error = true;
                        }
                    }
                }
            }
            Err(e) => {
                let msg = format!("OpenCode 会话消息查询失败 {session_id}: {e}");
                log::warn!("[OPENCODE-SYNC] {msg}");
                result.errors.push(msg);
                session_had_error = true;
            }
        }

        if session_had_error {
            has_sync_errors = true;
            continue;
        }

        if session_has_incomplete_usage {
            continue;
        }

        // 更新会话级同步状态。失败时不要推进文件级状态，确保下次可重试。
        if let Err(e) = update_sync_state(db, &sync_key, *time_updated, 0) {
            let msg = format!("OpenCode 会话同步状态更新失败 {session_id}: {e}");
            log::warn!("[OPENCODE-SYNC] {msg}");
            result.errors.push(msg);
            has_sync_errors = true;
        }
    }

    // 仅在本轮完全成功时推进文件级状态；否则保留下次重试入口。
    if !has_sync_errors {
        update_sync_state(db, &db_path_str, file_modified, 0)?;
    }

    if result.imported > 0 {
        log::info!(
            "[OPENCODE-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个会话",
            result.imported,
            result.skipped,
            sessions.len()
        );
    }

    Ok(result)
}

/// 查询所有会话的 (id, sync_watermark)
fn query_sessions(
    conn: &rusqlite::Connection,
    schema: OpenCodeSchema,
) -> Result<Vec<(String, i64)>, AppError> {
    let tables: &[(&str, &str)] = match schema {
        OpenCodeSchema::V1 => &[("session", "message")],
        OpenCodeSchema::V2 => &[("session_v2", "session_message")],
        OpenCodeSchema::Mixed => &[("session_v2", "session_message"), ("session", "message")],
    };
    let queries = tables
        .iter()
        .map(|(sessions_table, messages_table)| {
            format!(
                "SELECT s.id,
                MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS sync_watermark
         FROM {sessions_table} s
         LEFT JOIN {messages_table} m ON m.session_id = s.id
         GROUP BY s.id"
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    // 同一会话可能在迁移后由两个版本继续写入，任一侧消息更新都需要扫描。
    let sql = format!(
        "SELECT id, MAX(sync_watermark) AS sync_watermark FROM ({queries})
         GROUP BY id ORDER BY sync_watermark, id"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::Database(format!("准备会话查询失败: {e}")))?;

    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| AppError::Database(format!("查询会话失败: {e}")))?;

    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.map_err(|e| AppError::Database(format!("读取会话行失败: {e}")))?);
    }

    Ok(sessions)
}

/// 查询某会话的已完成计费消息（V1: assistant，V2: assistant + compaction），
/// 并标记是否还有未完成 usage 消息。
///
/// `mixed_cutoff_ms` 仅对混合布局生效：只返回该时间之后更新的消息。起点时
/// 尚未完成的消息完成时会刷新 time_updated，因此仍会被采到。
fn query_assistant_messages(
    conn: &rusqlite::Connection,
    schema: OpenCodeSchema,
    session_id: &str,
    mixed_cutoff_ms: i64,
) -> Result<OpenCodeMessageQueryResult, AppError> {
    // V2 的消息类型记录在 `type` 列上，上下文压缩请求的用量写在
    // type='compaction' 行（V1 中压缩摘要是 assistant 消息，无需特判）；
    // V1 需要按 data.role 过滤。
    let sql = match schema {
        OpenCodeSchema::V1 => {
            "SELECT id, data, NULL FROM message WHERE session_id = ?1 ORDER BY time_created"
        }
        OpenCodeSchema::V2 => {
            "SELECT id, data, type FROM session_message \
             WHERE session_id = ?1 AND type IN ('assistant', 'compaction') \
             ORDER BY time_created"
        }
        OpenCodeSchema::Mixed => {
            // 消息 ID 在迁移时保持不变。先读更新时间最新的副本，时间相同
            // 时优先 V2；去重必须在完成状态判断之前，防止导入过期快照。
            "SELECT id, data, type FROM (
                 SELECT id, data, type, time_updated, 0 AS layout_priority
                 FROM session_message
                 WHERE session_id = ?1 AND type IN ('assistant', 'compaction')
                   AND time_updated > ?2
                 UNION ALL
                 SELECT id, data, NULL AS type, time_updated, 1 AS layout_priority
                 FROM message WHERE session_id = ?1 AND time_updated > ?2
             ) ORDER BY time_updated DESC, layout_priority, id"
        }
    };
    let params: &[&dyn rusqlite::ToSql] = match schema {
        OpenCodeSchema::Mixed => &[&session_id, &mixed_cutoff_ms],
        OpenCodeSchema::V1 | OpenCodeSchema::V2 => &[&session_id],
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| AppError::Database(format!("准备消息查询失败: {e}")))?;

    let rows = stmt
        .query_map(params, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| AppError::Database(format!("查询消息失败: {e}")))?;

    let mut messages = Vec::new();
    let mut has_incomplete_usage = false;
    let mut seen = HashSet::new();
    for row in rows {
        let (message_id, data_json, message_type) =
            row.map_err(|e| AppError::Database(format!("读取消息行失败: {e}")))?;
        if !seen.insert(message_id.clone()) {
            continue;
        }

        // V2 的 assistant 消息没有 role 字段（由 `type` 列标识），
        // V1 消息仍按 data.role 过滤。
        let value: serde_json::Value = match serde_json::from_str(&data_json) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if message_type.is_none() && value.get("role").and_then(|r| r.as_str()) != Some("assistant")
        {
            continue;
        }

        // 必须有 tokens 字段
        if value.get("tokens").is_none() {
            continue;
        }

        // 跳过未完成的消息：进行中只有半截 token，且因 INSERT OR IGNORE 无法回填。
        // assistant 用 time.completed 判终态；V2 compaction 用 status 终态
        // （completed/failed），没有 time.completed 字段。
        let is_completed = if message_type.as_deref() == Some("compaction") {
            matches!(
                value.get("status").and_then(|s| s.as_str()),
                Some("completed") | Some("failed")
            )
        } else {
            value.get("time").and_then(|t| t.get("completed")).is_some()
        };
        if !is_completed {
            has_incomplete_usage = true;
            continue;
        }

        if let Some(msg_data) = parse_message_data(&value) {
            messages.push((message_id, msg_data));
        }
    }

    Ok(OpenCodeMessageQueryResult {
        messages,
        has_incomplete_usage,
    })
}

/// 解析 opencode message.data JSON 为结构化数据
fn parse_message_data(value: &serde_json::Value) -> Option<OpenCodeMessageData> {
    let tokens = value.get("tokens")?;

    let input_tokens = tokens.get("input").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let output_tokens = tokens.get("output").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let reasoning_tokens = tokens
        .get("reasoning")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    let cache_obj = tokens.get("cache");
    let cache_read_tokens = cache_obj
        .and_then(|c| c.get("read"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let cache_write_tokens = cache_obj
        .and_then(|c| c.get("write"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    // 跳过全零 token 的消息
    if input_tokens == 0
        && output_tokens == 0
        && reasoning_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
    {
        return None;
    }

    let cost = value.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0);

    // V1 把模型 ID 放在 `modelID` 字符串里；V2 的 `model` 是
    // `{ id, providerID, variant }` 对象（也兼容纯字符串形态）。
    let model_id = value
        .get("modelID")
        .and_then(|v| v.as_str())
        .or_else(|| match value.get("model") {
            Some(serde_json::Value::String(model)) => Some(model.as_str()),
            Some(model) => model.get("id").and_then(|v| v.as_str()),
            None => None,
        })
        .unwrap_or("unknown")
        .to_string();

    let timestamp_ms = value
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    // 耗时终点优先取 time.streamed（流式结束），它不含工具执行时间；
    // 缺失或早于 created（时钟异常）时退回 time.completed（含工具执行，估速偏低）。
    // 调用方已过滤掉没有 time.completed 的未完成消息；这里再兜底：
    // created 缺失（timestamp_ms 回退为 0，差值会变成毫秒纪元值）或
    // 时钟倒挂（终点不晚于 created）时按 0 处理
    let time = value.get("time");
    let streamed_ms = time
        .and_then(|t| t.get("streamed"))
        .and_then(|v| v.as_i64());
    let completed_ms = time
        .and_then(|t| t.get("completed"))
        .and_then(|v| v.as_i64());
    let end_ms = streamed_ms
        .filter(|&end| end > timestamp_ms)
        .or(completed_ms);
    let latency_ms = match end_ms {
        Some(end) if timestamp_ms > 0 && end > timestamp_ms => end - timestamp_ms,
        _ => 0,
    };

    Some(OpenCodeMessageData {
        input_tokens,
        output_tokens,
        reasoning_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost,
        model_id,
        timestamp_ms,
        latency_ms,
    })
}

/// 插入单条 OpenCode 消息记录到 proxy_request_logs
fn insert_opencode_message(
    db: &Database,
    request_id: &str,
    msg: &OpenCodeMessageData,
    session_id: &str,
) -> Result<bool, AppError> {
    let conn = lock_conn!(db.conn);

    let created_at = if msg.timestamp_ms > 0 {
        msg.timestamp_ms / 1000
    } else {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };

    // OpenCode 使用 Anthropic 风格：input 是新鲜输入，cache 单独计
    // output 包含 reasoning tokens（按输出计费）
    let output_with_reasoning = msg.output_tokens + msg.reasoning_tokens;

    let dedup_key = DedupKey {
        app_type: "opencode",
        data_source: "opencode_session",
        model: &msg.model_id,
        input_tokens: msg.input_tokens,
        output_tokens: output_with_reasoning,
        cache_read_tokens: msg.cache_read_tokens,
        cache_creation_tokens: msg.cache_write_tokens,
        created_at,
    };
    if should_skip_session_insert(&conn, request_id, &dedup_key)? {
        return Ok(false);
    }

    // 如果 opencode 已经提供了费用，直接使用；否则从模型定价计算
    let [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost] =
        if msg.cost > 0.0 {
            // opencode 已计算费用，直接使用
            // 简化处理：全部放入 total_cost（opencode 的 cost 是聚合值，无法精确拆分）
            [
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                msg.cost.to_string(),
            ]
        } else {
            // opencode 费用为 0（如免费模型），尝试用内置的模型定价计算
            let usage = TokenUsage {
                input_tokens: msg.input_tokens,
                output_tokens: output_with_reasoning,
                cache_read_tokens: msg.cache_read_tokens,
                cache_creation_tokens: msg.cache_write_tokens,
                cache_creation_1h_tokens: 0,
                model: Some(msg.model_id.clone()),
                message_id: None,
            };

            cost_columns(
                "opencode",
                &usage,
                find_model_pricing(&conn, &msg.model_id).as_ref(),
                Decimal::ONE,
            )
        };

    let inserted_rows = conn.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
        rusqlite::params![
            request_id,
            "_opencode_session",   // provider_id
            "opencode",            // app_type
            msg.model_id,
            msg.model_id,          // request_model = model
            msg.input_tokens,
            output_with_reasoning,
            msg.cache_read_tokens,
            msg.cache_write_tokens,
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            msg.latency_ms,
            // opencode.db 里没有首字时间字段，离线回填无法测量 first_token_ms
            Option::<i64>::None,   // first_token_ms
            200i64,                // status_code
            Option::<String>::None,// error_message
            Some(session_id.to_string()),
            Some("opencode_session"), // provider_type
            1i64,                  // is_streaming
            "1.0",                 // cost_multiplier
            created_at,
            "opencode_session",    // data_source
        ],
    )
    .map_err(|e| AppError::Database(format!("插入 OpenCode 会话日志失败: {e}")))?;

    Ok(inserted_rows > 0)
}

