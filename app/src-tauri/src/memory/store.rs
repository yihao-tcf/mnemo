//! 记忆库（`mnemo.db`，不可重建）：记忆条目、版本、日摘要、周报、自动召回记录，以及记忆的全文索引 `fts_memory`
//! （可由 `memory_item` 重建）。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::retrieval::{journal, text};

pub const KINDS: [&str; 6] = ["user", "feedback", "project", "reference", "solution", "pitfall"];
pub const OWNERS: [&str; 3] = ["mnemo", "agent_native", "human"];

/// 初始可靠度
pub const TRUST_HUMAN: f64 = 1.0;
pub const TRUST_AGENT: f64 = 0.7;
pub const TRUST_NATIVE: f64 = 0.7;
pub const TRUST_MODEL: f64 = 0.6;
/// 从其他 AI 导入（用户勾选过，但不是亲手写的）
pub const TRUST_IMPORTED: f64 = 0.9;
const AGENT_CAP: f64 = 0.85;

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_item (
             memory_id TEXT PRIMARY KEY, owner TEXT NOT NULL, writer TEXT NOT NULL, kind TEXT NOT NULL,
             title TEXT NOT NULL, description TEXT NOT NULL, body TEXT NOT NULL DEFAULT '',
             agent TEXT, project_dir TEXT, occurred_on TEXT NOT NULL,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_confirmed_at INTEGER, valid_to INTEGER,
             status TEXT NOT NULL DEFAULT 'active', superseded_by TEXT, trust REAL NOT NULL, review TEXT,
             evidence_json TEXT, links_json TEXT, native_path TEXT UNIQUE, native_hash TEXT, day_id TEXT,
             trace_id TEXT, conn_id TEXT, caller_session_id TEXT, content_hash TEXT
         );
         CREATE INDEX IF NOT EXISTS memory_date ON memory_item(occurred_on DESC);
         CREATE INDEX IF NOT EXISTS memory_owner ON memory_item(owner, status);
         CREATE TABLE IF NOT EXISTS memory_version (
             version_id TEXT PRIMARY KEY, memory_id TEXT NOT NULL, op TEXT NOT NULL, actor TEXT NOT NULL,
             snapshot_json TEXT, note TEXT, created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS memory_version_item ON memory_version(memory_id, created_at);
         CREATE TABLE IF NOT EXISTS memory_day (
             day_id TEXT PRIMARY KEY, date TEXT NOT NULL, agent TEXT NOT NULL, summary TEXT, highlights_json TEXT,
             session_count INTEGER, segment_count INTEGER, input_hash TEXT, model TEXT,
             tokens_in INTEGER, tokens_out INTEGER, status TEXT NOT NULL, error TEXT, provisional INTEGER NOT NULL DEFAULT 0,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS memory_day_date ON memory_day(date DESC);
         CREATE TABLE IF NOT EXISTS memory_report (
             report_id TEXT PRIMARY KEY, period_start TEXT NOT NULL, period_end TEXT NOT NULL, agents_json TEXT,
             content TEXT NOT NULL, model TEXT, tokens_in INTEGER, tokens_out INTEGER, created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS recall_log (
             log_id TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT, cwd TEXT, prompt TEXT, hits_json TEXT,
             injected_chars INTEGER, latency_ms INTEGER, status TEXT NOT NULL, note TEXT, created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS recall_recent ON recall_log(agent, created_at DESC);
         CREATE VIRTUAL TABLE IF NOT EXISTS fts_memory USING fts5(title_tok, desc_tok, body_tok, tokenize = 'unicode61');",
    )?;
    migrate_04(conn)?;
    migrate_05(conn)?;
    super::usage::ensure_schema(conn)?;
    migrate_08(conn)?;
    super::viking_sync::schema(conn)?;
    super::assistant::ensure_schema(conn)?;
    super::notes_index::ensure_schema(conn)?;
    super::work::ensure_schema(conn)?;
    super::llm::ensure_schema(conn)
}

/// 空间、每日笔记、Wiki、身份同步、Dreaming 等表和 `memory_item` 的新列（旧版本的 `workspace_handoff` 表留着旧数据，不再读写）
fn migrate_04(conn: &Connection) -> rusqlite::Result<()> {
    let cols: HashSet<String> = {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('memory_item')")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.flatten().collect()
    };
    for (name, ddl) in [
        ("space_id", "ALTER TABLE memory_item ADD COLUMN space_id TEXT"),
        ("salience", "ALTER TABLE memory_item ADD COLUMN salience TEXT DEFAULT 'medium'"),
        ("date_inferred", "ALTER TABLE memory_item ADD COLUMN date_inferred INTEGER NOT NULL DEFAULT 0"),
        ("verify_status", "ALTER TABLE memory_item ADD COLUMN verify_status TEXT NOT NULL DEFAULT 'unverified'"),
        ("verify_note", "ALTER TABLE memory_item ADD COLUMN verify_note TEXT"),
        ("verify_evidence_json", "ALTER TABLE memory_item ADD COLUMN verify_evidence_json TEXT"),
        ("verified_at", "ALTER TABLE memory_item ADD COLUMN verified_at INTEGER"),
        ("verified_by_dream_id", "ALTER TABLE memory_item ADD COLUMN verified_by_dream_id TEXT"),
    ] {
        if !cols.contains(name) {
            conn.execute_batch(ddl)?;
        }
    }
    // 工作报告：类型（日报 / 周报 / 月报 / 自定义）、风格、标题
    let report_cols: HashSet<String> = {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('memory_report')")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.flatten().collect()
    };
    for (name, ddl) in [
        ("kind", "ALTER TABLE memory_report ADD COLUMN kind TEXT NOT NULL DEFAULT 'weekly'"),
        ("style", "ALTER TABLE memory_report ADD COLUMN style TEXT NOT NULL DEFAULT 'standard'"),
        ("title", "ALTER TABLE memory_report ADD COLUMN title TEXT"),
        // 按项目汇总、用户补充说明
        ("projects_json", "ALTER TABLE memory_report ADD COLUMN projects_json TEXT"),
        ("note", "ALTER TABLE memory_report ADD COLUMN note TEXT"),
    ] {
        if !report_cols.contains(name) {
            conn.execute_batch(ddl)?;
        }
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS memory_verify_idx ON memory_item(verify_status, status);
         CREATE INDEX IF NOT EXISTS memory_space_idx ON memory_item(space_id, status);
         CREATE TABLE IF NOT EXISTS memory_space (
             space_id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT, project_dirs_json TEXT NOT NULL,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS daily_note (
             date TEXT PRIMARY KEY, file_path TEXT NOT NULL, file_hash TEXT NOT NULL, topics_json TEXT NOT NULL,
             has_human_entry INTEGER NOT NULL DEFAULT 0, extraction_count INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL
         );
         -- 每日笔记里人工写的 bullet ↔ 人工记忆（改了 / 删了能对上）
         CREATE TABLE IF NOT EXISTS daily_human_line (
             date TEXT NOT NULL, line_hash TEXT NOT NULL, topic TEXT NOT NULL, memory_id TEXT NOT NULL,
             PRIMARY KEY (date, line_hash)
         );
         -- 每日笔记里出现过的 Verified extraction 条目（删了 → 记忆作废；改了文字 → 人工编辑）
         CREATE TABLE IF NOT EXISTS daily_claim (
             date TEXT NOT NULL, memory_id TEXT NOT NULL, text TEXT NOT NULL, PRIMARY KEY (date, memory_id)
         ) WITHOUT ROWID;
         -- 机器追加过的 bullet（再解析时不当成人工新写的）
         CREATE TABLE IF NOT EXISTS daily_machine_line (
             date TEXT NOT NULL, line_hash TEXT NOT NULL, PRIMARY KEY (date, line_hash)
         ) WITHOUT ROWID;
         -- 每日笔记增量提取的片段水位线：每个片段只处理一次
         CREATE TABLE IF NOT EXISTS daily_extracted (
             segment_id TEXT PRIMARY KEY, content_hash TEXT NOT NULL, date TEXT NOT NULL, run_id TEXT NOT NULL, processed_at INTEGER NOT NULL
         );
         -- 导入历史会话任务（只留最近一次）：进度落库，退出重启后接着跑
         CREATE TABLE IF NOT EXISTS daily_import (
             id INTEGER PRIMARY KEY CHECK (id = 1), since TEXT NOT NULL, until TEXT NOT NULL, total INTEGER NOT NULL,
             done INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL, error TEXT, started_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL, finished_at INTEGER
         );
         -- 动态里的对话条目：每小时整理时模型顺带给每段会话写的「做了什么 + 一句结果」（一次整理里同一会话一条）
         CREATE TABLE IF NOT EXISTS session_activity (
             activity_id TEXT PRIMARY KEY, date TEXT NOT NULL, session_id TEXT NOT NULL, agent TEXT, project_dir TEXT,
             title TEXT NOT NULL, result TEXT, segment_ids TEXT NOT NULL, started_at INTEGER, ended_at INTEGER NOT NULL,
             run_id TEXT, created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS session_activity_date ON session_activity(date, ended_at DESC);
         CREATE TABLE IF NOT EXISTS daily_run (
             run_id TEXT PRIMARY KEY, date TEXT NOT NULL, trigger_kind TEXT NOT NULL, segments INTEGER NOT NULL, topics INTEGER NOT NULL,
             memories INTEGER NOT NULL, model TEXT, tokens_in INTEGER, tokens_out INTEGER, status TEXT NOT NULL, error TEXT, created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS wiki_page (
             page_id TEXT PRIMARY KEY, space_id TEXT NOT NULL, slug TEXT NOT NULL, title TEXT NOT NULL, summary TEXT,
             file_path TEXT NOT NULL UNIQUE, file_hash TEXT NOT NULL, sources_json TEXT, human_edited INTEGER NOT NULL DEFAULT 0,
             last_dream_id TEXT, updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS wiki_link (
             from_page_id TEXT NOT NULL, to_title TEXT NOT NULL, to_page_id TEXT, PRIMARY KEY (from_page_id, to_title)
         );
         CREATE TABLE IF NOT EXISTS workspace_handoff (
             handoff_id TEXT PRIMARY KEY, space_id TEXT, project_dir TEXT NOT NULL, branch_or_worktree TEXT, agent TEXT NOT NULL,
             session_id TEXT, source TEXT NOT NULL, goal TEXT, current_step TEXT, modified_files_json TEXT, todos_json TEXT,
             next_step TEXT, blockers TEXT, status TEXT NOT NULL DEFAULT 'active', started_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS handoff_project_idx ON workspace_handoff(project_dir, status, updated_at DESC);
         CREATE TABLE IF NOT EXISTS profile_sync_target (
             agent TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 0, mode TEXT NOT NULL, target_path TEXT, backup_path TEXT,
             last_synced_hash TEXT, last_synced_at INTEGER, last_error TEXT
         );
         CREATE TABLE IF NOT EXISTS dream_run (
             dream_id TEXT PRIMARY KEY, trigger_kind TEXT NOT NULL, scope_space_id TEXT, status TEXT NOT NULL, phase TEXT NOT NULL,
             progress_pct INTEGER NOT NULL DEFAULT 0, model TEXT, sessions_read INTEGER NOT NULL DEFAULT 0,
             memories_checked INTEGER NOT NULL DEFAULT 0, mismatches_found INTEGER NOT NULL DEFAULT 0,
             wiki_pages_touched INTEGER NOT NULL DEFAULT 0, proposals_created INTEGER NOT NULL DEFAULT 0,
             tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0, error TEXT,
             started_at INTEGER NOT NULL, ended_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS dream_step (
             step_id INTEGER PRIMARY KEY AUTOINCREMENT, dream_id TEXT NOT NULL, seq INTEGER NOT NULL, phase TEXT NOT NULL,
             kind TEXT NOT NULL, tool_name TEXT, summary TEXT NOT NULL, payload_json TEXT, created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS dream_step_run_idx ON dream_step(dream_id, seq);
         -- 邀请外部 AI 做 Dreaming 时的信箱：智忆出题（prompt + 可用工具），外部 AI 通过 MCP 交答（07）
         CREATE TABLE IF NOT EXISTS dream_external_turn (
             dream_id TEXT NOT NULL, turn INTEGER NOT NULL, phase TEXT NOT NULL, new_loop INTEGER NOT NULL,
             prompt TEXT NOT NULL, tools_json TEXT NOT NULL, asked_at INTEGER NOT NULL,
             answer_json TEXT, answered_at INTEGER, fetched_at INTEGER, agent TEXT,
             PRIMARY KEY (dream_id, turn)
         );
         CREATE TABLE IF NOT EXISTS dream_file_backup (
             dream_id TEXT NOT NULL, file_path TEXT NOT NULL, existed INTEGER NOT NULL, prev_content TEXT, new_content TEXT,
             PRIMARY KEY (dream_id, file_path)
         );
         -- Dreaming 改记忆前的快照（回滚用；文件快照在 dream_file_backup）
         CREATE TABLE IF NOT EXISTS dream_memory_backup (
             dream_id TEXT NOT NULL, memory_id TEXT NOT NULL, existed INTEGER NOT NULL, prev_json TEXT,
             PRIMARY KEY (dream_id, memory_id)
         );
         CREATE TABLE IF NOT EXISTS dream_proposal (
             proposal_id TEXT PRIMARY KEY, dream_id TEXT NOT NULL, target_kind TEXT NOT NULL, target_path_or_id TEXT NOT NULL,
             title TEXT NOT NULL, reason TEXT NOT NULL, diff_or_options_json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
             created_at INTEGER NOT NULL, resolved_at INTEGER
         );
         -- 人工在 Wiki 里删掉的 Dreaming 段落（05 第六节：本期只记录，不进否决账本）
         CREATE TABLE IF NOT EXISTS wiki_dream_removal (
             file_path TEXT NOT NULL, dream_id TEXT NOT NULL, line TEXT NOT NULL, detected_at INTEGER NOT NULL,
             PRIMARY KEY (file_path, dream_id, line)
         );
         -- Vault 里智忆自己写下的文件哈希（文件监听据此跳过自己的写入，防死循环）
         CREATE TABLE IF NOT EXISTS vault_file (
             rel_path TEXT PRIMARY KEY, file_hash TEXT NOT NULL, written_by TEXT NOT NULL, updated_at INTEGER NOT NULL
         );",
    )
}

/// 05：归档字段、Dreaming 回放结果、提议的拒绝原因
fn migrate_05(conn: &Connection) -> rusqlite::Result<()> {
    let cols_of = |t: &str| -> rusqlite::Result<HashSet<String>> {
        let mut stmt = conn.prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.flatten().collect())
    };
    for (table, name, ddl) in [
        ("memory_item", "archived_at", "ALTER TABLE memory_item ADD COLUMN archived_at INTEGER"),
        ("memory_item", "archive_reason", "ALTER TABLE memory_item ADD COLUMN archive_reason TEXT"),
        ("dream_run", "eval_json", "ALTER TABLE dream_run ADD COLUMN eval_json TEXT"),
        ("dream_run", "backup_purged_at", "ALTER TABLE dream_run ADD COLUMN backup_purged_at INTEGER"),
        ("dream_run", "tokens_cache", "ALTER TABLE dream_run ADD COLUMN tokens_cache INTEGER NOT NULL DEFAULT 0"),
        ("dream_run", "metrics_json", "ALTER TABLE dream_run ADD COLUMN metrics_json TEXT"),
        ("dream_proposal", "resolve_note", "ALTER TABLE dream_proposal ADD COLUMN resolve_note TEXT"),
    ] {
        if !cols_of(table)?.contains(name) {
            conn.execute_batch(ddl)?;
        }
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS memory_archived_idx ON memory_item(archived_at);")
}

/// 08：四层、时效、观察依据、实体、Wiki 问题页和页面历史、回声记录
fn migrate_08(conn: &Connection) -> rusqlite::Result<()> {
    let cols_of = |t: &str| -> rusqlite::Result<HashSet<String>> {
        let mut stmt = conn.prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.flatten().collect())
    };
    for (table, name, ddl) in [
        ("memory_item", "layer", "ALTER TABLE memory_item ADD COLUMN layer TEXT"),
        ("memory_item", "valid_until", "ALTER TABLE memory_item ADD COLUMN valid_until TEXT"),
        ("memory_item", "refreshed_at", "ALTER TABLE memory_item ADD COLUMN refreshed_at INTEGER"),
        ("memory_item", "anchors_json", "ALTER TABLE memory_item ADD COLUMN anchors_json TEXT"),
        ("memory_item", "cold_strikes", "ALTER TABLE memory_item ADD COLUMN cold_strikes INTEGER NOT NULL DEFAULT 0"),
        ("wiki_page", "question", "ALTER TABLE wiki_page ADD COLUMN question TEXT"),
        ("wiki_page", "folder", "ALTER TABLE wiki_page ADD COLUMN folder TEXT"),
        ("wiki_page", "refreshed_at", "ALTER TABLE wiki_page ADD COLUMN refreshed_at INTEGER"),
    ] {
        if !cols_of(table)?.contains(name) {
            conn.execute_batch(ddl)?;
        }
    }
    // 层是空的按类型回填：只改空值，已有的层不按 kind 重算。每次打开都补一次——旧版本（升级前装着的应用、
    // 别的机器同步过来的库）写入时不带层，加列以后还会继续产生空层的行
    conn.execute_batch("UPDATE memory_item SET layer = CASE WHEN kind IN ('solution', 'pitfall') THEN 'experience' ELSE 'fact' END WHERE layer IS NULL OR layer = '';")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS memory_layer_idx ON memory_item(layer, status);
         -- 观察的依据：每次变化加一行（不改旧行），有效立场取每对 (obs_id, memory_id) 最新的一行；回滚按 dream_id 删
         CREATE TABLE IF NOT EXISTS observation_evidence (
             obs_id TEXT NOT NULL, memory_id TEXT NOT NULL, quote TEXT, stance TEXT NOT NULL DEFAULT 'support',
             echo INTEGER NOT NULL DEFAULT 0, added_at INTEGER NOT NULL, dream_id TEXT
         );
         CREATE INDEX IF NOT EXISTS obs_ev_obs ON observation_evidence(obs_id, added_at);
         CREATE INDEX IF NOT EXISTS obs_ev_mem ON observation_evidence(memory_id);
         CREATE INDEX IF NOT EXISTS obs_ev_dream ON observation_evidence(dream_id);
         CREATE TABLE IF NOT EXISTS memory_entity (
             memory_id TEXT NOT NULL, entity TEXT NOT NULL, kind TEXT NOT NULL, PRIMARY KEY (memory_id, entity)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS memory_entity_ent ON memory_entity(entity);
         -- 问题页的历史版本：每页保留最近 20 版；by = human / dream:<id> / restore
         CREATE TABLE IF NOT EXISTS wiki_page_version (
             page_id TEXT NOT NULL, version INTEGER NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL, by TEXT NOT NULL,
             PRIMARY KEY (page_id, version)
         );
         -- 回声：这条新写入的记忆和写入方本次会话看过的哪条记忆相同（观察整合挂依据时不加证据数）
         CREATE TABLE IF NOT EXISTS memory_echo (
             memory_id TEXT NOT NULL, echo_of TEXT NOT NULL, via TEXT NOT NULL, similarity REAL, detected_at INTEGER NOT NULL,
             PRIMARY KEY (memory_id, echo_of)
         ) WITHOUT ROWID;
         -- 观察的新鲜度：新事实落在某个观察的范围里、还没并入（检索提示「有 N 条新事实还没并入」，Dreaming 优先处理）
         CREATE TABLE IF NOT EXISTS observation_pending (
             obs_id TEXT NOT NULL, memory_id TEXT NOT NULL, added_at INTEGER NOT NULL, PRIMARY KEY (obs_id, memory_id)
         ) WITHOUT ROWID;",
    )
}

/// 四层（08 第四节）：事实 / 经历 / 观察
pub const LAYERS: [&str; 3] = ["fact", "experience", "observation"];

/// 写入时按类型归层：solution / pitfall 是经历，其余是事实。观察只能由 Dreaming 或人工生成，不按类型来
pub fn layer_of_kind(kind: &str) -> &'static str {
    if matches!(kind, "solution" | "pitfall") {
        "experience"
    } else {
        "fact"
    }
}

/// 谁能把一条记忆定成观察：人工、Dreaming
fn may_observe(item: &MemoryItem, actor: &str) -> bool {
    item.owner == "human" || actor == "human" || actor.starts_with("dream:")
}

/// 保底条目（05 第九节）：人工写的；或 user / feedback 且可靠度 ≥ 0.85；或显著性 high 且人工确认过。
/// 不衰减、不自动归档、深度整合不能 retire、自动召回优先占位
pub fn is_protected(m: &MemoryItem) -> bool {
    m.owner == "human"
        || (matches!(m.kind.as_str(), "user" | "feedback") && m.trust >= 0.85)
        || (m.salience == "high" && m.review.as_deref() == Some("confirmed"))
}

pub fn open() -> Result<Connection, String> {
    let conn = journal::open().map_err(|e| e.to_string())?;
    ensure_schema(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Evidence {
    pub session_id: Option<String>,
    pub segment_id: Option<String>,
    pub message_index: Option<i64>,
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryItem {
    pub memory_id: String,
    pub owner: String,
    pub writer: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub agent: Option<String>,
    pub project_dir: Option<String>,
    pub occurred_on: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_confirmed_at: Option<i64>,
    pub valid_to: Option<i64>,
    pub status: String,
    pub superseded_by: Option<String>,
    pub trust: f64,
    pub review: Option<String>,
    pub evidence: Vec<Evidence>,
    pub links: Vec<String>,
    pub native_path: Option<String>,
    pub day_id: Option<String>,
    pub trace_id: Option<String>,
    pub caller_session_id: Option<String>,
    /// 所属空间；没有时按 project_dir 推导
    pub space_id: Option<String>,
    /// high / medium / low
    pub salience: String,
    /// 日期由文件修改时间推断（原生记忆没写日期时）
    pub date_inferred: bool,
    /// unverified / verified / fact_mismatch / stale
    pub verify_status: String,
    pub verify_note: Option<String>,
    /// [{file, lineStart?, commit?, snippet?}]
    pub verify_evidence: Vec<Value>,
    pub verified_at: Option<i64>,
    pub verified_by_dream_id: Option<String>,
    /// 软归档时间（05 第五节）：检索默认不返回，按 ID 仍能取到；`status` 语义不变
    pub archived_at: Option<i64>,
    /// unused_180d / retired_365d / consolidated / manual / cold / expired
    pub archive_reason: Option<String>,
    /// 08 四层：fact / experience / observation（写入时由规则定）
    pub layer: String,
    /// 到期日 YYYY-MM-DD（过了软归档 `expired`）
    pub valid_until: Option<String>,
    /// 观察最近一次整合刷新的时间
    pub refreshed_at: Option<i64>,
    /// V0 锚点和检查结果（`{anchors: [...], checked_at, degraded, missing: [...], hints: [...]}`）
    pub anchors: Option<Value>,
    /// 连续冷的日检次数（遗忘曲线，连续 2 次才归档）
    pub cold_strikes: i64,
    /// 写入时的 MCP 连接（回声判定用；只在新增时记）
    pub conn_id: Option<String>,
}

pub const COLS: &str = "memory_id, owner, writer, kind, title, description, body, agent, project_dir, occurred_on, created_at, updated_at,
    last_confirmed_at, valid_to, status, superseded_by, trust, review, evidence_json, links_json, native_path, day_id, trace_id, caller_session_id,
    space_id, salience, date_inferred, verify_status, verify_note, verify_evidence_json, verified_at, verified_by_dream_id, archived_at, archive_reason,
    layer, valid_until, refreshed_at, anchors_json, cold_strikes, conn_id";

pub fn from_row(r: &Row) -> rusqlite::Result<MemoryItem> {
    fn json_vec<T: serde::de::DeserializeOwned>(s: Option<String>) -> Vec<T> {
        s.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }
    Ok(MemoryItem {
        memory_id: r.get(0)?,
        owner: r.get(1)?,
        writer: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        description: r.get(5)?,
        body: r.get(6)?,
        agent: r.get(7)?,
        project_dir: r.get(8)?,
        occurred_on: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
        last_confirmed_at: r.get(12)?,
        valid_to: r.get(13)?,
        status: r.get(14)?,
        superseded_by: r.get(15)?,
        trust: r.get(16)?,
        review: r.get(17)?,
        evidence: json_vec(r.get(18)?),
        links: json_vec(r.get(19)?),
        native_path: r.get(20)?,
        day_id: r.get(21)?,
        trace_id: r.get(22)?,
        caller_session_id: r.get(23)?,
        space_id: r.get(24)?,
        salience: r.get::<_, Option<String>>(25)?.unwrap_or_else(|| "medium".into()),
        date_inferred: r.get::<_, i64>(26)? != 0,
        verify_status: r.get(27)?,
        verify_note: r.get(28)?,
        verify_evidence: json_vec(r.get(29)?),
        verified_at: r.get(30)?,
        verified_by_dream_id: r.get(31)?,
        archived_at: r.get(32)?,
        archive_reason: r.get(33)?,
        layer: r.get::<_, Option<String>>(34)?.unwrap_or_default(),
        valid_until: r.get(35)?,
        refreshed_at: r.get(36)?,
        anchors: r.get::<_, Option<String>>(37)?.and_then(|s| serde_json::from_str(&s).ok()),
        cold_strikes: r.get::<_, Option<i64>>(38)?.unwrap_or(0),
        conn_id: r.get(39)?,
    })
}

/// 今天（本地时区）
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 校验 / 规范化日期：必须是 YYYY-MM-DD，不能晚于今天
pub fn normalize_date(raw: &str) -> Result<String, String> {
    let d = chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| format!("日期格式不对：{raw}（要 YYYY-MM-DD 的绝对日期）"))?;
    if d > chrono::Local::now().date_naive() {
        return Err(format!("日期 {raw} 晚于今天"));
    }
    Ok(d.format("%Y-%m-%d").to_string())
}

pub fn date_of_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_else(today)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<MemoryItem>, String> {
    conn.query_row(&format!("SELECT {COLS} FROM memory_item WHERE memory_id = ?1"), [id], from_row).optional().map_err(|e| e.to_string())
}

pub fn get_many(conn: &Connection, ids: &[String]) -> Result<Vec<MemoryItem>, String> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(m) = get(conn, id)? {
            out.push(m);
        }
    }
    Ok(out)
}

fn fts_sync(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    let row: Option<(i64, String, String, String, String)> = conn
        .query_row("SELECT rowid, title, description, body, status FROM memory_item WHERE memory_id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .optional()?;
    let Some((rid, title, desc, body, _)) = row else { return Ok(()) };
    conn.execute("DELETE FROM fts_memory WHERE rowid = ?1", [rid])?;
    conn.execute(
        "INSERT INTO fts_memory (rowid, title_tok, desc_tok, body_tok) VALUES (?1, ?2, ?3, ?4)",
        params![rid, text::tokenize(&title), text::tokenize(&desc), text::tokenize(&body)],
    )?;
    Ok(())
}

/// 全文索引和条目对不上时补齐（升级、手工改库后）
pub fn repair_fts(conn: &Connection) -> rusqlite::Result<usize> {
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT memory_id FROM memory_item WHERE rowid NOT IN (SELECT rowid FROM fts_memory)")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.flatten().collect()
    };
    for id in &ids {
        fts_sync(conn, id)?;
    }
    Ok(ids.len())
}

/// 全部重建记忆的全文索引（设置 → 索引 → 记忆条目「重建」）：分词规则变了或索引坏了时用
pub fn rebuild_fts(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM fts_memory", [])?;
    repair_fts(conn)
}

pub(crate) fn add_version(conn: &Connection, item: &MemoryItem, op: &str, actor: &str, note: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO memory_version (version_id, memory_id, op, actor, snapshot_json, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![journal::new_id("v_"), item.memory_id, op, actor, serde_json::to_string(item).unwrap_or_default(), note, journal::now_ms()],
    )?;
    Ok(())
}

/// 规范化并校验一条要写入的记忆（标题、描述必填，类型、日期合法）
pub fn validate(item: &mut MemoryItem) -> Result<(), String> {
    item.title = text::truncate_chars(item.title.trim(), 120);
    item.description = text::truncate_chars(item.description.trim(), 300);
    item.body = text::truncate_chars(item.body.trim(), 8000);
    if item.title.is_empty() {
        return Err("title 不能为空".into());
    }
    if item.description.is_empty() {
        item.description = text::truncate_chars(item.body.lines().find(|l| !l.trim().is_empty()).unwrap_or(&item.title).trim(), 200);
    }
    if !KINDS.contains(&item.kind.as_str()) {
        return Err(format!("kind 只能是 {}", KINDS.join(" / ")));
    }
    item.occurred_on = if item.occurred_on.trim().is_empty() { today() } else { normalize_date(&item.occurred_on)? };
    item.project_dir = item.project_dir.take().map(|p| p.trim().trim_end_matches('/').to_string()).filter(|p| !p.is_empty());
    item.agent = item.agent.take().filter(|a| !a.trim().is_empty());
    if !matches!(item.salience.as_str(), "high" | "medium" | "low") {
        item.salience = "medium".into();
    }
    if !matches!(item.verify_status.as_str(), "unverified" | "verified" | "fact_mismatch" | "stale") {
        item.verify_status = "unverified".into();
    }
    // 到期日可以晚于今天（「下周五前」「这个版本」）
    item.valid_until = match item.valid_until.take().map(|d| d.trim().to_string()).filter(|d| !d.is_empty()) {
        None => None,
        Some(d) => Some(
            chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").map(|x| x.format("%Y-%m-%d").to_string()).map_err(|_| format!("valid_until 格式不对：{d}（要 YYYY-MM-DD）"))?,
        ),
    };
    if !LAYERS.contains(&item.layer.as_str()) {
        item.layer = layer_of_kind(&item.kind).into();
    }
    Ok(())
}

/// 人工在界面确认「保留密钥」保存时版本备注里带的字样：之后非人工的保存（Dreaming 核验、改写）不再把它打码
pub const KEEP_SECRETS_NOTE: &str = "人工确认保留密钥";

/// 这条记忆最近一次人工保存时确认过保留密钥（之后人工又改过、没再确认的不算）
pub fn secrets_kept(conn: &Connection, id: &str) -> bool {
    conn.query_row(
        "SELECT COALESCE(note, '') FROM memory_version WHERE memory_id = ?1 AND actor = 'human' AND op IN ('create', 'edit') ORDER BY created_at DESC, rowid DESC LIMIT 1",
        [id],
        |r| r.get::<_, String>(0),
    )
    .is_ok_and(|n| n.contains(KEEP_SECRETS_NOTE))
}

/// 落库前的密钥检查（05 第七节）：人工保存（人工记忆，或由人工编辑 `actor == "human"`）由界面先弹确认（`api` 里查），这里不动；
/// 其余来源：私钥 / 助记词在 `block` 时拒绝、否则和 API Key、令牌、密码一样换成 `[已隐藏:类型]`。返回隐藏了几处
pub fn guard_secrets(item: &mut MemoryItem, block: bool, actor: &str) -> Result<usize, String> {
    if item.owner == "human" || actor == "human" {
        return Ok(0);
    }
    let mut hidden = 0;
    let mut blocked: Vec<&'static str> = Vec::new();
    for field in [&mut item.title, &mut item.description, &mut item.body] {
        let scan = text::secret_scan(field);
        if scan.is_clean() {
            continue;
        }
        blocked.extend(scan.blocked.iter().map(|h| h.kind));
        hidden += scan.blocked.len() + scan.replaced.len();
        *field = scan.cleaned;
    }
    for e in item.evidence.iter_mut() {
        if let Some(x) = e.excerpt.as_mut() {
            let scan = text::secret_scan(x);
            if !scan.is_clean() {
                hidden += scan.blocked.len() + scan.replaced.len();
                *x = scan.cleaned;
            }
        }
    }
    if block && !blocked.is_empty() && item.owner != "agent_native" {
        blocked.sort();
        blocked.dedup();
        log::warn!("拒绝保存含密钥的记忆：检测器 {}", blocked.join("、"));
        return Err(format!("含{}，已拒绝保存（私钥和助记词不能存进记忆库）", blocked.join(" / ")));
    }
    Ok(hidden)
}

fn hidden_note(hidden: usize, note: Option<&str>) -> Option<String> {
    match (hidden, note) {
        (0, n) => n.map(str::to_string),
        (h, Some(n)) => Some(format!("{n}；已隐藏 {h} 处密钥")),
        (h, None) => Some(format!("已隐藏 {h} 处密钥")),
    }
}

/// 新增一条记忆：先查密钥再 validate（validate 会截断，跨在截断处的密钥前半段会漏检）
pub fn insert(conn: &Connection, item: MemoryItem, actor: &str) -> Result<MemoryItem, String> {
    insert_checked(conn, item, actor, 0)
}

/// 同 [`insert`]；`already_hidden` 是调用方（gate）先查密钥时已经隐藏的处数，记进版本备注
pub fn insert_checked(conn: &Connection, mut item: MemoryItem, actor: &str, already_hidden: usize) -> Result<MemoryItem, String> {
    let hidden = already_hidden + guard_secrets(&mut item, true, actor)?;
    validate(&mut item)?;
    // Agent、REST、钩子写不出观察（memory_write 不接受 layer）：只有 Dreaming 和人工能生成
    if item.layer != "observation" || !may_observe(&item, actor) {
        item.layer = layer_of_kind(&item.kind).into();
    }
    if item.space_id.is_none() {
        item.space_id = item.project_dir.as_deref().and_then(|d| super::space::space_of_dir(conn, d));
    }
    let now = journal::now_ms();
    if item.memory_id.is_empty() {
        item.memory_id = journal::new_id("m_");
    }
    if item.created_at == 0 {
        item.created_at = now;
    }
    item.updated_at = now;
    if item.status.is_empty() {
        item.status = "active".into();
    }
    let hash = text::sha16(&format!("{}\n{}\n{}", item.title, item.description, item.body));
    let marks = (1..=41).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
    conn.execute(
        &format!("INSERT INTO memory_item ({COLS}, content_hash) VALUES ({marks})"),
        params![
            item.memory_id, item.owner, item.writer, item.kind, item.title, item.description, item.body, item.agent, item.project_dir,
            item.occurred_on, item.created_at, item.updated_at, item.last_confirmed_at, item.valid_to, item.status, item.superseded_by,
            item.trust, item.review, serde_json::to_string(&item.evidence).ok(), serde_json::to_string(&item.links).ok(),
            item.native_path, item.day_id, item.trace_id, item.caller_session_id,
            item.space_id, item.salience, item.date_inferred as i64, item.verify_status, item.verify_note,
            serde_json::to_string(&item.verify_evidence).ok(), item.verified_at, item.verified_by_dream_id, item.archived_at, item.archive_reason,
            item.layer, item.valid_until, item.refreshed_at, item.anchors.as_ref().map(|v| v.to_string()), item.cold_strikes, item.conn_id, hash
        ],
    )
    .map_err(|e| e.to_string())?;
    fts_sync(conn, &item.memory_id).map_err(|e| e.to_string())?;
    super::entity::sync(conn, &item).map_err(|e| e.to_string())?;
    add_version(conn, &item, "create", actor, hidden_note(hidden, None).as_deref()).map_err(|e| e.to_string())?;
    super::observe::note_pending(conn, &item);
    Ok(item)
}

/// 整条保存（编辑、状态变化都走这里），留一个版本
pub fn save(conn: &Connection, mut item: MemoryItem, op: &str, actor: &str, note: Option<&str>) -> Result<MemoryItem, String> {
    // 改已有条目时不拒绝（标注、回滚等不能因为旧内容卡住），一律换掉；先查密钥再 validate（同 insert）。
    // 人工确认过保留密钥的，之后非人工的保存也不打码
    let kept = actor != "human" && item.owner != "human" && secrets_kept(conn, &item.memory_id);
    let hidden = if kept { 0 } else { guard_secrets(&mut item, false, actor)? };
    let (prev_layer, prev_hash): (Option<String>, Option<String>) = conn
        .query_row("SELECT layer, content_hash FROM memory_item WHERE memory_id = ?1", [&item.memory_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or((None, None));
    if item.layer.is_empty() {
        item.layer = prev_layer.clone().unwrap_or_default();
    }
    validate(&mut item)?;
    // 观察保持观察；事实 / 经历跟着类型走；不能经保存把事实改成观察（除非人工、Dreaming）
    let was_obs = prev_layer.as_deref() == Some("observation");
    if item.layer == "observation" && !was_obs && !may_observe(&item, actor) {
        item.layer = layer_of_kind(&item.kind).into();
    } else if item.layer != "observation" {
        item.layer = layer_of_kind(&item.kind).into();
    }
    let note = hidden_note(hidden, note);
    let note = note.as_deref();
    if item.space_id.is_none() {
        item.space_id = item.project_dir.as_deref().and_then(|d| super::space::space_of_dir(conn, d));
    }
    item.updated_at = journal::now_ms();
    let hash = text::sha16(&format!("{}\n{}\n{}", item.title, item.description, item.body));
    conn.execute(
        "UPDATE memory_item SET owner=?2, writer=?3, kind=?4, title=?5, description=?6, body=?7, agent=?8, project_dir=?9, occurred_on=?10,
            updated_at=?11, last_confirmed_at=?12, valid_to=?13, status=?14, superseded_by=?15, trust=?16, review=?17, evidence_json=?18,
            links_json=?19, day_id=?20, content_hash=?21, space_id=?22, salience=?23, date_inferred=?24, verify_status=?25, verify_note=?26,
            verify_evidence_json=?27, verified_at=?28, verified_by_dream_id=?29, archived_at=?30, archive_reason=?31,
            layer=?32, valid_until=?33, refreshed_at=?34, anchors_json=?35, cold_strikes=?36 WHERE memory_id=?1",
        params![
            item.memory_id, item.owner, item.writer, item.kind, item.title, item.description, item.body, item.agent, item.project_dir,
            item.occurred_on, item.updated_at, item.last_confirmed_at, item.valid_to, item.status, item.superseded_by, item.trust,
            item.review, serde_json::to_string(&item.evidence).ok(), serde_json::to_string(&item.links).ok(), item.day_id, hash,
            item.space_id, item.salience, item.date_inferred as i64, item.verify_status, item.verify_note,
            serde_json::to_string(&item.verify_evidence).ok(), item.verified_at, item.verified_by_dream_id, item.archived_at, item.archive_reason,
            item.layer, item.valid_until, item.refreshed_at, item.anchors.as_ref().map(|v| v.to_string()), item.cold_strikes
        ],
    )
    .map_err(|e| e.to_string())?;
    fts_sync(conn, &item.memory_id).map_err(|e| e.to_string())?;
    super::entity::sync(conn, &item).map_err(|e| e.to_string())?;
    add_version(conn, &item, op, actor, note).map_err(|e| e.to_string())?;
    if prev_hash.as_deref() != Some(hash.as_str()) {
        super::observe::note_pending(conn, &item);
    }
    Ok(item)
}

/// 谁能改这条记忆：人工能改智忆记录和人工的；Agent 能改智忆记录（Agent 写入、模型生成）；模型只能改模型生成的。
/// 观察（layer = observation）只由 Dreaming 的观察整合演进或人工改（08 第四节第 2 小节）：Agent 和每小时整理都不能直接改写 / 取代
pub fn can_modify(item: &MemoryItem, actor_owner: &str, actor_is_model: bool) -> bool {
    match (item.owner.as_str(), actor_owner) {
        ("agent_native", _) => false,
        (_, "human") => true,
        _ if item.layer == "observation" => false,
        ("human", _) => false,
        ("mnemo", _) if actor_is_model => item.writer.starts_with("model:"),
        ("mnemo", _) => true,
        _ => false,
    }
}

/// 人工确认（标「准确」、手动编辑保存）：疑似过期（V0 / V2 标的 stale）撤掉，记为人工核验过。
/// 之后 V0 再看到同一批缺失的锚点，按「确认之后」只记 acked、不再降级
pub fn clear_stale_by_human(m: &mut MemoryItem, now: i64) {
    if m.verify_status == "stale" {
        m.verify_status = "verified".into();
        m.verify_note = Some(format!("人工确认准确（原疑似过期：{}）", text::truncate_chars(m.verify_note.as_deref().unwrap_or("—"), 120)));
        m.verified_at = Some(now);
    }
}

/// 硬删除一条记忆（只给整批回滚删本次 Dreaming 新建的观察用）：全文索引、实体、观察依据和待并入一起删，版本留着备查
pub fn delete_hard(conn: &Connection, id: &str) -> Result<(), String> {
    let rid: Option<i64> = conn.query_row("SELECT rowid FROM memory_item WHERE memory_id = ?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    let Some(rid) = rid else { return Ok(()) };
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM fts_memory WHERE rowid = ?1", [rid]).map_err(|e| e.to_string())?;
    for sql in [
        "DELETE FROM memory_entity WHERE memory_id = ?1",
        "DELETE FROM observation_evidence WHERE obs_id = ?1",
        "DELETE FROM observation_pending WHERE obs_id = ?1",
        "DELETE FROM memory_echo WHERE memory_id = ?1",
        "DELETE FROM memory_item WHERE memory_id = ?1",
    ] {
        tx.execute(sql, [id]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// 用新条目取代旧条目：旧的标 superseded、记 valid_to 和 superseded_by，新的链接到旧的
pub fn supersede(conn: &Connection, old_id: &str, new_id: &str, actor: &str) -> Result<(), String> {
    let Some(mut old) = get(conn, old_id)? else { return Ok(()) };
    if old.owner == "agent_native" {
        return Err("Agent 原生记忆是只读的，不能被取代".into());
    }
    old.status = "superseded".into();
    old.superseded_by = Some(new_id.to_string());
    old.valid_to = Some(journal::now_ms());
    save(conn, old, "supersede", actor, Some(new_id))?;
    if let Some(mut new) = get(conn, new_id)? {
        if !new.links.iter().any(|l| l == old_id) {
            new.links.push(old_id.to_string());
            conn.execute("UPDATE memory_item SET links_json = ?2 WHERE memory_id = ?1", params![new_id, serde_json::to_string(&new.links).ok()]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// 标注：accurate（有效）/ inaccurate（错误）/ outdated（过时）。人工直接生效；Agent 的加减可靠度、负面进待复核
pub fn annotate(conn: &Connection, id: &str, verdict: &str, actor: &str, human: bool, reason: Option<&str>) -> Result<MemoryItem, String> {
    let mut m = get(conn, id)?.ok_or_else(|| format!("没有这条记忆：{id}"))?;
    let now = journal::now_ms();
    match (verdict, human) {
        ("accurate", true) => {
            m.trust = m.trust.max(0.95);
            m.last_confirmed_at = Some(now);
            m.review = Some("confirmed".into());
            clear_stale_by_human(&mut m, now);
            super::anchor::refresh_fingerprints(conn, &mut m);
            if m.status == "rejected" {
                m.status = "active".into();
                m.valid_to = None;
            }
        }
        ("accurate", false) => {
            m.trust = (m.trust + 0.05).min(AGENT_CAP.max(m.trust));
            m.last_confirmed_at = Some(now);
            if m.verify_status == "stale" {
                m.verify_status = "verified".into();
                m.verified_at = Some(now);
                m.verify_note = Some(format!(
                    "读时核实准确（{}）",
                    reason.map(|r| text::truncate_chars(r, 120)).unwrap_or_else(|| actor.to_string())
                ));
            }
            super::anchor::refresh_fingerprints(conn, &mut m);
        }
        ("inaccurate", true) => {
            m.status = "rejected".into();
            m.trust = 0.0;
            m.valid_to = Some(now);
            m.review = Some("confirmed".into());
        }
        ("outdated", true) => {
            m.status = "superseded".into();
            m.trust = m.trust.min(0.3);
            m.valid_to = Some(now);
            m.review = Some("confirmed".into());
        }
        ("inaccurate" | "outdated", false) => {
            m.trust = m.trust.min(0.4);
            m.review = Some("pending".into());
        }
        _ => return Err("verdict 只能是 accurate / inaccurate / outdated".into()),
    }
    let note = format!("{verdict}{}", reason.map(|r| format!("：{}", text::truncate_chars(r, 300))).unwrap_or_default());
    save(conn, m, "annotate", actor, Some(&note))
}

pub fn versions(conn: &Connection, id: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn.prepare("SELECT version_id, op, actor, note, created_at, snapshot_json FROM memory_version WHERE memory_id = ?1 ORDER BY created_at DESC, rowid DESC").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([id], |r| {
            Ok(json!({ "versionId": r.get::<_, String>(0)?, "op": r.get::<_, String>(1)?, "actor": r.get::<_, String>(2)?,
                "note": r.get::<_, Option<String>>(3)?, "createdAt": r.get::<_, i64>(4)?,
                "snapshot": r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()) }))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ListFilter {
    pub since: Option<String>,
    pub until: Option<String>,
    pub owners: Vec<String>,
    pub kinds: Vec<String>,
    pub agent: Option<String>,
    pub project: Option<String>,
    /// active（默认）/ all / superseded / rejected / invalid / pending（待复核）
    pub status: Option<String>,
    pub query: Option<String>,
    /// unverified / verified / fact_mismatch / stale
    pub verify: Option<String>,
    pub space: Option<String>,
    /// 归档：exclude（默认，不列归档的）/ only（只列归档的）/ include
    pub archived: Option<String>,
    /// 使用情况：never_used（从没被取用或采用过）/ recalled_unused（常被召回却没被用过）
    pub usage: Option<String>,
    /// 只列从其他 AI 导入的（writer 以 import: 开头）
    pub imported: Option<bool>,
    /// 08 四层：fact / experience / observation
    pub layers: Vec<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// 有没有标题、描述、正文完全相同的有效记忆（导入时去重；item 要先 validate）
pub fn has_same_content(conn: &Connection, item: &MemoryItem) -> Result<bool, String> {
    let hash = text::sha16(&format!("{}\n{}\n{}", item.title, item.description, item.body));
    conn.query_row("SELECT 1 FROM memory_item WHERE content_hash = ?1 AND status = 'active' LIMIT 1", params![hash], |_| Ok(()))
        .optional()
        .map(|r| r.is_some())
        .map_err(|e| e.to_string())
}

/// 记忆列表（按日期倒序）；带 query 时在标题、描述、正文里做子串过滤
pub fn list(conn: &Connection, f: &ListFilter) -> Result<(Vec<MemoryItem>, usize), String> {
    let mut sql = format!("SELECT {COLS} FROM memory_item WHERE 1=1");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    let mut push = |cond: &str, v: Box<dyn rusqlite::ToSql>| {
        args.push(v);
        sql.push_str(&format!(" AND {}", cond.replace('?', &format!("?{}", args.len()))));
    };
    if let Some(s) = f.since.as_deref().filter(|s| !s.is_empty()) {
        push("occurred_on >= ?", Box::new(s.to_string()));
    }
    if let Some(u) = f.until.as_deref().filter(|s| !s.is_empty()) {
        push("occurred_on <= ?", Box::new(u.to_string()));
    }
    if let Some(a) = f.agent.as_deref().filter(|s| !s.is_empty()) {
        push("agent = ?", Box::new(a.to_string()));
    }
    if let Some(p) = f.project.as_deref().filter(|s| !s.is_empty()) {
        push("(project_dir = ? OR project_dir IS NULL)", Box::new(p.trim_end_matches('/').to_string()));
    }
    if let Some(v) = f.verify.as_deref().filter(|s| !s.is_empty()) {
        push("verify_status = ?", Box::new(v.to_string()));
    }
    if let Some(sp) = f.space.as_deref().filter(|s| !s.is_empty()) {
        push("space_id = ?", Box::new(sp.to_string()));
    }
    // 只列归档的时候不再按状态筛（取代 / 判错后归档的也要看得到）
    let status = if f.archived.as_deref() == Some("only") { f.status.as_deref().unwrap_or("all") } else { f.status.as_deref().unwrap_or("active") };
    match status {
        "all" => {}
        "pending" => sql.push_str(" AND review = 'pending' AND status = 'active'"),
        s => push("status = ?", Box::new(s.to_string())),
    }
    match f.archived.as_deref().unwrap_or("exclude") {
        "only" => sql.push_str(" AND archived_at IS NOT NULL"),
        "include" => {}
        _ => sql.push_str(" AND archived_at IS NULL"),
    }
    match f.usage.as_deref().unwrap_or_default() {
        "never_used" => sql.push_str(" AND NOT EXISTS (SELECT 1 FROM memory_usage u WHERE u.memory_id = memory_item.memory_id AND (u.used_count > 0 OR u.adopted_count > 0 OR u.corroborated_count > 0))"),
        "recalled_unused" => sql.push_str(&format!(" AND EXISTS (SELECT 1 FROM memory_usage u WHERE u.memory_id = memory_item.memory_id AND u.distinct_queries >= {} AND u.used_count = 0 AND u.adopted_count = 0 AND u.corroborated_count = 0)", super::usage::RECALLED_UNUSED_MIN)),
        _ => {}
    }
    let in_list = |col: &str, vals: &[String], allowed: &[&str]| -> Option<String> {
        let v: Vec<String> = vals.iter().filter(|x| allowed.contains(&x.as_str())).map(|x| format!("'{x}'")).collect();
        (!v.is_empty()).then(|| format!(" AND {col} IN ({})", v.join(",")))
    };
    if let Some(c) = in_list("owner", &f.owners, &OWNERS) {
        sql.push_str(&c);
    }
    if f.imported == Some(true) {
        sql.push_str(" AND writer LIKE 'import:%'");
    }
    if let Some(c) = in_list("kind", &f.kinds, &KINDS) {
        sql.push_str(&c);
    }
    if let Some(c) = in_list("layer", &f.layers, &LAYERS) {
        sql.push_str(&c);
    }
    sql.push_str(" ORDER BY occurred_on DESC, updated_at DESC");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
    let rows: Vec<MemoryItem> = stmt.query_map(refs.as_slice(), from_row).map_err(|e| e.to_string())?.flatten().collect();
    let rows: Vec<MemoryItem> = match f.query.as_deref().map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty()) {
        Some(q) => rows.into_iter().filter(|m| [&m.title, &m.description, &m.body, &m.memory_id].iter().any(|t| t.to_lowercase().contains(&q))).collect(),
        None => rows,
    };
    let total = rows.len();
    let offset = f.offset.unwrap_or(0);
    let limit = f.limit.unwrap_or(200).clamp(1, 2000);
    Ok((rows.into_iter().skip(offset).take(limit).collect(), total))
}

/// 各状态 / 来源的数量（记忆页顶部）
pub fn stats(conn: &Connection) -> Value {
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let mut by_owner = serde_json::Map::new();
    for o in OWNERS {
        by_owner.insert(o.into(), json!(count(&format!("SELECT COUNT(*) FROM memory_item WHERE owner = '{o}' AND status = 'active' AND archived_at IS NULL"))));
    }
    json!({
        "active": count("SELECT COUNT(*) FROM memory_item WHERE status = 'active' AND archived_at IS NULL"),
        "archived": count("SELECT COUNT(*) FROM memory_item WHERE archived_at IS NOT NULL"),
        "pending": count("SELECT COUNT(*) FROM memory_item WHERE status = 'active' AND archived_at IS NULL AND review = 'pending'"),
        "mismatches": count("SELECT COUNT(*) FROM memory_item WHERE status = 'active' AND archived_at IS NULL AND verify_status = 'fact_mismatch'"),
        "verified": count("SELECT COUNT(*) FROM memory_item WHERE status = 'active' AND archived_at IS NULL AND verify_status = 'verified'"),
        "byOwner": by_owner,
        "days": count("SELECT COUNT(*) FROM memory_day WHERE status = 'ok'"),
        "reports": count("SELECT COUNT(*) FROM memory_report"),
        "added7": count(&format!("SELECT COUNT(*) FROM memory_item WHERE status = 'active' AND archived_at IS NULL AND created_at >= {}", journal::now_ms() - 7 * 86_400_000)),
        "wikiPages": count("SELECT COUNT(*) FROM wiki_page"),
        "notes": count("SELECT COUNT(*) FROM daily_note"),
    })
}

// ─── Agent 原生记忆导入 ─────────────────────────────────────────────────────

fn map_kind(t: Option<&str>, file_kind: &str) -> &'static str {
    match t.map(|s| s.to_lowercase()).as_deref() {
        Some("user") | Some("profile") => "user",
        Some("feedback") | Some("preference") | Some("preferences") => "feedback",
        Some("reference") | Some("references") => "reference",
        Some("project") => "project",
        Some("pitfall") | Some("lesson") | Some("lessons") => "pitfall",
        Some("solution") | Some("howto") => "solution",
        _ if file_kind == "profile" => "user",
        _ => "project",
    }
}

static WIKI_LINK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\[\[([^\]\n]{1,80})\]\]").unwrap());

/// 扫描各 Agent 的记忆文件导入为「Agent 原生」记忆：内容变了才更新，文件没了标失效。返回 (新增, 更新, 失效)
pub fn import_native(conn: &Connection) -> Result<(usize, usize, usize), String> {
    let listing = crate::agent_memory::list();
    let mut seen: HashSet<String> = HashSet::new();
    let (mut added, mut updated, mut invalid) = (0, 0, 0);
    // 原生 name → memory_id（解析 [[name]] 链接用）
    let mut by_name: HashMap<(String, String), String> = HashMap::new();
    let mut pending_links: Vec<(String, String, String, Vec<String>)> = Vec::new();
    for f in listing.files.iter().filter(|f| f.kind != "index") {
        let Ok(doc) = crate::agent_memory::read(&f.path) else { continue };
        let entries: Vec<(String, String)> = if doc.entries.len() > 1 {
            doc.entries.iter().enumerate().map(|(i, e)| (format!("{}#{}", f.path, i + 1), e.clone())).collect()
        } else {
            vec![(f.path.clone(), doc.body.clone())]
        };
        let multi = entries.len() > 1;
        for (path, body) in entries {
            let body = body.trim().to_string();
            if body.is_empty() {
                continue;
            }
            seen.insert(path.clone());
            let hash = text::sha16(&format!("{}\n{}", f.title, body));
            let existing: Option<(String, Option<String>, String)> = conn
                .query_row("SELECT memory_id, native_hash, status FROM memory_item WHERE native_path = ?1", [&path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(|e| e.to_string())?;
            let raw_title = if multi { body.lines().next().unwrap_or(&f.title).trim_start_matches('#').trim() } else { f.title.as_str() };
            let title = text::truncate_chars(if raw_title.is_empty() { &f.title } else { raw_title }, 80);
            let title = if title.trim().is_empty() { "（无标题）".to_string() } else { title };
            let description = if multi { text::truncate_chars(&body.replace('\n', " "), 200) } else { f.description.clone().unwrap_or_default() };
            let today_str = today();
            let occurred = f
                .modified_at
                .map(date_of_ms)
                .map(|d| if d > today_str { today_str.clone() } else { d })
                .unwrap_or(today_str);
            let links: Vec<String> = WIKI_LINK.captures_iter(&body).map(|c| c[1].trim().to_string()).collect();
            let evidence = f.origin_session_id.as_ref().map(|s| vec![Evidence { session_id: Some(format!("{}:{s}", f.provider_id)), ..Default::default() }]).unwrap_or_default();
            let id = match existing {
                Some((id, h, status)) if h.as_deref() == Some(hash.as_str()) && status != "invalid" => id,
                Some((id, _, _)) => {
                    let Some(mut m) = get(conn, &id)? else { continue };
                    m.title = title;
                    m.description = description;
                    m.body = body.clone();
                    m.occurred_on = occurred;
                    m.status = "active".into();
                    m.valid_to = None;
                    m.superseded_by = None;
                    m.evidence = evidence;
                    if let Err(e) = save(conn, m, "native_update", &format!("native:{}", f.provider_id), None) {
                        log::warn!("更新原生记忆 {path} 失败，跳过：{e}");
                        continue;
                    }
                    conn.execute("UPDATE memory_item SET native_hash = ?2 WHERE memory_id = ?1", params![id, hash]).map_err(|e| e.to_string())?;
                    updated += 1;
                    id
                }
                None => {
                    // 宽进严出：没写日期按文件时间并标 date_inferred；没写分类的归 project 并待复核
                    let typed = f.memory_type.is_some() || f.kind == "profile";
                    let item = MemoryItem {
                        owner: "agent_native".into(),
                        writer: format!("native:{}", f.provider_id),
                        kind: map_kind(f.memory_type.as_deref(), f.kind).into(),
                        date_inferred: f.date_inferred,
                        salience: f.salience.clone().unwrap_or_else(|| "medium".into()),
                        review: (!typed || f.date_inferred).then(|| "pending".into()),
                        title,
                        description,
                        body: body.clone(),
                        agent: Some(f.provider_id.clone()),
                        project_dir: f.project_dir.clone(),
                        occurred_on: occurred,
                        trust: TRUST_NATIVE,
                        native_path: Some(path.clone()),
                        evidence,
                        ..Default::default()
                    };
                    let m = match insert(conn, item, &format!("native:{}", f.provider_id)) {
                        Ok(m) => m,
                        Err(e) => {
                            log::warn!("导入原生记忆 {path} 失败，跳过：{e}");
                            continue;
                        }
                    };
                    conn.execute("UPDATE memory_item SET native_hash = ?2 WHERE memory_id = ?1", params![m.memory_id, hash]).map_err(|e| e.to_string())?;
                    added += 1;
                    m.memory_id
                }
            };
            let stem = std::path::Path::new(&f.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            for name in [stem, f.title.clone()] {
                by_name.insert((f.provider_id.clone(), name.to_lowercase()), id.clone());
            }
            if !links.is_empty() {
                pending_links.push((id, f.provider_id.clone(), path, links));
            }
        }
    }
    // [[name]] → 同一 Agent 里的记忆
    for (id, agent, _, names) in pending_links {
        let ids: Vec<String> = names.iter().filter_map(|n| by_name.get(&(agent.clone(), n.to_lowercase())).cloned()).filter(|x| x != &id).collect();
        if !ids.is_empty() {
            conn.execute("UPDATE memory_item SET links_json = ?2 WHERE memory_id = ?1", params![id, serde_json::to_string(&ids).ok()]).map_err(|e| e.to_string())?;
        }
    }
    // 文件没了：失效（只处理还能读到记忆目录的 Agent，目录整个读不到时不动）
    let present_agents: HashSet<&str> = listing.files.iter().map(|f| f.provider_id.as_str()).collect();
    let rows: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn.prepare("SELECT memory_id, native_path, agent FROM memory_item WHERE owner = 'agent_native' AND status = 'active'").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for (id, path, agent) in rows {
        if seen.contains(&path) || !agent.as_deref().is_some_and(|a| present_agents.contains(a)) {
            continue;
        }
        if let Some(mut m) = get(conn, &id)? {
            m.status = "invalid".into();
            m.valid_to = Some(journal::now_ms());
            save(conn, m, "native_removed", "native", Some("原文件已删除"))?;
            invalid += 1;
        }
    }
    Ok((added, updated, invalid))
}

// ─── 日摘要、周报、召回记录 ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    pub day_id: String,
    pub date: String,
    pub agent: String,
    pub summary: Option<String>,
    pub session_count: i64,
    pub segment_count: i64,
    pub input_hash: Option<String>,
    pub model: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub status: String,
    pub error: Option<String>,
    pub provisional: bool,
    pub updated_at: i64,
}

fn day_row(r: &Row) -> rusqlite::Result<Day> {
    Ok(Day {
        day_id: r.get(0)?,
        date: r.get(1)?,
        agent: r.get(2)?,
        summary: r.get(3)?,
        session_count: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
        segment_count: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
        input_hash: r.get(6)?,
        model: r.get(7)?,
        tokens_in: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
        tokens_out: r.get::<_, Option<i64>>(9)?.unwrap_or(0),
        status: r.get(10)?,
        error: r.get(11)?,
        provisional: r.get::<_, i64>(12)? != 0,
        updated_at: r.get(13)?,
    })
}

const DAY_COLS: &str = "day_id, date, agent, summary, session_count, segment_count, input_hash, model, tokens_in, tokens_out, status, error, provisional, updated_at";

pub fn day_id(date: &str, agent: &str) -> String {
    format!("d_{date}_{agent}")
}

pub fn get_day(conn: &Connection, date: &str, agent: &str) -> Result<Option<Day>, String> {
    conn.query_row(&format!("SELECT {DAY_COLS} FROM memory_day WHERE day_id = ?1"), [day_id(date, agent)], day_row).optional().map_err(|e| e.to_string())
}

pub fn days_between(conn: &Connection, since: &str, until: &str) -> Result<Vec<Day>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {DAY_COLS} FROM memory_day WHERE date >= ?1 AND date <= ?2 ORDER BY date DESC, agent")).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![since, until], day_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn save_day(conn: &Connection, d: &Day) -> Result<(), String> {
    let now = journal::now_ms();
    conn.execute(
        "INSERT INTO memory_day (day_id, date, agent, summary, session_count, segment_count, input_hash, model, tokens_in, tokens_out, status, error, provisional, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?14)
         ON CONFLICT(day_id) DO UPDATE SET summary=excluded.summary, session_count=excluded.session_count, segment_count=excluded.segment_count,
            input_hash=excluded.input_hash, model=excluded.model, tokens_in=excluded.tokens_in, tokens_out=excluded.tokens_out,
            status=excluded.status, error=excluded.error, provisional=excluded.provisional, updated_at=excluded.updated_at",
        params![day_id(&d.date, &d.agent), d.date, d.agent, d.summary, d.session_count, d.segment_count, d.input_hash, d.model, d.tokens_in, d.tokens_out, d.status, d.error, d.provisional as i64, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 一份生成好的报告
pub struct NewReport<'a> {
    pub kind: &'a str,
    pub style: &'a str,
    pub title: &'a str,
    pub start: &'a str,
    pub end: &'a str,
    pub agents: &'a [String],
    pub projects: &'a [String],
    pub note: &'a str,
    pub content: &'a str,
    pub model: &'a str,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

pub fn save_report(conn: &Connection, r: &NewReport) -> Result<Value, String> {
    let id = journal::new_id("r_");
    conn.execute(
        "INSERT INTO memory_report (report_id, kind, style, title, period_start, period_end, agents_json, content, model, tokens_in, tokens_out, created_at, projects_json, note) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![id, r.kind, r.style, r.title, r.start, r.end, serde_json::to_string(r.agents).ok(), r.content, r.model, r.tokens_in as i64, r.tokens_out as i64, journal::now_ms(),
            serde_json::to_string(r.projects).ok(), (!r.note.trim().is_empty()).then_some(r.note)],
    )
    .map_err(|e| e.to_string())?;
    Ok(reports(conn)?.into_iter().find(|x| x["reportId"] == id).unwrap_or(Value::Null))
}

pub fn reports(conn: &Connection) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT report_id, period_start, period_end, agents_json, content, model, tokens_in, tokens_out, created_at, kind, style, title, projects_json, note FROM memory_report ORDER BY created_at DESC LIMIT 200")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let start: String = r.get(1)?;
            let end: String = r.get(2)?;
            Ok(json!({ "reportId": r.get::<_, String>(0)?, "periodStart": start.clone(), "periodEnd": end.clone(),
                "agents": r.get::<_, Option<String>>(3)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(json!([])),
                "content": r.get::<_, String>(4)?, "model": r.get::<_, Option<String>>(5)?, "tokensIn": r.get::<_, Option<i64>>(6)?,
                "tokensOut": r.get::<_, Option<i64>>(7)?, "createdAt": r.get::<_, i64>(8)?,
                "kind": r.get::<_, String>(9)?, "style": r.get::<_, String>(10)?,
                "title": r.get::<_, Option<String>>(11)?.unwrap_or_else(|| format!("周报 {start} ～ {end}")),
                "projects": r.get::<_, Option<String>>(12)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(json!([])),
                "note": r.get::<_, Option<String>>(13)? }))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// 删掉超过留存天数的报告；`days == 0` 不删。返回删了几份
pub fn purge_reports(conn: &Connection, days: u32) -> usize {
    if days == 0 {
        return 0;
    }
    let cutoff = journal::now_ms() - days as i64 * 86_400_000;
    conn.execute("DELETE FROM memory_report WHERE created_at < ?1", [cutoff]).unwrap_or(0)
}

pub fn delete_report(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM memory_report WHERE report_id = ?1", [id]).map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn log_recall(conn: &Connection, agent: &str, session: Option<&str>, cwd: Option<&str>, prompt: &str, hits: &Value, injected: usize, latency: u64, status: &str, note: Option<&str>) {
    let _ = conn.execute(
        "INSERT INTO recall_log (log_id, agent, session_id, cwd, prompt, hits_json, injected_chars, latency_ms, status, note, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![journal::new_id("l_"), agent, session, cwd, text::truncate_chars(prompt, 300), hits.to_string(), injected as i64, latency as i64, status, note, journal::now_ms()],
    );
    // 只留最近 2000 条
    let _ = conn.execute("DELETE FROM recall_log WHERE log_id IN (SELECT log_id FROM recall_log ORDER BY created_at DESC LIMIT -1 OFFSET 2000)", []);
}

/// 这个会话已经注入过首轮内容了吗（会话启动时注入过，或某次提问真正注入过）。
/// 只看 start / ok：提问太短被跳过的不算，否则首句很短的会话再也拿不到空间规则和契约
pub fn session_primed(conn: &Connection, agent: &str, session: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM recall_log WHERE agent = ?1 AND session_id = ?2 AND status IN ('ok', 'start'))",
        params![agent, session],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .unwrap_or(false)
}

/// 同一会话的同一句提问是否已经处理过（每次调用模型前都触发的 hook 用它去重）
pub fn prompt_seen(conn: &Connection, agent: &str, session: &str, prompt: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM recall_log WHERE agent = ?1 AND session_id = ?2 AND prompt = ?3 AND status <> 'start')",
        params![agent, session, text::truncate_chars(prompt, 300)],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .unwrap_or(false)
}

pub fn recall_logs(conn: &Connection, agent: Option<&str>, limit: usize) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT log_id, agent, session_id, cwd, prompt, hits_json, injected_chars, latency_ms, status, note, created_at FROM recall_log WHERE (?1 IS NULL OR agent = ?1) ORDER BY created_at DESC LIMIT ?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![agent, limit as i64], |r| {
            Ok(json!({ "logId": r.get::<_, String>(0)?, "agent": r.get::<_, String>(1)?, "sessionId": r.get::<_, Option<String>>(2)?,
                "cwd": r.get::<_, Option<String>>(3)?, "prompt": r.get::<_, Option<String>>(4)?,
                "hits": r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(json!([])),
                "injectedChars": r.get::<_, Option<i64>>(6)?, "latencyMs": r.get::<_, Option<i64>>(7)?, "status": r.get::<_, String>(8)?,
                "note": r.get::<_, Option<String>>(9)?, "createdAt": r.get::<_, i64>(10)? }))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

#[cfg(test)]
pub fn test_conn() -> Connection {
    let dir = tempfile::tempdir().unwrap().keep();
    let conn = journal::open_at(&dir.join("mnemo.db")).unwrap();
    ensure_schema(&conn).unwrap();
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, owner: &str, writer: &str) -> MemoryItem {
        MemoryItem { owner: owner.into(), writer: writer.into(), kind: "project".into(), title: title.into(), description: format!("{title}的描述"), body: "Why: 测试".into(), trust: TRUST_MODEL, ..Default::default() }
    }

    #[test]
    fn insert_update_supersede_and_versions() {
        let conn = test_conn();
        let a = insert(&conn, item("登录超时重试", "mnemo", "model:x/y"), "test").unwrap();
        assert_eq!(a.occurred_on, today(), "没给日期时取今天");
        assert_eq!(a.status, "active");
        let b = insert(&conn, item("登录超时改成指数退避", "mnemo", "agent:claude"), "test").unwrap();
        supersede(&conn, &a.memory_id, &b.memory_id, "test").unwrap();
        let a2 = get(&conn, &a.memory_id).unwrap().unwrap();
        assert_eq!(a2.status, "superseded");
        assert_eq!(a2.superseded_by.as_deref(), Some(b.memory_id.as_str()));
        assert!(get(&conn, &b.memory_id).unwrap().unwrap().links.contains(&a.memory_id));
        assert_eq!(versions(&conn, &a.memory_id).unwrap().len(), 2);
        let (rows, total) = list(&conn, &ListFilter::default()).unwrap();
        assert_eq!(total, 1, "默认只列有效的");
        assert_eq!(rows[0].memory_id, b.memory_id);
    }

    #[test]
    fn imported_filter_and_same_content() {
        let conn = test_conn();
        let mut a = item("回答用简体中文", "human", "import:chatgpt");
        validate(&mut a).unwrap();
        assert!(!has_same_content(&conn, &a).unwrap());
        insert(&conn, a.clone(), "import:chatgpt").unwrap();
        insert(&conn, item("手写的", "human", "human"), "human").unwrap();
        assert!(has_same_content(&conn, &a).unwrap(), "同样内容再导入要跳过");
        let (rows, total) = list(&conn, &ListFilter { imported: Some(true), ..Default::default() }).unwrap();
        assert_eq!(total, 1);
        assert_eq!(rows[0].writer, "import:chatgpt");
        assert_eq!(super::super::recall::source_label(&rows[0]), "导入·ChatGPT");
    }

    #[test]
    fn stats_skip_archived_and_recalled_unused_matches_demotion() {
        let conn = test_conn();
        let a = insert(&conn, item("会被归档的", "mnemo", "model:x/y"), "test").unwrap();
        let b = insert(&conn, item("留着的", "mnemo", "model:x/y"), "test").unwrap();
        conn.execute("UPDATE memory_item SET verify_status = 'fact_mismatch' WHERE memory_id = ?1", [&a.memory_id]).unwrap();
        super::super::hygiene::archive(&conn, &a.memory_id, "测试", "test").unwrap();
        let s = stats(&conn);
        assert_eq!(s["active"], 1);
        assert_eq!(s["byOwner"]["mnemo"], 1, "归档的不算进来源");
        assert_eq!(s["mismatches"], 0);
        assert_eq!(s["added7"], 1);
        // 4 个不同问法还不算「常被召回没被用过」，5 个才算（和降权门槛一致）
        conn.execute("INSERT INTO memory_usage (memory_id, distinct_queries, updated_at) VALUES (?1, 4, 0)", [&b.memory_id]).unwrap();
        let f = ListFilter { usage: Some("recalled_unused".into()), ..Default::default() };
        assert_eq!(list(&conn, &f).unwrap().1, 0);
        conn.execute("UPDATE memory_usage SET distinct_queries = 5 WHERE memory_id = ?1", [&b.memory_id]).unwrap();
        assert_eq!(list(&conn, &f).unwrap().1, 1);
    }

    #[test]
    fn layers_by_kind_and_only_dream_or_human_make_observations() {
        let conn = test_conn();
        let mut pit = item("构建踩坑", "mnemo", "agent:claude");
        pit.kind = "pitfall".into();
        assert_eq!(insert(&conn, pit, "agent:claude").unwrap().layer, "experience");
        assert_eq!(insert(&conn, item("项目约定", "mnemo", "agent:claude"), "agent:claude").unwrap().layer, "fact");
        // Agent 写不出观察
        let mut fake = item("自称观察", "mnemo", "agent:claude");
        fake.layer = "observation".into();
        let fake = insert(&conn, fake, "agent:claude").unwrap();
        assert_eq!(fake.layer, "fact");
        // 保存时也不能改成观察
        let mut f2 = fake.clone();
        f2.layer = "observation".into();
        assert_eq!(save(&conn, f2, "update", "agent:claude", None).unwrap().layer, "fact");
        // Dreaming 能生成观察；之后改类型、空 layer 保存都还是观察
        let mut obs = item("观察结论", "mnemo", "model:x");
        obs.layer = "observation".into();
        let obs = insert(&conn, obs, "dream:dr_1").unwrap();
        assert_eq!(obs.layer, "observation");
        let mut o2 = obs.clone();
        o2.layer = String::new();
        o2.kind = "pitfall".into();
        assert_eq!(save(&conn, o2, "consolidate", "dream:dr_1", None).unwrap().layer, "observation");
        // 事实改类型跟着变层
        let mut k = fake.clone();
        k.kind = "solution".into();
        assert_eq!(save(&conn, k, "edit", "human", None).unwrap().layer, "experience");
        // 实体跟着写入
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM memory_entity WHERE memory_id = ?1", [&obs.memory_id], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "没有实体的不写");
        let mut e = item("改 store.rs 的 COLS", "mnemo", "agent:claude");
        e.body = "`gate::corroborate` 要看回声".into();
        let e = insert(&conn, e, "agent:claude").unwrap();
        let ents: Vec<String> = conn.prepare("SELECT entity FROM memory_entity WHERE memory_id = ?1 ORDER BY entity").unwrap().query_map([&e.memory_id], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(ents, vec!["gate::corroborate".to_string(), "store.rs".to_string()]);
    }

    #[test]
    fn layer_backfill_fills_only_empty_rows() {
        let dir = tempfile::tempdir().unwrap().keep();
        let conn = journal::open_at(&dir.join("mnemo.db")).unwrap();
        ensure_schema(&conn).unwrap();
        // 模拟升级前：没有 layer 列的旧库
        conn.execute_batch("DROP INDEX memory_layer_idx; ALTER TABLE memory_item DROP COLUMN layer").unwrap();
        conn.execute_batch(
            "INSERT INTO memory_item (memory_id, owner, writer, kind, title, description, occurred_on, created_at, updated_at, trust)
             VALUES ('m_0000000001', 'mnemo', 'agent:x', 'pitfall', 't', 'd', '2026-01-01', 0, 0, 0.7),
                    ('m_0000000002', 'mnemo', 'agent:x', 'user', 't', 'd', '2026-01-01', 0, 0, 0.7)",
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(get(&conn, "m_0000000001").unwrap().unwrap().layer, "experience");
        assert_eq!(get(&conn, "m_0000000002").unwrap().unwrap().layer, "fact");
        // 已有的层不按 kind 重算（观察不会被改回事实）
        conn.execute("UPDATE memory_item SET layer = 'observation' WHERE memory_id = 'm_0000000002'", []).unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(get(&conn, "m_0000000002").unwrap().unwrap().layer, "observation");
        // 加列以后旧版本写进来的空层行，下次打开补上
        conn.execute_batch(
            "INSERT INTO memory_item (memory_id, owner, writer, kind, title, description, occurred_on, created_at, updated_at, trust, layer)
             VALUES ('m_0000000003', 'mnemo', 'model:x', 'solution', 't', 'd', '2026-01-01', 0, 0, 0.7, NULL)",
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(get(&conn, "m_0000000003").unwrap().unwrap().layer, "experience");
    }

    #[test]
    fn valid_until_accepts_future_dates() {
        let mut m = item("临时方案", "mnemo", "agent:claude");
        m.valid_until = Some("2099-01-31".into());
        validate(&mut m).unwrap();
        assert_eq!(m.valid_until.as_deref(), Some("2099-01-31"));
        m.valid_until = Some(" ".into());
        validate(&mut m).unwrap();
        assert!(m.valid_until.is_none());
        m.valid_until = Some("下周五".into());
        assert!(validate(&mut m).is_err());
    }

    #[test]
    fn validates_dates_and_kinds() {
        assert!(normalize_date("2026-13-01").is_err());
        assert!(normalize_date("2999-01-01").is_err());
        assert_eq!(normalize_date(" 2026-01-02 ").unwrap(), "2026-01-02");
        let conn = test_conn();
        let mut bad = item("x", "human", "human");
        bad.kind = "random".into();
        assert!(insert(&conn, bad, "t").is_err());
    }

    #[test]
    fn permissions_by_source() {
        let model = item("a", "mnemo", "model:p/m");
        let agent = item("a", "mnemo", "agent:codex");
        let human = item("a", "human", "human");
        let native = item("a", "agent_native", "native:claude");
        assert!(can_modify(&model, "mnemo", true));
        assert!(!can_modify(&agent, "mnemo", true), "模型不能改 Agent 写入的");
        assert!(can_modify(&agent, "mnemo", false));
        assert!(!can_modify(&human, "mnemo", false));
        assert!(can_modify(&human, "human", false));
        assert!(!can_modify(&native, "human", false), "原生记忆只读");
    }

    #[test]
    fn secrets_guard_by_actor() {
        let conn = test_conn();
        let mut a = item("配置", "mnemo", "agent:claude");
        a.body = "数据库密码：abcd1234".into();
        let a = insert(&conn, a, "agent:claude").unwrap();
        assert!(!a.body.contains("abcd1234"), "Agent 写入要打码：{}", a.body);
        // 人工编辑智忆的记忆、在界面确认「仍然保存」：不再打码
        let mut e = a.clone();
        e.body = "数据库密码：abcd1234".into();
        let e = save(&conn, e, "edit", "human", None).unwrap();
        assert!(e.body.contains("abcd1234"), "{}", e.body);
        // 正文超过 8000 字被截掉 END 的私钥照样拒绝
        let mut k = item("长文", "mnemo", "agent:claude");
        k.body = format!("{}\n-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----", "说明".repeat(3000), "A".repeat(4000));
        assert!(insert(&conn, k, "agent:claude").unwrap_err().contains("私钥"));
        // 令牌正好跨在 8000 字截断处：先查密钥再截断，前半段不能漏进库里
        let mut t = item("长文", "mnemo", "agent:claude");
        t.body = format!("{} ghp_{}", "x".repeat(7990), "A".repeat(36));
        let t = insert(&conn, t, "agent:claude").unwrap();
        assert!(!t.body.contains("ghp_"), "{}", &t.body[7980..]);
        // 私钥在第 8000 字之后：以前随截断丢掉、保存成功，现在拒绝
        let mut late = item("长文", "mnemo", "agent:claude");
        late.body = format!("{}\n-----BEGIN RSA PRIVATE KEY-----\nAAAA", "y".repeat(8100));
        assert!(insert(&conn, late, "agent:claude").unwrap_err().contains("私钥"));
    }

    #[test]
    fn kept_secrets_survive_non_human_saves() {
        let conn = test_conn();
        let a = insert(&conn, item("配置", "mnemo", "agent:claude"), "agent:claude").unwrap();
        // 人工编辑、确认保留密钥
        let mut e = a.clone();
        e.body = "数据库密码：abcd1234".into();
        let e = save(&conn, e, "edit", "human", Some(KEEP_SECRETS_NOTE)).unwrap();
        assert!(secrets_kept(&conn, &e.memory_id));
        // Dreaming 核验一次 save：不再打码
        let v = save(&conn, e.clone(), "verify", "dream:dr_1", None).unwrap();
        assert!(v.body.contains("abcd1234"), "{}", v.body);
        // 人工之后又改了一次、没再确认：恢复打码
        let mut h = v.clone();
        h.title = "配置（改）".into();
        save(&conn, h, "edit", "human", None).unwrap();
        assert!(!secrets_kept(&conn, &e.memory_id));
        let d = save(&conn, get(&conn, &e.memory_id).unwrap().unwrap(), "verify", "dream:dr_2", None).unwrap();
        assert!(!d.body.contains("abcd1234"), "{}", d.body);
    }

    #[test]
    fn annotations_adjust_trust() {
        let conn = test_conn();
        let m = insert(&conn, item("x", "mnemo", "model:p/m"), "t").unwrap();
        let m = annotate(&conn, &m.memory_id, "accurate", "agent:claude", false, None).unwrap();
        assert!(m.trust > TRUST_MODEL && m.last_confirmed_at.is_some());
        let m = annotate(&conn, &m.memory_id, "outdated", "agent:claude", false, Some("改过了")).unwrap();
        assert_eq!(m.review.as_deref(), Some("pending"));
        assert!(m.trust <= 0.4);
        let m = annotate(&conn, &m.memory_id, "inaccurate", "human", true, None).unwrap();
        assert_eq!(m.status, "rejected");
    }
}
