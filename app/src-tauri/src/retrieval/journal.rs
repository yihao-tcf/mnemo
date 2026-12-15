//! 调用记录 `~/.mnemo/mnemo.db`（不可重建，需要备份）。
//!
//! - 链路（trace）：一次检索需求里的所有记忆工具调用。归属规则：显式传 trace_id → 按引用
//!   （inspect 的目标来自哪条链路的检索结果）→ 按时间（同一连接 5 分钟内、查询词有重叠）→ 新开；
//! - 旧版本的历史会话标注表（annotation_event / review_event）保留数据，不再读写。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::text;

/// 链路空闲多久算结束
pub const TRACE_IDLE_MS: i64 = 5 * 60 * 1000;

pub fn journal_path() -> PathBuf {
    crate::config::get_app_config_dir().join("mnemo.db")
}

pub fn open() -> rusqlite::Result<Connection> {
    open_at(&journal_path())
}

pub fn open_at(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS mcp_connection (
             conn_id TEXT PRIMARY KEY, client_name TEXT, client_version TEXT, cwd TEXT, parent_pid INTEGER,
             started_at INTEGER NOT NULL, ended_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS retrieval_trace (
             trace_id TEXT PRIMARY KEY, conn_id TEXT, caller_session_id TEXT,
             trace_source TEXT NOT NULL, first_query TEXT, final_query TEXT,
             search_count INTEGER NOT NULL DEFAULT 0, inspect_count INTEGER NOT NULL DEFAULT 0,
             annotate_count INTEGER NOT NULL DEFAULT 0, hit_count INTEGER NOT NULL DEFAULT 0,
             started_at INTEGER NOT NULL, last_active_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS trace_recent ON retrieval_trace(last_active_at DESC);
         CREATE TABLE IF NOT EXISTS tool_call (
             call_id TEXT PRIMARY KEY, conn_id TEXT, trace_id TEXT, parent_call_id TEXT, seq_in_trace INTEGER,
             trace_assign TEXT, tool TEXT NOT NULL, params_json TEXT, status TEXT NOT NULL, error_msg TEXT,
             latency_ms INTEGER, caller_session_id TEXT, created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS call_trace ON tool_call(trace_id, seq_in_trace);
         CREATE INDEX IF NOT EXISTS call_conn ON tool_call(conn_id, created_at DESC);
         CREATE TABLE IF NOT EXISTS search_record (
             search_id TEXT PRIMARY KEY, call_id TEXT, trace_id TEXT, query TEXT, filters_json TEXT,
             models_used_json TEXT, result_count INTEGER, created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS search_result (
             search_id TEXT NOT NULL, rank INTEGER NOT NULL, target_type TEXT NOT NULL, target_id TEXT NOT NULL,
             session_id TEXT, score REAL, score_detail_json TEXT, PRIMARY KEY (search_id, rank)
         );
         CREATE INDEX IF NOT EXISTS result_target ON search_result(target_id);
         CREATE TABLE IF NOT EXISTS embedding_model (
             model_id TEXT PRIMARY KEY, config_json TEXT NOT NULL, created_at INTEGER NOT NULL
         );",
    )?;
    Ok(conn)
}

/// 检索类工具：history_session_search（历史会话）、memory_search（记忆；旧版本里也是历史会话检索）
pub fn is_search_tool(tool: &str) -> bool {
    matches!(tool, "memory_search" | "history_session_search")
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 短随机 ID：前缀 + 时间 + 随机（`t_` 链路、`s_` 检索、`c_` 调用、`a_` 标注…）
pub fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let seed = format!("{}{}{}{:?}", now_ms(), std::process::id(), seq, std::thread::current().id());
    format!("{prefix}{}", &text::sha16(&seed)[..10])
}

// ─── 连接与调用 ────────────────────────────────────────────────────────────

pub fn register_connection(conn: &Connection, conn_id: &str, client_name: Option<&str>, client_version: Option<&str>, cwd: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO mcp_connection (conn_id, client_name, client_version, cwd, parent_pid, started_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(conn_id) DO UPDATE SET client_name = excluded.client_name, client_version = excluded.client_version",
        params![conn_id, client_name, client_version, cwd, parent_pid(), now_ms()],
    )?;
    Ok(())
}

fn parent_pid() -> i64 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id() as i64
    }
    #[cfg(not(unix))]
    {
        0
    }
}

pub fn end_connection(conn: &Connection, conn_id: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE mcp_connection SET ended_at = ?2 WHERE conn_id = ?1", params![conn_id, now_ms()])?;
    Ok(())
}

/// 一次工具调用在链路里的位置
#[derive(Debug, Clone, Serialize)]
pub struct CallCtx {
    pub call_id: String,
    pub conn_id: String,
    pub trace_id: String,
    pub parent_call_id: Option<String>,
    pub seq: i64,
    pub assign: &'static str,
    pub started: i64,
}

/// 给一次调用找链路：显式 → 引用 → 时间 → 新开
pub fn begin_call(conn: &Connection, conn_id: &str, tool: &str, explicit: Option<&str>, target: Option<&str>, query: Option<&str>) -> rusqlite::Result<CallCtx> {
    let now = now_ms();
    let mut trace: Option<(String, &'static str)> = None;
    let mut parent: Option<String> = None;
    if let Some(id) = explicit.filter(|s| !s.trim().is_empty()) {
        let exists: bool = conn
            .query_row("SELECT 1 FROM retrieval_trace WHERE trace_id = ?1", params![id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if exists {
            trace = Some((id.to_string(), "explicit"));
        }
    }
    if let Some(target) = target {
        // 目标最近一次出现在哪次检索结果里（优先本连接）
        let hit: Option<(String, String)> = conn
            .query_row(
                "SELECT r.trace_id, r.call_id FROM search_result sr JOIN search_record r ON r.search_id = sr.search_id
                 JOIN tool_call c ON c.call_id = r.call_id
                 WHERE (sr.target_id = ?1 OR sr.session_id = ?1) AND (?2 IS NULL OR r.trace_id = ?2)
                 ORDER BY (c.conn_id = ?3) DESC, r.created_at DESC LIMIT 1",
                params![target, trace.as_ref().map(|t| t.0.clone()), conn_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((t, call)) = hit {
            parent = Some(call);
            if trace.is_none() {
                trace = Some((t, "ref"));
            }
        }
    }
    if trace.is_none() && is_search_tool(tool) {
        // 同一连接 5 分钟内、查询词有重叠 → 同一个问题的改写
        let last: Option<(String, Option<String>, i64)> = conn
            .query_row(
                "SELECT t.trace_id, t.final_query, t.last_active_at FROM tool_call c JOIN retrieval_trace t ON t.trace_id = c.trace_id
                 WHERE c.conn_id = ?1 ORDER BY c.created_at DESC LIMIT 1",
                params![conn_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let (Some((t, last_query, at)), Some(q)) = (last, query) {
            let overlap = last_query.map(|lq| !text::token_set(&lq).is_disjoint(&text::token_set(q))).unwrap_or(false);
            if now - at <= TRACE_IDLE_MS && overlap {
                trace = Some((t, "time"));
            }
        }
    }
    let (trace_id, assign) = match trace {
        Some(t) => t,
        None => {
            let id = new_id("t_");
            conn.execute(
                "INSERT INTO retrieval_trace (trace_id, conn_id, trace_source, first_query, final_query, started_at, last_active_at)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?5)",
                params![id, conn_id, if explicit.is_some() { "explicit" } else { "new" }, query, now],
            )?;
            (id, "new")
        }
    };
    if parent.is_none() && is_search_tool(tool) {
        parent = conn
            .query_row(
                "SELECT call_id FROM tool_call WHERE trace_id = ?1 AND tool IN ('memory_search', 'history_session_search') ORDER BY seq_in_trace DESC LIMIT 1",
                params![trace_id],
                |r| r.get(0),
            )
            .optional()?;
    }
    let seq: i64 = conn.query_row("SELECT COUNT(*) FROM tool_call WHERE trace_id = ?1", params![trace_id], |r| r.get(0))?;
    Ok(CallCtx { call_id: new_id("c_"), conn_id: conn_id.to_string(), trace_id, parent_call_id: parent, seq, assign, started: now })
}

pub fn finish_call(conn: &Connection, ctx: &CallCtx, tool: &str, params_json: &str, status: &str, error: Option<&str>, caller_session: Option<&str>) -> rusqlite::Result<()> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO tool_call (call_id, conn_id, trace_id, parent_call_id, seq_in_trace, trace_assign, tool, params_json, status, error_msg, latency_ms, caller_session_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![ctx.call_id, ctx.conn_id, ctx.trace_id, ctx.parent_call_id, ctx.seq, ctx.assign, tool, params_json, status, error, now - ctx.started, caller_session, ctx.started],
    )?;
    let column = match tool {
        "memory_search" | "history_session_search" | "memory_index" => "search_count",
        "memory_inspect" | "history_session_inspect" | "memory_get" => "inspect_count",
        "memory_annotate" | "memory_write" => "annotate_count",
        _ => "search_count",
    };
    let ok = status == "ok";
    conn.execute(
        &format!("UPDATE retrieval_trace SET {column} = {column} + ?2, last_active_at = ?3, caller_session_id = COALESCE(caller_session_id, ?4) WHERE trace_id = ?1"),
        params![ctx.trace_id, ok as i64, now, caller_session],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultRow {
    pub target_type: String,
    pub target_id: String,
    pub session_id: Option<String>,
    pub score: f64,
    pub detail: Value,
}

pub fn record_search(conn: &Connection, ctx: &CallCtx, query: &str, filters: &Value, models: &Value, results: &[ResultRow]) -> rusqlite::Result<String> {
    let search_id = new_id("s_");
    conn.execute(
        "INSERT INTO search_record (search_id, call_id, trace_id, query, filters_json, models_used_json, result_count, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![search_id, ctx.call_id, ctx.trace_id, query, filters.to_string(), models.to_string(), results.len() as i64, now_ms()],
    )?;
    for (rank, r) in results.iter().enumerate() {
        conn.execute(
            "INSERT INTO search_result (search_id, rank, target_type, target_id, session_id, score, score_detail_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![search_id, rank as i64, r.target_type, r.target_id, r.session_id, r.score, r.detail.to_string()],
        )?;
    }
    conn.execute(
        "UPDATE retrieval_trace SET final_query = ?2, hit_count = hit_count + ?3, first_query = COALESCE(first_query, ?2) WHERE trace_id = ?1",
        params![ctx.trace_id, query, results.len() as i64],
    )?;
    Ok(search_id)
}

/// 目标是否出现在这条链路某次检索的结果里（片段 ID，或结果所属的会话 ID）；返回那次检索的 ID 和查询词
pub fn find_in_trace(conn: &Connection, trace_id: &str, target_id: &str) -> rusqlite::Result<Option<(String, String)>> {
    conn.query_row(
        "SELECT r.search_id, r.query FROM search_result sr JOIN search_record r ON r.search_id = sr.search_id
         WHERE r.trace_id = ?1 AND (sr.target_id = ?2 OR sr.session_id = ?2) ORDER BY r.created_at DESC LIMIT 1",
        params![trace_id, target_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

// ─── 回填 ──────────────────────────────────────────────────────────────────

static TRACE_SHAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^t_[0-9a-z]{6,}$").unwrap());

/// 索引同步时发现某会话里调用过记忆检索：把调用方会话回填到链路和调用记录上
pub fn backfill_callers(pairs: &[(String, String, String)]) -> rusqlite::Result<usize> {
    let conn = open()?;
    let mut n = 0;
    for (trace, session, _segment) in pairs {
        if !TRACE_SHAPE.is_match(trace) {
            continue;
        }
        n += conn.execute(
            "UPDATE retrieval_trace SET caller_session_id = ?2 WHERE trace_id = ?1 AND caller_session_id IS NULL",
            params![trace, session],
        )?;
        conn.execute(
            "UPDATE tool_call SET caller_session_id = ?2 WHERE trace_id = ?1 AND caller_session_id IS NULL",
            params![trace, session],
        )?;
    }
    Ok(n)
}

// ─── 链路查询（界面用） ────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSummary {
    pub trace_id: String,
    pub client_name: Option<String>,
    pub cwd: Option<String>,
    pub caller_session_id: Option<String>,
    pub first_query: Option<String>,
    pub final_query: Option<String>,
    pub search_count: i64,
    pub inspect_count: i64,
    pub annotate_count: i64,
    pub hit_count: i64,
    pub started_at: i64,
    pub last_active_at: i64,
    /// open / closed
    pub status: &'static str,
    /// resolved / corrected / inspected_only / abandoned / no_result / open
    pub outcome: String,
}

/// 链路还开着：最近 5 分钟有调用，且 Agent 的 MCP 连接没断（Agent 退出后链路就结束了）
fn trace_status(now: i64, last_active: i64, conn_ended_at: Option<i64>) -> &'static str {
    if conn_ended_at.is_some() || now - last_active > TRACE_IDLE_MS {
        "closed"
    } else {
        "open"
    }
}

fn outcome(t: &TraceSummary) -> String {
    // 调用方标注过记忆 / 写过记忆：算这次检索有了结论
    if t.annotate_count > 0 {
        "resolved".into()
    } else if t.inspect_count > 0 {
        "inspected_only".into()
    } else if t.status == "open" {
        "open".into()
    } else if t.hit_count == 0 {
        "no_result".into()
    } else {
        "abandoned".into()
    }
}

pub fn list_traces(conn: &Connection, limit: i64, offset: i64) -> rusqlite::Result<Vec<TraceSummary>> {
    let now = now_ms();
    let mut stmt = conn.prepare(
        "SELECT t.trace_id, c.client_name, c.cwd, t.caller_session_id, t.first_query, t.final_query, t.search_count, t.inspect_count,
                t.annotate_count, t.hit_count, t.started_at, t.last_active_at, c.ended_at
         FROM retrieval_trace t LEFT JOIN mcp_connection c ON c.conn_id = t.conn_id
         ORDER BY t.last_active_at DESC LIMIT ?1 OFFSET ?2",
    )?;
    let rows = stmt.query_map(params![limit, offset], |r| {
        let last: i64 = r.get(11)?;
        Ok(TraceSummary {
            trace_id: r.get(0)?,
            client_name: r.get(1)?,
            cwd: r.get(2)?,
            caller_session_id: r.get(3)?,
            first_query: r.get(4)?,
            final_query: r.get(5)?,
            search_count: r.get(6)?,
            inspect_count: r.get(7)?,
            annotate_count: r.get(8)?,
            hit_count: r.get(9)?,
            started_at: r.get(10)?,
            last_active_at: last,
            status: trace_status(now, last, r.get(12)?),
            outcome: String::new(),
        })
    })?;
    let mut list: Vec<TraceSummary> = rows.flatten().collect();
    for t in &mut list {
        t.outcome = outcome(t);
    }
    Ok(list)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceCall {
    pub call_id: String,
    pub parent_call_id: Option<String>,
    pub seq: i64,
    pub assign: Option<String>,
    pub tool: String,
    pub params: Value,
    pub status: String,
    pub error: Option<String>,
    pub latency_ms: Option<i64>,
    pub created_at: i64,
    /// 检索调用：查询词和结果
    pub search_id: Option<String>,
    pub query: Option<String>,
    pub results: Vec<ResultRow>,
}

pub fn trace_detail(conn: &Connection, trace_id: &str) -> rusqlite::Result<Option<(TraceSummary, Vec<TraceCall>)>> {
    let summary = list_traces_where(conn, trace_id)?;
    let Some(summary) = summary else { return Ok(None) };
    let mut stmt = conn.prepare(
        "SELECT call_id, parent_call_id, seq_in_trace, trace_assign, tool, params_json, status, error_msg, latency_ms, created_at
         FROM tool_call WHERE trace_id = ?1 ORDER BY created_at, seq_in_trace",
    )?;
    let mut calls: Vec<TraceCall> = stmt
        .query_map(params![trace_id], |r| {
            let params_json: Option<String> = r.get(5)?;
            Ok(TraceCall {
                call_id: r.get(0)?,
                parent_call_id: r.get(1)?,
                seq: r.get(2)?,
                assign: r.get(3)?,
                tool: r.get(4)?,
                params: params_json.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null),
                status: r.get(6)?,
                error: r.get(7)?,
                latency_ms: r.get(8)?,
                created_at: r.get(9)?,
                search_id: None,
                query: None,
                results: Vec::new(),
            })
        })?
        .flatten()
        .collect();
    for call in &mut calls {
        if is_search_tool(&call.tool) {
            if let Some((sid, q)) = conn
                .query_row("SELECT search_id, query FROM search_record WHERE call_id = ?1", params![call.call_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .optional()?
            {
                let mut rs = conn.prepare(
                    "SELECT target_type, target_id, session_id, score, score_detail_json FROM search_result WHERE search_id = ?1 ORDER BY rank",
                )?;
                call.results = rs
                    .query_map(params![sid], |r| {
                        let d: Option<String> = r.get(4)?;
                        Ok(ResultRow {
                            target_type: r.get(0)?,
                            target_id: r.get(1)?,
                            session_id: r.get(2)?,
                            score: r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                            detail: d.and_then(|d| serde_json::from_str(&d).ok()).unwrap_or(Value::Null),
                        })
                    })?
                    .flatten()
                    .collect();
                call.search_id = Some(sid);
                call.query = q;
            }
        }
    }
    Ok(Some((summary, calls)))
}

fn list_traces_where(conn: &Connection, trace_id: &str) -> rusqlite::Result<Option<TraceSummary>> {
    // 复用列表的组装逻辑：先取出这一条的位置太绕，这里直接单查
    let now = now_ms();
    let t = conn
        .query_row(
            "SELECT t.trace_id, c.client_name, c.cwd, t.caller_session_id, t.first_query, t.final_query, t.search_count, t.inspect_count,
                    t.annotate_count, t.hit_count, t.started_at, t.last_active_at, c.ended_at
             FROM retrieval_trace t LEFT JOIN mcp_connection c ON c.conn_id = t.conn_id WHERE t.trace_id = ?1",
            params![trace_id],
            |r| {
                let last: i64 = r.get(11)?;
                Ok(TraceSummary {
                    trace_id: r.get(0)?,
                    client_name: r.get(1)?,
                    cwd: r.get(2)?,
                    caller_session_id: r.get(3)?,
                    first_query: r.get(4)?,
                    final_query: r.get(5)?,
                    search_count: r.get(6)?,
                    inspect_count: r.get(7)?,
                    annotate_count: r.get(8)?,
                    hit_count: r.get(9)?,
                    started_at: r.get(10)?,
                    last_active_at: last,
                    status: trace_status(now, last, r.get(12)?),
                    outcome: String::new(),
                })
            },
        )
        .optional()?;
    Ok(t.map(|mut t| {
        t.outcome = outcome(&t);
        t
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> Connection {
        let path = std::env::temp_dir().join(format!("mnemo-journal-{}-{}.db", std::process::id(), new_id("x")));
        open_at(&path).unwrap()
    }

    fn search(conn: &Connection, conn_id: &str, q: &str, explicit: Option<&str>, targets: &[&str]) -> CallCtx {
        let ctx = begin_call(conn, conn_id, "memory_search", explicit, None, Some(q)).unwrap();
        let rows: Vec<ResultRow> = targets
            .iter()
            .map(|t| ResultRow { target_type: "segment".into(), target_id: t.to_string(), session_id: Some("claude:s".into()), score: 0.5, detail: Value::Null })
            .collect();
        record_search(conn, &ctx, q, &Value::Null, &Value::Null, &rows).unwrap();
        finish_call(conn, &ctx, "memory_search", "{}", "ok", None, None).unwrap();
        ctx
    }

    #[test]
    fn traces_follow_explicit_reference_and_time_rules() {
        let conn = temp_db();
        register_connection(&conn, "k1", Some("claude-code"), None, None).unwrap();
        let first = search(&conn, "k1", "登录 超时", None, &["seg_a"]);
        assert_eq!(first.assign, "new");
        // 改写查询（有重叠词，5 分钟内）→ 同一条链路
        let second = search(&conn, "k1", "登录 超时 配置", None, &["seg_b"]);
        assert_eq!((second.trace_id.as_str(), second.assign), (first.trace_id.as_str(), "time"));
        assert_eq!(second.parent_call_id.as_deref(), Some(first.call_id.as_str()));
        // 完全不相关的新问题 → 新链路
        let other = search(&conn, "k1", "PPT 配色", None, &["seg_c"]);
        assert_ne!(other.trace_id, first.trace_id);
        // 显式传 trace_id
        let explicit = search(&conn, "k1", "随便", Some(&first.trace_id), &[]);
        assert_eq!((explicit.trace_id.as_str(), explicit.assign), (first.trace_id.as_str(), "explicit"));
        // 查看：按引用归属到产生它的检索
        let inspect = begin_call(&conn, "k1", "memory_inspect", None, Some("seg_b"), None).unwrap();
        assert_eq!((inspect.trace_id.as_str(), inspect.assign), (first.trace_id.as_str(), "ref"));
        assert_eq!(inspect.parent_call_id.as_deref(), Some(second.call_id.as_str()));
        assert!(find_in_trace(&conn, &first.trace_id, "seg_c").unwrap().is_none(), "别的链路的结果不能标");
        assert!(find_in_trace(&conn, &first.trace_id, "claude:s").unwrap().is_some(), "结果所属的会话可以标");
    }
}
