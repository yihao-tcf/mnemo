//! 使用信号（05 第四节）：从已有的调用记录里汇总每条记忆被召回、取用、采用、否定的次数。
//!
//! - 数据源：`search_result`（memory_search 前 5）、`recall_log`（自动召回注入）、`tool_call`（memory_get / memory_explain）、
//!   `memory_version`（annotate：accurate → 采用，inaccurate / outdated → 被否；corroborate → 采用）；
//! - `memory_usage` 是可重建的物化汇总：按各源表 rowid 水位线增量累加，表坏了清空、水位线归零重算（[`rebuild`]）；
//! - 被取代的记忆：读的时候沿 `superseded_by` 链把旧条目的信号并到取代它的那条（[`UsageMap::load`]），合并后不丢热度；
//! - 防止「越被召回越靠前」：被召回只按不同问法计，排序只用采用 / 被否（[`factor`]）。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use super::store::MemoryItem;
use crate::retrieval::{journal, text};

/// 只算前几名算「被召回」
const RECALL_TOP: i64 = 5;
/// 一次增量最多处理多少行（每个源表）
const BATCH: i64 = 5000;

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_usage (
             memory_id TEXT PRIMARY KEY,
             recall_count INTEGER NOT NULL DEFAULT 0, distinct_queries INTEGER NOT NULL DEFAULT 0,
             used_count INTEGER NOT NULL DEFAULT 0, adopted_count INTEGER NOT NULL DEFAULT 0, refuted_count INTEGER NOT NULL DEFAULT 0,
             recall_days INTEGER NOT NULL DEFAULT 0,
             last_recalled_at INTEGER, last_used_at INTEGER, last_adopted_at INTEGER,
             updated_at INTEGER NOT NULL, corroborated_count INTEGER NOT NULL DEFAULT 0, last_corroborated_at INTEGER
         );
         -- 只为算 distinct_queries：同一问法（分词集合）只算一次
         CREATE TABLE IF NOT EXISTS memory_usage_query (
             memory_id TEXT NOT NULL, query_hash TEXT NOT NULL, first_at INTEGER NOT NULL, PRIMARY KEY (memory_id, query_hash)
         ) WITHOUT ROWID;
         -- 只为算 recall_days：在哪些日期被召回过
         CREATE TABLE IF NOT EXISTS memory_usage_day (
             memory_id TEXT NOT NULL, day TEXT NOT NULL, PRIMARY KEY (memory_id, day)
         ) WITHOUT ROWID;
         -- 智忆自己的小键值（水位线、上次清理结果等）
         CREATE TABLE IF NOT EXISTS memory_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    // 问法最近一次出现的时间（first_at 只记第一次，算「最近 30 天被几种问法召回」要看这个）
    let has_last: bool = conn.prepare("SELECT last_at FROM memory_usage_query LIMIT 0").is_ok();
    if !has_last {
        conn.execute_batch("ALTER TABLE memory_usage_query ADD COLUMN last_at INTEGER; UPDATE memory_usage_query SET last_at = first_at;")?;
    }
    // 08：独立佐证单独计数（以前算进「采用」；回声和同一写入方的佐证不算）。汇总是可重建的，加列后标记重算一次
    let has_corr: bool = conn.prepare("SELECT corroborated_count FROM memory_usage LIMIT 0").is_ok();
    if !has_corr {
        conn.execute_batch(
            "ALTER TABLE memory_usage ADD COLUMN corroborated_count INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE memory_usage ADD COLUMN last_corroborated_at INTEGER;",
        )?;
        conn.execute("INSERT INTO memory_meta (key, value) VALUES ('usage_rebuild_pending', '1') ON CONFLICT(key) DO UPDATE SET value = '1'", [])?;
    }
    Ok(())
}

pub fn meta_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM memory_meta WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) {
    let _ = conn.execute("INSERT INTO memory_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value]);
}

fn mark(conn: &Connection, key: &str) -> i64 {
    meta_get(conn, &format!("usage_wm_{key}")).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn set_mark(conn: &Connection, key: &str, v: i64) {
    meta_set(conn, &format!("usage_wm_{key}"), &v.to_string());
}

/// 问法的身份：分词集合排序后哈希（「登录 超时」和「超时 登录」算同一个问法）
pub fn query_hash(query: &str) -> String {
    let mut toks: Vec<String> = text::query_tokens(query, true, true).into_iter().map(|t| t.to_lowercase()).collect();
    toks.sort();
    toks.dedup();
    if toks.is_empty() {
        return text::sha16(&query.trim().to_lowercase());
    }
    text::sha16(&toks.join(" "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signal {
    Recalled,
    Used,
    Adopted,
    Refuted,
    /// 独立佐证（不同写入方、不是回声）
    Corroborated,
}

fn ensure_row(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute("INSERT OR IGNORE INTO memory_usage (memory_id, updated_at) VALUES (?1, ?2)", params![id, journal::now_ms()])?;
    Ok(())
}

fn bump(conn: &Connection, id: &str, sig: Signal, at: i64, query: Option<&str>) -> rusqlite::Result<()> {
    if id.is_empty() || !id.starts_with("m_") {
        return Ok(());
    }
    ensure_row(conn, id)?;
    let now = journal::now_ms();
    match sig {
        Signal::Recalled => {
            conn.execute(
                "UPDATE memory_usage SET recall_count = recall_count + 1, last_recalled_at = MAX(COALESCE(last_recalled_at, 0), ?2), updated_at = ?3 WHERE memory_id = ?1",
                params![id, at, now],
            )?;
            if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
                let h = query_hash(q);
                let n = conn.execute("INSERT OR IGNORE INTO memory_usage_query (memory_id, query_hash, first_at, last_at) VALUES (?1, ?2, ?3, ?3)", params![id, h, at])?;
                if n > 0 {
                    conn.execute("UPDATE memory_usage SET distinct_queries = distinct_queries + 1 WHERE memory_id = ?1", [id])?;
                } else {
                    conn.execute(
                        "UPDATE memory_usage_query SET last_at = MAX(COALESCE(last_at, first_at), ?3) WHERE memory_id = ?1 AND query_hash = ?2",
                        params![id, h, at],
                    )?;
                }
            }
            let day = super::store::date_of_ms(at);
            let n = conn.execute("INSERT OR IGNORE INTO memory_usage_day (memory_id, day) VALUES (?1, ?2)", params![id, day])?;
            if n > 0 {
                conn.execute("UPDATE memory_usage SET recall_days = recall_days + 1 WHERE memory_id = ?1", [id])?;
            }
        }
        Signal::Used => {
            conn.execute(
                "UPDATE memory_usage SET used_count = used_count + 1, last_used_at = MAX(COALESCE(last_used_at, 0), ?2), updated_at = ?3 WHERE memory_id = ?1",
                params![id, at, now],
            )?;
        }
        Signal::Adopted => {
            conn.execute(
                "UPDATE memory_usage SET adopted_count = adopted_count + 1, last_adopted_at = MAX(COALESCE(last_adopted_at, 0), ?2), updated_at = ?3 WHERE memory_id = ?1",
                params![id, at, now],
            )?;
        }
        Signal::Refuted => {
            conn.execute("UPDATE memory_usage SET refuted_count = refuted_count + 1, updated_at = ?2 WHERE memory_id = ?1", params![id, now])?;
        }
        Signal::Corroborated => {
            conn.execute(
                "UPDATE memory_usage SET corroborated_count = corroborated_count + 1, last_corroborated_at = MAX(COALESCE(last_corroborated_at, 0), ?2), updated_at = ?3 WHERE memory_id = ?1",
                params![id, at, now],
            )?;
        }
    }
    Ok(())
}

/// memory_get / memory_explain 的参数里取到了哪些记忆
pub(crate) fn ids_in_params(params_json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(params_json) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        for part in s.split(',') {
            let p = part.trim().strip_prefix("claim:").unwrap_or(part.trim());
            if p.starts_with("m_") && !p.contains('/') && !out.iter().any(|x| x == p) {
                out.push(p.to_string());
            }
        }
    };
    match &v["ids"] {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str()).for_each(&mut push),
        Value::String(s) => push(s),
        _ => {}
    }
    for k in ["id", "memory_id", "ref"] {
        if let Some(s) = v[k].as_str() {
            push(s);
        }
    }
    out
}

/// 按水位线增量汇总；返回处理了多少个事件。汇总口径变了（升级加列）时先整体重算一次
pub fn refresh(conn: &Connection) -> Result<usize, String> {
    if meta_get(conn, "usage_rebuild_pending").as_deref() == Some("1") {
        let n = rebuild(conn)?;
        let _ = conn.execute("DELETE FROM memory_meta WHERE key = 'usage_rebuild_pending'", []);
        return Ok(n);
    }
    refresh_batch(conn).map(|(events, _)| events)
}

/// 处理一批：(记忆事件数, 读到的行数)。一批行里可能一个记忆事件都没有（全是笔记、会话命中），
/// 是否读完要看行数
fn refresh_batch(conn: &Connection) -> Result<(usize, usize), String> {
    let mut events = 0usize;
    let mut read = 0usize;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    // 1. memory_search 结果前 5
    {
        let wm = mark(&tx, "search");
        let rows: Vec<(i64, String, i64, Option<String>, i64)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT sr.rowid, sr.target_id, sr.rank, r.query, r.created_at FROM search_result sr JOIN search_record r ON r.search_id = sr.search_id
                     WHERE sr.rowid > ?1 ORDER BY sr.rowid LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![wm, BATCH], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        let mut last = wm;
        read += rows.len();
        for (rid, target, rank, query, at) in rows {
            last = rid;
            if rank < RECALL_TOP && target.starts_with("m_") {
                bump(&tx, &target, Signal::Recalled, at, query.as_deref()).map_err(|e| e.to_string())?;
                events += 1;
            }
        }
        // search_result 也有 target_type 列；记忆总是排在最前面，rank < 5 且 ID 是 m_ 开头就是记忆
        set_mark(&tx, "search", last);
    }
    // 2. 自动召回注入
    {
        let wm = mark(&tx, "recall");
        let rows: Vec<(i64, Option<String>, Option<String>, i64)> = {
            let mut stmt = tx
                .prepare("SELECT rowid, prompt, hits_json, created_at FROM recall_log WHERE rowid > ?1 AND status = 'ok' ORDER BY rowid LIMIT ?2")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![wm, BATCH], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        let mut last = wm;
        read += rows.len();
        for (rid, prompt, hits, at) in rows {
            last = rid;
            let hits: Vec<Value> = hits.and_then(|h| serde_json::from_str(&h).ok()).unwrap_or_default();
            for h in hits.iter().take(RECALL_TOP as usize) {
                if let Some(id) = h["id"].as_str() {
                    bump(&tx, id, Signal::Recalled, at, prompt.as_deref()).map_err(|e| e.to_string())?;
                    events += 1;
                }
            }
        }
        // 没有 ok 行时也要推进到当前最大 rowid（跳过的 / 空的行不再看）
        let max: i64 = tx.query_row("SELECT COALESCE(MAX(rowid), 0) FROM recall_log", [], |r| r.get(0)).unwrap_or(0);
        set_mark(&tx, "recall", if last == wm { max.max(wm) } else { last });
    }
    // 3. 取用：memory_get / memory_explain
    {
        let wm = mark(&tx, "call");
        let rows: Vec<(i64, String, Option<String>, String, i64)> = {
            let mut stmt = tx
                .prepare("SELECT rowid, tool, params_json, status, created_at FROM tool_call WHERE rowid > ?1 ORDER BY rowid LIMIT ?2")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![wm, BATCH], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        let mut last = wm;
        read += rows.len();
        for (rid, tool, p, status, at) in rows {
            last = rid;
            if status != "ok" || !matches!(tool.as_str(), "memory_get" | "memory_explain") {
                continue;
            }
            for id in ids_in_params(p.as_deref().unwrap_or("{}")) {
                bump(&tx, &id, Signal::Used, at, None).map_err(|e| e.to_string())?;
                events += 1;
            }
        }
        set_mark(&tx, "call", last);
    }
    // 4. 采用 / 被否：标注和佐证
    {
        let wm = mark(&tx, "version");
        let rows: Vec<(i64, String, String, Option<String>, i64)> = {
            let mut stmt = tx
                .prepare("SELECT rowid, memory_id, op, note, created_at FROM memory_version WHERE rowid > ?1 AND op IN ('annotate', 'corroborate') ORDER BY rowid LIMIT ?2")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![wm, BATCH], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        let mut last = wm;
        read += rows.len();
        for (rid, id, op, note, at) in rows {
            last = rid;
            let note = note.unwrap_or_default();
            let sig = if op == "corroborate" {
                // 回声、同一写入方再写一遍：不是独立来源，不计（08 第五节第 4 小节）
                if note.starts_with(super::gate::NOTE_ECHO) || note.starts_with(super::gate::NOTE_SAME_WRITER) {
                    continue;
                }
                Signal::Corroborated
            } else if note.starts_with("accurate") {
                Signal::Adopted
            } else if note.starts_with("inaccurate") || note.starts_with("outdated") {
                Signal::Refuted
            } else {
                continue;
            };
            bump(&tx, &id, sig, at, None).map_err(|e| e.to_string())?;
            events += 1;
        }
        let max: i64 = tx.query_row("SELECT COALESCE(MAX(rowid), 0) FROM memory_version", [], |r| r.get(0)).unwrap_or(0);
        set_mark(&tx, "version", if last == wm { max.max(wm) } else { last });
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok((events, read))
}

/// 清空汇总、水位线归零后重算
pub fn rebuild(conn: &Connection) -> Result<usize, String> {
    conn.execute_batch(
        "DELETE FROM memory_usage; DELETE FROM memory_usage_query; DELETE FROM memory_usage_day;
         DELETE FROM memory_meta WHERE key LIKE 'usage_wm_%';",
    )
    .map_err(|e| e.to_string())?;
    let mut total = 0;
    loop {
        let (n, read) = refresh_batch(conn)?;
        total += n;
        if read == 0 {
            break;
        }
    }
    Ok(total)
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub recall_count: i64,
    pub distinct_queries: i64,
    pub used_count: i64,
    pub adopted_count: i64,
    pub refuted_count: i64,
    pub recall_days: i64,
    pub last_recalled_at: Option<i64>,
    pub last_used_at: Option<i64>,
    pub last_adopted_at: Option<i64>,
    /// 独立佐证次数（08：以前算在采用里）
    pub corroborated_count: i64,
    pub last_corroborated_at: Option<i64>,
}

impl Usage {
    fn absorb(&mut self, o: &Usage) {
        self.recall_count += o.recall_count;
        self.distinct_queries += o.distinct_queries;
        self.used_count += o.used_count;
        self.adopted_count += o.adopted_count;
        self.refuted_count += o.refuted_count;
        self.corroborated_count += o.corroborated_count;
        self.recall_days = self.recall_days.max(o.recall_days);
        let mx = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, y) => x.or(y),
        };
        self.last_recalled_at = mx(self.last_recalled_at, o.last_recalled_at);
        self.last_used_at = mx(self.last_used_at, o.last_used_at);
        self.last_adopted_at = mx(self.last_adopted_at, o.last_adopted_at);
        self.last_corroborated_at = mx(self.last_corroborated_at, o.last_corroborated_at);
    }

    /// 最近一次真实使用：取用、采用、独立佐证（遗忘判断用；召回不算）
    pub fn last_touched(&self) -> Option<i64> {
        [self.last_used_at, self.last_adopted_at, self.last_corroborated_at].into_iter().flatten().max()
    }

    /// 采用 + 独立佐证（05 的「被采用过」口径：以前佐证算在采用里）
    pub fn endorsed(&self) -> i64 {
        self.adopted_count + self.corroborated_count
    }
}

fn own_rows(conn: &Connection) -> HashMap<String, Usage> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT memory_id, recall_count, distinct_queries, used_count, adopted_count, refuted_count, recall_days, last_recalled_at, last_used_at, last_adopted_at,
                corroborated_count, last_corroborated_at FROM memory_usage",
    ) else {
        return HashMap::new();
    };
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Usage {
                recall_count: r.get(1)?,
                distinct_queries: r.get(2)?,
                used_count: r.get(3)?,
                adopted_count: r.get(4)?,
                refuted_count: r.get(5)?,
                recall_days: r.get(6)?,
                last_recalled_at: r.get(7)?,
                last_used_at: r.get(8)?,
                last_adopted_at: r.get(9)?,
                corroborated_count: r.get(10)?,
                last_corroborated_at: r.get(11)?,
            },
        ))
    });
    rows.map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// 全部记忆的使用信号，已沿取代链合并（旧条目的信号也算到取代它的那条上）
#[derive(Debug, Default)]
pub struct UsageMap(pub HashMap<String, Usage>);

impl UsageMap {
    pub fn load(conn: &Connection) -> Self {
        let own = own_rows(conn);
        if own.is_empty() {
            return Self::default();
        }
        let next: HashMap<String, String> = conn
            .prepare("SELECT memory_id, superseded_by FROM memory_item WHERE superseded_by IS NOT NULL")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        let mut out: HashMap<String, Usage> = own.clone();
        // 每条记忆合并了哪些旧条目（问法数、召回天数要按并集重算，不能直接相加或取最大）
        let mut groups: HashMap<String, Vec<String>> = HashMap::new();
        for (id, u) in &own {
            let mut seen: HashSet<&str> = HashSet::from([id.as_str()]);
            let mut cur = next.get(id);
            let mut hops = 0;
            while let Some(n) = cur {
                if !seen.insert(n.as_str()) || hops >= 10 {
                    break;
                }
                out.entry(n.clone()).or_default().absorb(u);
                groups.entry(n.clone()).or_default().push(id.clone());
                cur = next.get(n);
                hops += 1;
            }
        }
        for (target, mut ids) in groups {
            ids.push(target.clone());
            if let Some(u) = out.get_mut(&target) {
                u.distinct_queries = count_distinct(conn, "SELECT COUNT(DISTINCT query_hash) FROM memory_usage_query WHERE memory_id IN", &ids, &[]).unwrap_or(u.distinct_queries);
                u.recall_days = count_distinct(conn, "SELECT COUNT(DISTINCT day) FROM memory_usage_day WHERE memory_id IN", &ids, &[]).unwrap_or(u.recall_days);
            }
        }
        Self(out)
    }

    pub fn get(&self, id: &str) -> Option<&Usage> {
        self.0.get(id)
    }
}

/// `{head} (?,?,…) {tail条件}` 形式的计数：ids 展开成 IN 列表，extra 接在后面当参数
fn count_distinct(conn: &Connection, head: &str, ids: &[String], extra: &[(&str, i64)]) -> Option<i64> {
    if ids.is_empty() {
        return Some(0);
    }
    let marks = vec!["?"; ids.len()].join(",");
    let mut sql = format!("{head} ({marks})");
    let mut args: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    for (cond, v) in extra {
        sql.push_str(cond);
        args.push(v);
    }
    conn.query_row(&sql, args.as_slice(), |r| r.get(0)).ok()
}

/// 这条记忆和沿取代链被它取代的所有旧条目（最多 10 层）
fn chain_ids(conn: &Connection, id: &str) -> Vec<String> {
    let mut out = vec![id.to_string()];
    let mut frontier = vec![id.to_string()];
    for _ in 0..10 {
        let mut nextf = Vec::new();
        for f in &frontier {
            let olds: Vec<String> = conn
                .prepare("SELECT memory_id FROM memory_item WHERE superseded_by = ?1")
                .and_then(|mut s| s.query_map([f], |r| r.get(0)).map(|rows| rows.flatten().collect()))
                .unwrap_or_default();
            for o in olds {
                if !out.contains(&o) {
                    out.push(o.clone());
                    nextf.push(o);
                }
            }
        }
        if nextf.is_empty() {
            break;
        }
        frontier = nextf;
    }
    out
}

/// 一条记忆的使用信号（含被它取代的旧条目）
pub fn of(conn: &Connection, id: &str) -> Usage {
    UsageMap::load(conn).get(id).cloned().unwrap_or_default()
}

/// 排序用的使用因子，范围 0.85～1.15（05 第四节第 3 小节）
/// 「常被召回却从没用过」的不同问法门槛：降权和记忆页筛选共用
pub const RECALLED_UNUSED_MIN: i64 = 5;

pub fn factor(u: Option<&Usage>, m: &MemoryItem) -> f64 {
    factor_with(u, m, false)
}

/// `by_activation`：按遗忘曲线的激活排序时（08 第八节），采用、佐证已经算进激活（新近度），这里不再加采用加成，免得算两遍
pub fn factor_with(u: Option<&Usage>, m: &MemoryItem, by_activation: bool) -> f64 {
    let mut f = 1.0;
    if let Some(u) = u {
        if !by_activation {
            f += (0.05 * (1.0 + u.endorsed() as f64).ln()).min(0.15);
        }
        // 常被召回却从没用过
        if u.distinct_queries >= RECALLED_UNUSED_MIN && u.used_count == 0 && u.endorsed() == 0 {
            f *= 0.9;
        }
        // 被否但还没处理（Agent 标的，仍在待复核）
        if u.refuted_count > 0 && m.review.as_deref() == Some("pending") {
            f *= 0.9;
        }
    }
    match m.salience.as_str() {
        "high" => f *= 1.05,
        "low" => f *= 0.95,
        _ => {}
    }
    f.clamp(0.85, 1.15)
}

/// 常驻层（MEMORY.md）的使用门槛：多问法 + 跨天反复出现 + 至少被采用一次
pub fn promotable(u: Option<&Usage>, m: &MemoryItem) -> bool {
    let Some(u) = u else { return false };
    m.status == "active" && m.trust >= 0.7 && m.verify_status != "fact_mismatch" && u.distinct_queries >= 3 && u.recall_days >= 2 && u.endorsed() >= 1
}

/// 最近 `days` 天里出现过的不同问法数（高频偏好提议用）：看问法最近一次出现的时间，
/// 老问法最近又被用来召回也算（以前看的是 first_at，永远不更新，老偏好会被漏掉）
/// 被取代的旧条目上出现过的问法也算（和 UsageMap 一样沿取代链合并，同一问法只算一次）
pub fn recent_distinct_queries(conn: &Connection, id: &str, days: i64) -> i64 {
    let since = journal::now_ms() - days * 86_400_000;
    count_distinct(conn, "SELECT COUNT(DISTINCT query_hash) FROM memory_usage_query WHERE memory_id IN", &chain_ids(conn, id), &[(" AND COALESCE(last_at, first_at) >= ?", since)]).unwrap_or(0)
}

/// 提示词里每条记忆后面附的使用数据（没有就空）
pub fn brief(u: Option<&Usage>) -> String {
    match u {
        Some(u) if u.recall_count + u.used_count + u.endorsed() + u.refuted_count > 0 => {
            format!("（被召回 {} 次 / {} 种问法 / {} 天，取用 {}，采用 {}{}）", u.recall_count, u.distinct_queries, u.recall_days, u.used_count, u.endorsed(), if u.refuted_count > 0 { format!("，被否 {}", u.refuted_count) } else { String::new() })
        }
        _ => "（没被用过）".into(),
    }
}

/// 界面 / memory_explain 用的使用情况
pub fn to_json(u: &Usage) -> Value {
    let t = |ms: Option<i64>| ms.map(|m| chrono::DateTime::from_timestamp_millis(m).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default());
    json!({
        "recalled": u.recall_count,
        "distinct_queries": u.distinct_queries,
        "recall_days": u.recall_days,
        "used": u.used_count,
        "adopted": u.adopted_count,
        "corroborated": u.corroborated_count,
        "refuted": u.refuted_count,
        "last_recalled": t(u.last_recalled_at),
        "last_used": t(u.last_used_at),
        "last_adopted": t(u.last_adopted_at),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::{self, test_conn, MemoryItem};

    fn add(conn: &Connection, title: &str) -> MemoryItem {
        store::insert(
            conn,
            MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: title.into(), description: format!("{title} 描述"), trust: 0.7, ..Default::default() },
            "t",
        )
        .unwrap()
    }

    fn search(conn: &Connection, query: &str, ids: &[&str]) {
        let sid = journal::new_id("s_");
        conn.execute("INSERT INTO search_record (search_id, query, created_at) VALUES (?1, ?2, ?3)", params![sid, query, journal::now_ms()]).unwrap();
        for (i, id) in ids.iter().enumerate() {
            conn.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES (?1, ?2, 'memory', ?3)", params![sid, i as i64, id]).unwrap();
        }
    }

    #[test]
    fn aggregates_incrementally_and_inherits_through_supersede() {
        let conn = test_conn();
        let a = add(&conn, "登录超时重试");
        search(&conn, "登录 超时", &[&a.memory_id]);
        search(&conn, "超时 登录", &[&a.memory_id]); // 同一问法
        search(&conn, "怎么重试", &[&a.memory_id]);
        conn.execute(
            "INSERT INTO tool_call (call_id, tool, params_json, status, created_at) VALUES ('c1', 'memory_get', ?1, 'ok', ?2)",
            params![json!({ "ids": [a.memory_id] }).to_string(), journal::now_ms()],
        )
        .unwrap();
        store::annotate(&conn, &a.memory_id, "accurate", "agent:x", false, None).unwrap();
        assert!(refresh(&conn).unwrap() >= 5);
        let u = of(&conn, &a.memory_id);
        assert_eq!((u.recall_count, u.distinct_queries, u.used_count, u.adopted_count, u.recall_days), (3, 2, 1, 1, 1));
        // 再跑一次不重复计
        assert_eq!(refresh(&conn).unwrap(), 0);
        assert_eq!(of(&conn, &a.memory_id), u);
        // 取代后，新条目继承旧条目的信号
        let b = add(&conn, "登录超时改成指数退避");
        store::supersede(&conn, &a.memory_id, &b.memory_id, "t").unwrap();
        assert_eq!(of(&conn, &b.memory_id).adopted_count, 1);
        // 重建结果一致
        rebuild(&conn).unwrap();
        assert_eq!(of(&conn, &a.memory_id).recall_count, 3);
    }

    #[test]
    fn rebuild_reads_past_batches_without_memory_events() {
        let conn = test_conn();
        // 先有 5000+ 条非记忆的命中（会话片段），一个记忆事件都没有
        let sid = journal::new_id("s_");
        conn.execute("INSERT INTO search_record (search_id, query, created_at) VALUES (?1, 'x', ?2)", params![sid, journal::now_ms()]).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..(BATCH + 10) {
            tx.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES (?1, ?2, 'segment', ?3)", params![sid, i, format!("seg_{i}")]).unwrap();
        }
        tx.commit().unwrap();
        let a = add(&conn, "登录超时重试");
        search(&conn, "登录 超时", &[&a.memory_id]);
        rebuild(&conn).unwrap();
        assert_eq!(of(&conn, &a.memory_id).recall_count, 1, "后面批次里的记忆事件也要算到");
    }

    #[test]
    fn recent_queries_count_reused_old_phrasings() {
        let conn = test_conn();
        let a = add(&conn, "回复用简体中文");
        let long_ago = journal::now_ms() - 90 * 86_400_000;
        for (i, q) in ["用中文回答", "别用英文", "简体中文回复"].iter().enumerate() {
            bump(&conn, &a.memory_id, Signal::Recalled, long_ago + i as i64, Some(q)).unwrap();
        }
        assert_eq!(recent_distinct_queries(&conn, &a.memory_id, 30), 0);
        // 同样三种问法最近又出现了
        for q in ["用中文回答", "别用英文", "简体中文回复"] {
            bump(&conn, &a.memory_id, Signal::Recalled, journal::now_ms(), Some(q)).unwrap();
        }
        assert_eq!(recent_distinct_queries(&conn, &a.memory_id, 30), 3);
        assert_eq!(of(&conn, &a.memory_id).distinct_queries, 3, "总问法数不重复计");
    }

    #[test]
    fn superseded_chain_counts_union_of_queries_and_days() {
        let conn = test_conn();
        let a = add(&conn, "回复用简体中文");
        let b = add(&conn, "回复一律用简体中文");
        let now = journal::now_ms();
        // 同一种问法在新旧两条上都出现过；旧条目在 3 天前、新条目在今天被召回
        bump(&conn, &a.memory_id, Signal::Recalled, now - 3 * 86_400_000, Some("用中文回答")).unwrap();
        bump(&conn, &a.memory_id, Signal::Recalled, now - 3 * 86_400_000, Some("别用英文")).unwrap();
        bump(&conn, &b.memory_id, Signal::Recalled, now, Some("用中文回答")).unwrap();
        store::supersede(&conn, &a.memory_id, &b.memory_id, "t").unwrap();
        let u = of(&conn, &b.memory_id);
        assert_eq!(u.distinct_queries, 2, "同一问法只算一次（以前直接相加是 3）");
        assert_eq!(u.recall_days, 2, "召回天数按并集（以前取最大是 1）");
        assert_eq!(u.recall_count, 3);
        assert_eq!(recent_distinct_queries(&conn, &b.memory_id, 30), 2, "近期问法也沿取代链继承");
    }

    #[test]
    fn factor_is_bounded() {
        let m = MemoryItem { salience: "high".into(), ..Default::default() };
        let hot = Usage { adopted_count: 1000, ..Default::default() };
        assert!(factor(Some(&hot), &m) <= 1.15);
        let cold = Usage { distinct_queries: 9, refuted_count: 2, ..Default::default() };
        let pending = MemoryItem { salience: "low".into(), review: Some("pending".into()), ..Default::default() };
        assert!((factor(Some(&cold), &pending) - 0.85).abs() < 1e-9);
        assert_eq!(factor(None, &MemoryItem { salience: "medium".into(), ..Default::default() }), 1.0);
    }

    #[test]
    fn same_tokens_same_query() {
        assert_eq!(query_hash("登录 超时"), query_hash("超时  登录"));
        assert_ne!(query_hash("登录超时"), query_hash("数据库迁移"));
    }
}
