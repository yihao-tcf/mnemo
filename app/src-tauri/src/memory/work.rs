//! 主动层的数据（09 第六节）：
//!
//! | 表 | 内容 |
//! | --- | --- |
//! | `work_thread` | 事：一件跨会话、跨 Agent 的事情（进行中 / 等你 / 停了 / 做完 / 不做了；长任务 = 跨 ≥3 个不同日期） |
//! | `work_loop` | 打开的问题：等你拍板（ask）/ 答应过的事（promise），必须带原话证据 |
//! | `work_event` | 事的时间线和所有变化（每格一次会话；状态、合并、改名、反馈），带前后快照，可撤销 |
//! | `work_card` | 卡片：需要你 / 建议；`dedupe_key` = 类型 + 对象 + 状态指纹，状态没变就不再出 |
//! | `work_run` | 每次主动运行一条（Grok Bot 的教训：后台做了什么必须看得见），进动态的「后台」 |
//!
//! 每小时整理搭车（同一次请求，不加调用）：`prompt_context` 把这批会话涉及项目里没收口的事和打开的问题送给模型，
//! `apply_daily` 解析模型返回的 `sessions[].thread` 和 `work` 块，程序端校验（ID 只认送进去的、证据只认这批的片段、
//! 新开的事先和同空间没收口的事比标题、你改过的字段不覆盖、文字过密钥扫描）。
//!
//! ID 前缀：事 `wt_`、问题 `wl_`、事件 `we_`、卡片 `wc_`、运行 `wr_`（`t_` 已被检索链路占用）。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::retrieval::{journal, text};

pub const DAY: i64 = 86_400_000;
pub const HOUR: i64 = 3_600_000;
/// 每批最多新开几件事、几个打开的问题（09 第七节第 1 小节）
const MAX_NEW_THREADS: usize = 3;
const MAX_NEW_LOOPS: usize = 5;
/// 送给模型的清单上限
const PROMPT_THREADS: usize = 30;
const PROMPT_LOOPS: usize = 20;

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_thread (
             thread_id TEXT PRIMARY KEY, space_id TEXT, project_dir TEXT,
             title TEXT NOT NULL, progress TEXT, next_step TEXT, blocker TEXT,
             status TEXT NOT NULL,                     -- active|waiting|idle|done|dropped
             horizon TEXT NOT NULL DEFAULT 'short',    -- short|long（规则算：跨 ≥3 天）
             agents_json TEXT, sessions INTEGER NOT NULL DEFAULT 0, days INTEGER NOT NULL DEFAULT 0,
             memory_ids_json TEXT, doc_anchor TEXT,
             user_locked TEXT,                         -- 你改过的字段（逗号分隔），模型不再覆盖
             merged_into TEXT,
             first_seen_at INTEGER NOT NULL, last_touched_at INTEGER NOT NULL,
             closed_at INTEGER, closed_by TEXT, close_note TEXT,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS work_thread_open ON work_thread(project_dir, status, last_touched_at DESC);
         CREATE TABLE IF NOT EXISTS work_loop (
             loop_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL,
             kind TEXT NOT NULL,                       -- ask|promise
             text TEXT NOT NULL, who TEXT NOT NULL,    -- user | agent:<id>
             due_on TEXT,
             status TEXT NOT NULL DEFAULT 'open',      -- open|answered|done|dropped|expired
             evidence_json TEXT NOT NULL,              -- [{seg, session, quote}]，必须有
             seen_at INTEGER,                          -- 原话那段会话的结束时间（2 小时没回应从这里算）
             created_at INTEGER NOT NULL, resolved_at INTEGER, resolved_by TEXT
         );
         CREATE INDEX IF NOT EXISTS work_loop_thread ON work_loop(thread_id, status);
         CREATE TABLE IF NOT EXISTS work_event (
             event_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, at INTEGER NOT NULL,
             kind TEXT NOT NULL,                       -- touch|loop|status|merge|rename|feedback|summary|undo
             actor TEXT NOT NULL,                      -- mnemo:daily|mnemo:rule|mnemo:dream|mnemo:backfill|human
             session_id TEXT, activity_id TEXT,
             text TEXT, before_json TEXT, after_json TEXT, evidence_json TEXT,
             undone_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS work_event_thread ON work_event(thread_id, at DESC);
         CREATE INDEX IF NOT EXISTS work_event_session ON work_event(session_id);
         CREATE TABLE IF NOT EXISTS work_card (
             card_id TEXT PRIMARY KEY,
             grp TEXT NOT NULL,                        -- needs_you|idea
             kind TEXT NOT NULL, thread_id TEXT, loop_id TEXT,
             title TEXT NOT NULL, reason TEXT NOT NULL, evidence_json TEXT,
             actions_json TEXT,
             score INTEGER NOT NULL,
             dedupe_key TEXT NOT NULL UNIQUE,
             status TEXT NOT NULL DEFAULT 'pending',   -- pending|acted|dismissed|muted|expired
             feedback TEXT,                            -- more|not_interested|up|down
             delivered_json TEXT,
             created_at INTEGER NOT NULL, resolved_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS work_card_status ON work_card(grp, status, score DESC);
         CREATE TABLE IF NOT EXISTS work_run (
             run_id TEXT PRIMARY KEY, at INTEGER NOT NULL,
             trigger TEXT NOT NULL,                    -- hourly|rules|dream|brief|push|backfill|instant
             read_json TEXT, produced_json TEXT,
             tokens_in INTEGER, tokens_out INTEGER, status TEXT NOT NULL, error TEXT
         );
         CREATE INDEX IF NOT EXISTS work_run_at ON work_run(at DESC);",
    )
}

// ─── 事 ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Thread {
    pub thread_id: String,
    pub space_id: Option<String>,
    pub project_dir: Option<String>,
    pub title: String,
    pub progress: Option<String>,
    pub next_step: Option<String>,
    pub blocker: Option<String>,
    pub status: String,
    pub horizon: String,
    /// Agent → 参与次数
    pub agents: HashMap<String, i64>,
    pub sessions: i64,
    pub days: i64,
    pub memory_ids: Vec<String>,
    pub doc_anchor: Option<String>,
    /// 你改过的字段：title / status / progress / next_step / blocker
    pub user_locked: Vec<String>,
    pub merged_into: Option<String>,
    pub first_seen_at: i64,
    pub last_touched_at: i64,
    pub closed_at: Option<i64>,
    pub closed_by: Option<String>,
    pub close_note: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Thread {
    pub fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "active" | "waiting" | "idle") && self.merged_into.is_none()
    }
    pub fn locked(&self, field: &str) -> bool {
        self.user_locked.iter().any(|f| f == field)
    }
    pub fn lock(&mut self, field: &str) {
        if !self.locked(field) {
            self.user_locked.push(field.to_string());
        }
    }
}

const THREAD_COLS: &str = "thread_id, space_id, project_dir, title, progress, next_step, blocker, status, horizon, agents_json, sessions, days,
    memory_ids_json, doc_anchor, user_locked, merged_into, first_seen_at, last_touched_at, closed_at, closed_by, close_note, created_at, updated_at";

fn thread_row(r: &Row) -> rusqlite::Result<Thread> {
    let locked: Option<String> = r.get(14)?;
    Ok(Thread {
        thread_id: r.get(0)?,
        space_id: r.get(1)?,
        project_dir: r.get(2)?,
        title: r.get(3)?,
        progress: r.get(4)?,
        next_step: r.get(5)?,
        blocker: r.get(6)?,
        status: r.get(7)?,
        horizon: r.get(8)?,
        agents: r.get::<_, Option<String>>(9)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        sessions: r.get(10)?,
        days: r.get(11)?,
        memory_ids: r.get::<_, Option<String>>(12)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        doc_anchor: r.get(13)?,
        user_locked: locked.map(|s| s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
        merged_into: r.get(15)?,
        first_seen_at: r.get(16)?,
        last_touched_at: r.get(17)?,
        closed_at: r.get(18)?,
        closed_by: r.get(19)?,
        close_note: r.get(20)?,
        created_at: r.get(21)?,
        updated_at: r.get(22)?,
    })
}

pub fn get_thread(conn: &Connection, id: &str) -> Result<Option<Thread>, String> {
    conn.query_row(&format!("SELECT {THREAD_COLS} FROM work_thread WHERE thread_id = ?1"), [id], thread_row).optional().map_err(|e| e.to_string())
}

/// 合并过的事跟到最终那件上
pub fn resolve_merged(conn: &Connection, id: &str) -> Result<Option<Thread>, String> {
    let mut cur = get_thread(conn, id)?;
    for _ in 0..8 {
        match cur.as_ref().and_then(|t| t.merged_into.clone()) {
            Some(next) => cur = get_thread(conn, &next)?,
            None => break,
        }
    }
    Ok(cur)
}

/// 按条件列事（`cond` 是 WHERE 子句）
pub fn threads_where(conn: &Connection, cond: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Thread>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {THREAD_COLS} FROM work_thread WHERE {cond}")).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(args, thread_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// 没收口的事（新的在前）
pub fn open_threads(conn: &Connection) -> Result<Vec<Thread>, String> {
    threads_where(conn, "status IN ('active','waiting','idle') AND merged_into IS NULL ORDER BY last_touched_at DESC", &[])
}

pub fn save_thread(conn: &Connection, t: &Thread) -> Result<(), String> {
    conn.execute(
        &format!("INSERT OR REPLACE INTO work_thread ({THREAD_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)"),
        params![
            t.thread_id,
            t.space_id,
            t.project_dir,
            t.title,
            t.progress,
            t.next_step,
            t.blocker,
            t.status,
            t.horizon,
            serde_json::to_string(&t.agents).unwrap_or_default(),
            t.sessions,
            t.days,
            serde_json::to_string(&t.memory_ids).unwrap_or_default(),
            t.doc_anchor,
            (!t.user_locked.is_empty()).then(|| t.user_locked.join(",")),
            t.merged_into,
            t.first_seen_at,
            t.last_touched_at,
            t.closed_at,
            t.closed_by,
            t.close_note,
            t.created_at,
            t.updated_at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 新开一件事
pub fn create_thread(conn: &Connection, title: &str, project_dir: Option<&str>, at: i64) -> Result<Thread, String> {
    let now = journal::now_ms();
    let space_id = project_dir.and_then(|d| super::space::space_of_dir(conn, d));
    let t = Thread {
        thread_id: journal::new_id("wt_"),
        space_id,
        project_dir: project_dir.map(str::to_string),
        title: clean(title, 40),
        status: "active".into(),
        horizon: "short".into(),
        first_seen_at: at,
        last_touched_at: at,
        created_at: now,
        updated_at: now,
        ..Default::default()
    };
    save_thread(conn, &t)?;
    Ok(t)
}

/// 去掉换行、截断、过密钥扫描（模型给的文字存库前都走这里）
pub fn clean(s: &str, max: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    text::truncate_chars(&text::secret_scan(one.trim()).cleaned, max)
}

fn clean_opt(v: &Value, max: usize) -> Option<String> {
    v.as_str().map(|s| clean(s, max)).filter(|s| !s.is_empty())
}

/// 两个标题是不是说的同一件事：一方包含另一方，或分词重合度够高（新开的事并到旧的上面用）
pub fn similar_title(a: &str, b: &str) -> bool {
    let na: String = a.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    let nb: String = b.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb || (na.chars().count().min(nb.chars().count()) >= 4 && (na.contains(&nb) || nb.contains(&na))) {
        return true;
    }
    let ta: HashSet<String> = text::token_set(a).into_iter().filter(|t| !text::is_stopword(t)).collect();
    let tb: HashSet<String> = text::token_set(b).into_iter().filter(|t| !text::is_stopword(t)).collect();
    if text::jaccard(&ta, &tb) >= 0.5 {
        return true;
    }
    // 中文短标题分词常常切得不一样：再比字的二元组
    let bigrams = |s: &str| -> HashSet<(char, char)> {
        let cs: Vec<char> = s.chars().collect();
        cs.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (ba, bb) = (bigrams(&na), bigrams(&nb));
    if ba.is_empty() || bb.is_empty() {
        return false;
    }
    let inter = ba.intersection(&bb).count() as f64;
    2.0 * inter / (ba.len() + bb.len()) as f64 >= 0.6
}

/// 两段话的重合度：字的二元组重合数 / 较短一方的二元组数（「定位为默认坐标覆盖真实坐标」和「定位为资管无坐标时默认坐标覆盖」约 0.6）
pub fn overlap(a: &str, b: &str) -> f64 {
    let grams = |s: &str| -> HashSet<(char, char)> {
        let cs: Vec<char> = s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
        cs.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (x, y) = (grams(a), grams(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    x.intersection(&y).count() as f64 / x.len().min(y.len()) as f64
}

fn same_place(t: &Thread, space_id: Option<&str>, project_dir: Option<&str>) -> bool {
    match (space_id, t.space_id.as_deref()) {
        (Some(a), Some(b)) => a == b,
        _ => t.project_dir.as_deref() == project_dir,
    }
}

/// 同一空间（或同一目录）里标题相近、没收口的事
pub fn similar_open(conn: &Connection, title: &str, space_id: Option<&str>, project_dir: Option<&str>) -> Result<Option<Thread>, String> {
    Ok(open_threads(conn)?.into_iter().find(|t| same_place(t, space_id, project_dir) && similar_title(&t.title, title)))
}

/// 同一空间里 30 天内收口（做完 / 不做了）、标题相近的事：新会话明确重新提起时重新打开它（09 第九节），不另开一件
pub fn similar_closed(conn: &Connection, title: &str, space_id: Option<&str>, project_dir: Option<&str>) -> Result<Option<Thread>, String> {
    let since = journal::now_ms() - 30 * DAY;
    Ok(threads_where(conn, "status IN ('done','dropped') AND merged_into IS NULL AND closed_at >= ?1 ORDER BY closed_at DESC", &[&since])?
        .into_iter()
        .find(|t| same_place(t, space_id, project_dir) && similar_title(&t.title, title)))
}

/// 目录范围（08 第九节，和 `connector::Scope` 同一套判定）：排除目录 / 白名单外项目里的事。
/// 整理时已经跳过这些目录，这里拦的是改范围之前已经归好的事：主动页、首页、快捷问句、简报、推送、注入、对话助手、发给模型的清单都不给
pub fn hidden_threads(conn: &Connection, scope: &crate::settings::ConnectSettings) -> HashSet<String> {
    if scope.scope == "all" {
        return HashSet::new();
    }
    let mut by_dir: HashMap<String, bool> = HashMap::new();
    threads_where(conn, "project_dir IS NOT NULL AND project_dir != ''", &[])
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            let d = t.project_dir.clone().unwrap_or_default();
            !*by_dir.entry(d.clone()).or_insert_with(|| super::connector::dir_allowed_with(scope, Some(&d)))
        })
        .map(|t| t.thread_id)
        .collect()
}

/// 当前的目录范围设置
pub fn scope_cfg() -> crate::settings::ConnectSettings {
    crate::settings::load().memory.connect
}

/// 空间（问题页、笔记）在不在目录范围里：全局的总在；登记的目录都在范围里才算（和 `Scope::sees_space` 同一口径）
pub fn space_visible(conn: &Connection, scope: &crate::settings::ConnectSettings, space_id: &str) -> bool {
    let sp = space_id.trim();
    if scope.scope == "all" || sp.is_empty() || sp == "global" {
        return true;
    }
    let dirs = super::space::dirs_of(conn, sp);
    if dirs.is_empty() {
        return scope.scope != "only";
    }
    dirs.iter().all(|d| super::connector::dir_allowed_with(scope, Some(d)))
}

/// 重新统计参与的 Agent、会话数、日期数，并算 `horizon`（跨 ≥3 个不同日期 = 长任务）
pub fn recount(conn: &Connection, t: &mut Thread) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT session_id, at FROM work_event WHERE thread_id = ?1 AND kind = 'touch' AND undone_at IS NULL")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(Option<String>, i64)> = stmt.query_map([&t.thread_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.flatten().collect();
    let mut sessions: HashSet<String> = HashSet::new();
    let mut days: HashSet<String> = HashSet::new();
    let mut agents: HashMap<String, i64> = HashMap::new();
    for (sid, at) in &rows {
        days.insert(super::store::date_of_ms(*at));
        if let Some(s) = sid {
            if sessions.insert(s.clone()) {
                let agent = s.split(':').next().unwrap_or_default().to_string();
                if !agent.is_empty() {
                    *agents.entry(agent).or_default() += 1;
                }
            }
        }
    }
    t.sessions = sessions.len() as i64;
    t.days = days.len() as i64;
    t.agents = agents;
    t.horizon = if t.days >= 3 { "long" } else { "short" }.into();
    if let Some(last) = rows.iter().map(|r| r.1).max() {
        t.last_touched_at = t.last_touched_at.max(last);
        t.first_seen_at = t.first_seen_at.min(rows.iter().map(|r| r.1).min().unwrap_or(last));
    }
    Ok(())
}

// ─── 事件（时间线、变化、撤销） ─────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub fn add_event(
    conn: &Connection,
    thread_id: &str,
    kind: &str,
    actor: &str,
    at: i64,
    session_id: Option<&str>,
    activity_id: Option<&str>,
    text_s: Option<&str>,
    before: Option<&Value>,
    after: Option<&Value>,
    evidence: Option<&Value>,
) -> Result<String, String> {
    let id = journal::new_id("we_");
    conn.execute(
        "INSERT INTO work_event (event_id, thread_id, at, kind, actor, session_id, activity_id, text, before_json, after_json, evidence_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![id, thread_id, at, kind, actor, session_id, activity_id, text_s, before.map(Value::to_string), after.map(Value::to_string), evidence.map(Value::to_string)],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

/// 变化前的快照：事 / 问题 / 卡片（撤销时按快照写回）
pub fn snapshot(conn: &Connection, thread: Option<&str>, loop_id: Option<&str>, card: Option<&str>) -> Value {
    let t = thread.and_then(|id| get_thread(conn, id).ok().flatten()).map(|t| json!(t));
    let l = loop_id.and_then(|id| get_loop(conn, id).ok().flatten()).map(|l| json!(l));
    let c = card.and_then(|id| get_card(conn, id).ok().flatten()).map(|c| json!(c));
    json!({ "thread": t, "loop": l, "card": c })
}

/// 撤销一次变化：按 before 快照写回事 / 问题 / 卡片；「别再提醒这类」的卡片顺带把这类重新打开。
/// before 里还可能有（都按 ID 处理，不管这些东西现在挂在哪件事上）：
/// - `moved` / `movedLoops`：合并、把会话移出去时挪走的时间线和问题 → 移回原来的事；
/// - `target`：合并前的目标事 → 去掉合并带过去的记忆（合并之后新挂上的留着）；
/// - `to`：会话被移去的那件事（重新统计）；`created`：为这次动作新开的事（移出去、开始跟踪）→ 空了就删掉，否则标成不做了
pub fn undo(conn: &Connection, event_id: &str) -> Result<Value, String> {
    let (thread_id, before, undone, kind, actor, at): (String, Option<String>, Option<i64>, String, String, i64) = conn
        .query_row("SELECT thread_id, before_json, undone_at, kind, actor, at FROM work_event WHERE event_id = ?1", [event_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("没有这条记录")?;
    if undone.is_some() {
        return Err("已经撤销过了".into());
    }
    let before: Value = before.and_then(|s| serde_json::from_str(&s).ok()).ok_or("这条记录不能撤销")?;
    let now = journal::now_ms();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let restored = serde_json::from_value::<Thread>(before["thread"].clone()).ok().filter(|t| !t.thread_id.is_empty());
    if let Some(t) = &restored {
        save_thread(&tx, t)?;
    }
    if let Ok(l) = serde_json::from_value::<Loop>(before["loop"].clone()) {
        if !l.loop_id.is_empty() {
            tx.execute("UPDATE work_loop SET status = ?2, resolved_at = ?3, resolved_by = ?4 WHERE loop_id = ?1", params![l.loop_id, l.status, l.resolved_at, l.resolved_by])
                .map_err(|e| e.to_string())?;
        }
    }
    if let Ok(c) = serde_json::from_value::<Card>(before["card"].clone()) {
        if !c.card_id.is_empty() {
            tx.execute("UPDATE work_card SET status = ?2, feedback = ?3, resolved_at = ?4 WHERE card_id = ?1", params![c.card_id, c.status, c.feedback, c.resolved_at])
                .map_err(|e| e.to_string())?;
        }
    }
    let from = restored.as_ref().map(|t| t.thread_id.clone());
    let mut recount_ids: Vec<String> = vec![thread_id.clone()];
    // 合并 / 把会话移出去：挪走的时间线和问题按 ID 移回来
    if let Some(from) = &from {
        if let Some(moved) = before["moved"].as_array().filter(|a| !a.is_empty()) {
            tx.execute("UPDATE work_event SET thread_id = ?1 WHERE kind = 'touch' AND event_id IN (SELECT value FROM json_each(?2))", params![from, Value::Array(moved.clone()).to_string()])
                .map_err(|e| e.to_string())?;
        }
        if let Some(ids) = before["movedLoops"].as_array().filter(|a| !a.is_empty()) {
            tx.execute("UPDATE work_loop SET thread_id = ?1 WHERE loop_id IN (SELECT value FROM json_each(?2))", params![from, Value::Array(ids.clone()).to_string()])
                .map_err(|e| e.to_string())?;
        }
        recount_ids.push(from.clone());
    }
    // 合并的目标事：去掉合并带过去的记忆（目标原来就有的、合并之后新挂上的都留着）
    if let Some(target) = serde_json::from_value::<Thread>(before["target"].clone()).ok().filter(|t| !t.thread_id.is_empty()) {
        if let Some(mut cur) = get_thread(&tx, &target.thread_id)? {
            let brought: HashSet<&String> = restored.iter().flat_map(|t| t.memory_ids.iter()).filter(|m| !target.memory_ids.contains(m)).collect();
            cur.memory_ids.retain(|m| !brought.contains(m));
            // 时间从合并前算起，下面重新统计时再按留下的时间线往后推
            cur.last_touched_at = target.last_touched_at;
            cur.first_seen_at = target.first_seen_at;
            save_thread(&tx, &cur)?;
        }
        recount_ids.push(target.thread_id);
    }
    // 把会话移出去：会话被移去的那件事，时间也从移之前算起
    if let Some(to) = before["to"].as_str() {
        if let (Some(mut cur), Some(last), Some(first)) = (get_thread(&tx, to)?, before["toLast"].as_i64(), before["toFirst"].as_i64()) {
            cur.last_touched_at = last;
            cur.first_seen_at = first;
            save_thread(&tx, &cur)?;
        }
        recount_ids.push(to.to_string());
    }
    // 为这次动作新开的事：没有别的会话和问题了就删掉（连同它的事件、卡片），否则标成不做了
    let mut removed: Option<String> = None;
    if let Some(created) = before["created"].as_str().filter(|c| Some(*c) != from.as_deref()) {
        let busy: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM work_event WHERE thread_id = ?1 AND kind = 'touch' AND undone_at IS NULL) OR EXISTS(SELECT 1 FROM work_loop WHERE thread_id = ?1)",
                [created],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if busy {
            if let Some(mut c) = get_thread(&tx, created)? {
                c.status = "dropped".into();
                c.closed_at = Some(now);
                c.closed_by = Some("human".into());
                c.close_note = Some("撤销了新开这件事".into());
                c.updated_at = now;
                save_thread(&tx, &c)?;
            }
        } else {
            for sql in ["DELETE FROM work_event WHERE thread_id = ?1", "DELETE FROM work_card WHERE thread_id = ?1", "DELETE FROM work_thread WHERE thread_id = ?1"] {
                tx.execute(sql, [created]).map_err(|e| e.to_string())?;
            }
            removed = Some(created.to_string());
        }
    }
    if let Some(t) = &restored {
        let mut cur = get_thread(&tx, &t.thread_id)?.unwrap_or_else(|| t.clone());
        // 撤销智忆的自动收口：状态锁住，规则（文档状态行）和整理不会再把它关上（你说了算）
        if kind == "status" && actor.starts_with("mnemo:") && cur.is_open() {
            cur.lock("status");
            save_thread(&tx, &cur)?;
        }
        // 撤销收口：那条「做完了：…」总结一起撤掉
        if cur.is_open() {
            tx.execute("UPDATE work_event SET undone_at = ?2 WHERE thread_id = ?1 AND kind = 'summary' AND undone_at IS NULL AND ABS(at - ?3) <= 5000", params![cur.thread_id, now, at])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.execute("UPDATE work_event SET undone_at = ?2 WHERE event_id = ?1", params![event_id, now]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    // 涉及的事重新统计（会话数、天数、参与的 Agent、长任务）
    recount_ids.sort();
    recount_ids.dedup();
    for id in recount_ids.iter().filter(|id| !id.is_empty()) {
        if let Some(mut t) = get_thread(conn, id)? {
            recount(conn, &mut t)?;
            save_thread(conn, &t)?;
        }
    }
    let mut out = json!({ "undone": event_id });
    // 新开的那件事删掉了：界面如果正开着它的抽屉，要关掉
    if let Some(r) = removed {
        out["removed"] = json!(r);
    }
    if let Some(kind) = before["mutedKind"].as_str() {
        out["unmuteKind"] = json!(kind);
    }
    Ok(out)
}

// ─── 打开的问题 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Loop {
    pub loop_id: String,
    pub thread_id: String,
    pub kind: String,
    pub text: String,
    pub who: String,
    pub due_on: Option<String>,
    pub status: String,
    pub evidence: Value,
    pub seen_at: Option<i64>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
    pub resolved_by: Option<String>,
}

const LOOP_COLS: &str = "loop_id, thread_id, kind, text, who, due_on, status, evidence_json, seen_at, created_at, resolved_at, resolved_by";

fn loop_row(r: &Row) -> rusqlite::Result<Loop> {
    Ok(Loop {
        loop_id: r.get(0)?,
        thread_id: r.get(1)?,
        kind: r.get(2)?,
        text: r.get(3)?,
        who: r.get(4)?,
        due_on: r.get(5)?,
        status: r.get(6)?,
        evidence: r.get::<_, String>(7).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!([])),
        seen_at: r.get(8)?,
        created_at: r.get(9)?,
        resolved_at: r.get(10)?,
        resolved_by: r.get(11)?,
    })
}

pub fn get_loop(conn: &Connection, id: &str) -> Result<Option<Loop>, String> {
    conn.query_row(&format!("SELECT {LOOP_COLS} FROM work_loop WHERE loop_id = ?1"), [id], loop_row).optional().map_err(|e| e.to_string())
}

pub fn loops_where(conn: &Connection, cond: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Loop>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {LOOP_COLS} FROM work_loop WHERE {cond}")).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(args, loop_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn open_loops(conn: &Connection) -> Result<Vec<Loop>, String> {
    loops_where(conn, "status = 'open' ORDER BY created_at DESC", &[])
}

pub fn set_loop_status(conn: &Connection, id: &str, status: &str, by: &str) -> Result<(), String> {
    conn.execute("UPDATE work_loop SET status = ?2, resolved_at = ?3, resolved_by = ?4 WHERE loop_id = ?1", params![id, status, journal::now_ms(), by])
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ─── 卡片 ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Card {
    pub card_id: String,
    pub grp: String,
    pub kind: String,
    pub thread_id: Option<String>,
    pub loop_id: Option<String>,
    pub title: String,
    pub reason: String,
    pub evidence: Value,
    pub actions: Value,
    pub score: i64,
    pub dedupe_key: String,
    pub status: String,
    pub feedback: Option<String>,
    pub delivered: Value,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

const CARD_COLS: &str = "card_id, grp, kind, thread_id, loop_id, title, reason, evidence_json, actions_json, score, dedupe_key, status, feedback, delivered_json, created_at, resolved_at";

fn card_row(r: &Row) -> rusqlite::Result<Card> {
    let j = |s: Option<String>| s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    Ok(Card {
        card_id: r.get(0)?,
        grp: r.get(1)?,
        kind: r.get(2)?,
        thread_id: r.get(3)?,
        loop_id: r.get(4)?,
        title: r.get(5)?,
        reason: r.get(6)?,
        evidence: j(r.get(7)?),
        actions: j(r.get(8)?),
        score: r.get(9)?,
        dedupe_key: r.get(10)?,
        status: r.get(11)?,
        feedback: r.get(12)?,
        delivered: j(r.get(13)?),
        created_at: r.get(14)?,
        resolved_at: r.get(15)?,
    })
}

pub fn get_card(conn: &Connection, id: &str) -> Result<Option<Card>, String> {
    conn.query_row(&format!("SELECT {CARD_COLS} FROM work_card WHERE card_id = ?1"), [id], card_row).optional().map_err(|e| e.to_string())
}

pub fn cards_where(conn: &Connection, cond: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Card>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {CARD_COLS} FROM work_card WHERE {cond}")).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(args, card_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// 新卡片：同一个 `dedupe_key` 出过就不再出（状态没变）。返回新插入的卡片
pub struct NewCard<'a> {
    pub grp: &'a str,
    pub kind: &'a str,
    pub thread_id: Option<&'a str>,
    pub loop_id: Option<&'a str>,
    pub title: String,
    pub reason: String,
    pub evidence: Value,
    pub actions: Value,
    pub score: i64,
    pub dedupe_key: String,
}

pub fn insert_card(conn: &Connection, c: NewCard) -> Result<Option<Card>, String> {
    let id = journal::new_id("wc_");
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO work_card (card_id, grp, kind, thread_id, loop_id, title, reason, evidence_json, actions_json, score, dedupe_key, status, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'pending',?12)",
            params![id, c.grp, c.kind, c.thread_id, c.loop_id, clean(&c.title, 120), clean(&c.reason, 400), c.evidence.to_string(), c.actions.to_string(), c.score, c.dedupe_key, journal::now_ms()],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    get_card(conn, &id)
}

pub fn set_card_status(conn: &Connection, id: &str, status: &str, feedback: Option<&str>) -> Result<(), String> {
    let resolved = (status != "pending").then(journal::now_ms);
    conn.execute("UPDATE work_card SET status = ?2, feedback = COALESCE(?3, feedback), resolved_at = ?4 WHERE card_id = ?1", params![id, status, feedback, resolved])
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ─── 运行记录 ──────────────────────────────────────────────────────────────────

pub fn record_run(conn: &Connection, trigger: &str, read: &Value, produced: &Value, tokens: (u64, u64), status: &str, error: Option<&str>) -> String {
    let id = journal::new_id("wr_");
    let _ = conn.execute(
        "INSERT INTO work_run (run_id, at, trigger, read_json, produced_json, tokens_in, tokens_out, status, error) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![id, journal::now_ms(), trigger, read.to_string(), produced.to_string(), tokens.0 as i64, tokens.1 as i64, status, error],
    );
    id
}

// ─── 每小时整理搭车 ──────────────────────────────────────────────────────────────

/// 这批片段的要点（daily.rs 的 `Seg` 是私有的，传这个）
#[derive(Debug, Clone, Default)]
pub struct SegRef {
    pub segment_id: String,
    pub session_id: String,
    pub agent: String,
    pub project_dir: Option<String>,
    pub ended_at: i64,
    pub files: Vec<String>,
}

/// 送给模型的清单和能引用的 ID
#[derive(Debug, Clone, Default)]
pub struct PromptCtx {
    pub text: String,
    pub threads: HashSet<String>,
    pub loops: HashSet<String>,
}

fn status_label(s: &str) -> &'static str {
    match s {
        "waiting" => "等用户",
        "idle" => "停了",
        "done" => "做完了",
        "dropped" => "不做了",
        _ => "进行中",
    }
}

fn project_name(dir: Option<&str>) -> String {
    super::daily::project_label(dir).unwrap_or_else(|| "（无项目）".into())
}

/// 这批会话涉及的项目里没收口的事（最多 30 行）和打开的问题（最多 20 行）。主动程度为「关」时返回 None（不搭车）
pub fn prompt_context(conn: &Connection, segs: &[SegRef]) -> Option<PromptCtx> {
    let settings = crate::settings::load().memory;
    if settings.proactive.level == "off" {
        return None;
    }
    let dirs: HashSet<String> = segs.iter().filter_map(|s| s.project_dir.clone()).collect();
    let spaces: HashSet<String> = dirs.iter().filter_map(|d| super::space::space_of_existing(conn, d)).collect();
    // 同一空间里可能有排除目录的事：不送给模型
    let hidden = hidden_threads(conn, &settings.connect);
    let threads: Vec<Thread> = open_threads(conn)
        .ok()?
        .into_iter()
        .filter(|t| !hidden.contains(&t.thread_id))
        .filter(|t| t.space_id.as_ref().is_some_and(|s| spaces.contains(s)) || t.project_dir.as_ref().is_some_and(|d| dirs.contains(d)))
        .take(PROMPT_THREADS)
        .collect();
    let ids: HashSet<String> = threads.iter().map(|t| t.thread_id.clone()).collect();
    let loops: Vec<Loop> = open_loops(conn).ok()?.into_iter().filter(|l| ids.contains(&l.thread_id)).take(PROMPT_LOOPS).collect();
    let mut out = String::from("# 没收口的事（这批会话涉及的项目；归类时只能引用这里的 ID）\n");
    if threads.is_empty() {
        out.push_str("（无）\n");
    }
    for t in &threads {
        let mut extra = Vec::new();
        if let Some(p) = t.progress.as_deref().filter(|p| !p.is_empty()) {
            extra.push(format!("到哪了：{p}"));
        }
        if let Some(n) = t.next_step.as_deref().filter(|p| !p.is_empty()) {
            extra.push(format!("下一步：{n}"));
        }
        out.push_str(&format!(
            "- {} [{}] {}{}（项目 {}）\n",
            t.thread_id,
            status_label(&t.status),
            t.title,
            if extra.is_empty() { String::new() } else { format!(" —— {}", extra.join("；")) },
            project_name(t.project_dir.as_deref())
        ));
    }
    out.push_str("\n# 打开的问题（ask = 等用户拍板，promise = 答应过的事）\n");
    if loops.is_empty() {
        out.push_str("（无）\n");
    }
    for l in &loops {
        out.push_str(&format!("- {} [{}] {}（事 {}）\n", l.loop_id, l.kind, l.text, l.thread_id));
    }
    Some(PromptCtx { text: out, threads: ids, loops: loops.into_iter().map(|l| l.loop_id).collect() })
}

/// 输出格式里多出来的部分（追加在每小时整理的要求后面）
pub const PROMPT_FORMAT: &str = r#"
另外（主动层，只在有把握时填）：
- sessions 里每条再加一个 "thread"：这段会话在推进哪件「事」。归到已有的事写它的 ID（wt_…，只能用「没收口的事」里的）；确实是新目标写 "new:事的标题（动宾短语，8～20 字）"；闲聊、解释概念、一次性小操作写 "none"。同一个目标的会话归到同一件事，跨 Agent 也算。
- 再输出一个 "work" 对象：
  "work": {
    "threads": [{ "ref": "wt_… 或 new:标题", "progress": "到哪了（30 字以内）", "next_step": "下一步（可空）", "blocker": "卡在哪（可空）", "close": "done | dropped | 空", "evidence": ["seg_…"], "quote": "close 时必填：说做完了 / 不做了的原话" }],
    "loops": [{ "thread": "wt_… 或 new:标题", "kind": "ask | promise", "text": "一句话", "who": "user | agent", "due_on": "YYYY-MM-DD 或空", "evidence": ["seg_…"], "quote": "原话（30 字以内）" }],
    "resolved": [{ "loop": "wl_…", "how": "answered | done | dropped", "evidence": ["seg_…"] }]
  }
  规则：ask 只收 Agent 明确留给用户、需要用户决定的问题，并且这批会话里用户还没回答；promise 只收明确的话（「回头 / 明天 / 下一步做 X」「等你确认后我再…」）；close 只在明确做完或明确不做了时填，并且要有原话；evidence 只能写这批的片段 ID。每批最多新开 3 件事、5 个问题，没有就给空数组。"#;

/// 这次整理对「事」做了什么
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkStats {
    pub threads_new: usize,
    pub touched: usize,
    pub loops_new: usize,
    pub resolved: usize,
    pub closed: usize,
    /// 新会话又提起、重新打开的事
    pub reopened: usize,
    pub cards: usize,
}

/// 解析模型返回的 `sessions[].thread` 和 `work` 块并入库（程序端校验，不信模型）。
/// `memories`：这次整理入库的记忆 (ID, 来源 `会话#片段`)，按会话挂到事上
pub fn apply_daily(conn: &Connection, v: &Value, segs: &[SegRef], ctx: &PromptCtx, memories: &[(String, Vec<String>)]) -> Result<WorkStats, String> {
    let mut st = WorkStats::default();
    let by_seg: HashMap<&str, &SegRef> = segs.iter().map(|s| (s.segment_id.as_str(), s)).collect();
    // 模型给的引用 → 事 ID（同一批里同一个 new:标题 只开一件）
    let mut refs: HashMap<String, String> = HashMap::new();
    let mut new_count = 0usize;
    let mut touched: HashSet<String> = HashSet::new();
    let mut resolve = |conn: &Connection, raw: &str, dir: Option<&str>, at: i64, sid: Option<&str>, st: &mut WorkStats| -> Result<Option<String>, String> {
        let r = raw.trim();
        if r.is_empty() || r.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        if let Some(id) = refs.get(r) {
            return Ok(Some(id.clone()));
        }
        if r.starts_with("wt_") {
            return Ok(ctx.threads.contains(r).then(|| r.to_string()));
        }
        let title = r.strip_prefix("new:").or_else(|| r.strip_prefix("new：")).map(str::trim).unwrap_or_default();
        if title.chars().count() < 2 {
            return Ok(None);
        }
        let space = dir.and_then(|d| super::space::space_of_existing(conn, d));
        let id = match similar_open(conn, title, space.as_deref(), dir)? {
            Some(t) => t.thread_id,
            None => match similar_closed(conn, title, space.as_deref(), dir)? {
                // 新会话明确重新提起已经收口的事：重新打开（你点过的「做完了 / 不做了」也一样，09 第九节），时间线上标出依据，能撤销
                Some(mut t) => {
                    let before = snapshot(conn, Some(&t.thread_id), None, None);
                    let was = if t.status == "done" { "做完了" } else { "不做了" };
                    t.status = "active".into();
                    t.closed_at = None;
                    t.closed_by = None;
                    t.close_note = None;
                    t.user_locked.retain(|f| f != "status");
                    t.updated_at = journal::now_ms();
                    save_thread(conn, &t)?;
                    add_event(conn, &t.thread_id, "status", "mnemo:daily", at, sid, None, Some(&format!("新会话又提起这件事（原来是「{was}」），重新打开：{}", clean(title, 40))), Some(&before), Some(&json!({ "status": "active" })), None)?;
                    st.reopened += 1;
                    t.thread_id
                }
                None if new_count < MAX_NEW_THREADS => {
                    new_count += 1;
                    st.threads_new += 1;
                    create_thread(conn, title, dir, at)?.thread_id
                }
                None => return Ok(None),
            },
        };
        refs.insert(r.to_string(), id.clone());
        Ok(Some(id))
    };
    let seg_ids = |e: &Value| -> Vec<&SegRef> { e.as_array().into_iter().flatten().filter_map(|x| x.as_str()).filter_map(|id| by_seg.get(id).copied()).collect() };

    // 1. 每段会话归到事上：时间线加一格
    let mut seen_sessions: HashSet<String> = HashSet::new();
    for e in v["sessions"].as_array().into_iter().flatten().take(60) {
        let seg = e["segment"].as_str().or_else(|| e["segment_id"].as_str()).unwrap_or_default().trim();
        let Some(hit) = by_seg.get(seg) else { continue };
        if !seen_sessions.insert(hit.session_id.clone()) {
            continue;
        }
        let mine: Vec<&SegRef> = segs.iter().filter(|s| s.session_id == hit.session_id).collect();
        let at = mine.iter().map(|s| s.ended_at).max().unwrap_or(hit.ended_at);
        let Some(tid) = resolve(conn, e["thread"].as_str().unwrap_or_default(), hit.project_dir.as_deref(), at, Some(&hit.session_id), &mut st)? else { continue };
        let Some(mut t) = get_thread(conn, &tid)? else { continue };
        if !t.is_open() {
            continue;
        }
        let activity_id = format!("{}#{}", hit.session_id, mine.first().map(|s| s.segment_id.as_str()).unwrap_or(seg));
        // 同一次整理重跑（拆批）时同一段会话不重复加格
        let dup: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM work_event WHERE thread_id = ?1 AND activity_id = ?2 AND kind = 'touch')", params![tid, activity_id], |r| r.get(0))
            .unwrap_or(false);
        if !dup {
            let title = e["title"].as_str().map(|s| clean(s, 40)).unwrap_or_default();
            let result = e["result"].as_str().map(|s| clean(s, 80)).unwrap_or_default();
            let line = if result.is_empty() { title } else { format!("{title}：{result}") };
            add_event(conn, &tid, "touch", "mnemo:daily", at, Some(&hit.session_id), Some(&activity_id), Some(&line), None, None, Some(&json!(mine.iter().map(|s| &s.segment_id).collect::<Vec<_>>())))?;
            st.touched += 1;
        }
        // 这段会话里新记的记忆挂到事上
        for (mid, sources) in memories {
            if sources.iter().any(|s| s.starts_with(&format!("{}#", hit.session_id))) && !t.memory_ids.contains(mid) {
                t.memory_ids.push(mid.clone());
            }
        }
        if t.memory_ids.len() > 30 {
            let cut = t.memory_ids.len() - 30;
            t.memory_ids.drain(..cut);
        }
        // 改过计划文档：记成文档锚点（V0 看到状态行变成「已实现」时收口）
        if t.doc_anchor.is_none() {
            if let Some(doc) = mine.iter().flat_map(|s| s.files.iter()).find(|f| f.contains("docs/plans/") && f.ends_with(".md")) {
                let abs = if doc.starts_with('/') { doc.clone() } else { hit.project_dir.as_deref().map(|d| format!("{}/{}", d.trim_end_matches('/'), doc)).unwrap_or_else(|| doc.clone()) };
                t.doc_anchor = Some(abs);
            }
        }
        if t.status == "idle" {
            t.status = "active".into();
        }
        t.last_touched_at = t.last_touched_at.max(at);
        recount(conn, &mut t)?;
        t.updated_at = journal::now_ms();
        save_thread(conn, &t)?;
        touched.insert(tid);
    }

    let work = &v["work"];
    // 2. 事的状态：到哪了、下一步、卡在哪；明确做完 / 不做了并有原话 → 收口；证据不够 → 「看起来做完了」
    for e in work["threads"].as_array().into_iter().flatten().take(12) {
        let ev = seg_ids(&e["evidence"]);
        let dir = ev.first().and_then(|s| s.project_dir.as_deref());
        let at = ev.iter().map(|s| s.ended_at).max().unwrap_or_else(journal::now_ms);
        let Some(tid) = resolve(conn, e["ref"].as_str().unwrap_or_default(), dir, at, ev.first().map(|s| s.session_id.as_str()), &mut st)? else { continue };
        let Some(mut t) = get_thread(conn, &tid)? else { continue };
        if !t.is_open() {
            continue;
        }
        for (field, max) in [("progress", 60), ("next_step", 60), ("blocker", 60)] {
            if t.locked(field) {
                continue;
            }
            if let Some(val) = clean_opt(&e[field], max) {
                match field {
                    "progress" => t.progress = Some(val),
                    "next_step" => t.next_step = Some(val),
                    _ => t.blocker = Some(val),
                }
            } else if field == "blocker" && e.get("blocker").is_some() {
                t.blocker = None;
            }
        }
        let close = e["close"].as_str().unwrap_or_default().trim();
        let quote = clean_opt(&e["quote"], 80);
        if matches!(close, "done" | "dropped") && !t.locked("status") {
            if !ev.is_empty() && quote.is_some() {
                let before = snapshot(conn, Some(&tid), None, None);
                t.status = close.into();
                t.closed_at = Some(journal::now_ms());
                t.closed_by = Some("mnemo:daily".into());
                t.close_note = quote.clone();
                t.updated_at = journal::now_ms();
                save_thread(conn, &t)?;
                let what = if close == "done" { "智忆判定做完了" } else { "智忆判定不做了" };
                add_event(conn, &tid, "status", "mnemo:daily", at, ev.first().map(|s| s.session_id.as_str()), None, Some(&format!("{what}：{}", quote.as_deref().unwrap_or_default())), Some(&before), Some(&json!({ "status": close })), Some(&json!(ev.iter().map(|s| &s.segment_id).collect::<Vec<_>>())))?;
                if close == "done" {
                    add_event(conn, &tid, "summary", "mnemo:daily", at, None, None, Some(&done_summary(&t)), None, None, None)?;
                }
                st.closed += 1;
                continue;
            }
            if close == "done" {
                let c = insert_card(
                    conn,
                    NewCard {
                        grp: "needs_you",
                        kind: "looks_done",
                        thread_id: Some(&tid),
                        loop_id: None,
                        title: t.title.clone(),
                        reason: t.progress.clone().unwrap_or_else(|| "有做完的迹象，但没有明确的原话".into()),
                        evidence: json!(ev.iter().map(|s| json!({ "seg": s.segment_id, "session": s.session_id })).collect::<Vec<_>>()),
                        actions: json!(["done", "keep"]),
                        score: 60,
                        dedupe_key: format!("looks_done:{tid}:{}", t.last_touched_at),
                    },
                )?;
                st.cards += c.is_some() as usize;
            }
        }
        t.updated_at = journal::now_ms();
        save_thread(conn, &t)?;
        touched.insert(tid);
    }

    // 3. 打开的问题：必须有这批的原话证据；同一件事上相近的不重复记
    for e in work["loops"].as_array().into_iter().flatten().take(10) {
        if st.loops_new >= MAX_NEW_LOOPS {
            break;
        }
        let kind = e["kind"].as_str().unwrap_or_default().trim();
        let text_s = clean_opt(&e["text"], 120);
        let ev = seg_ids(&e["evidence"]);
        let (Some(text_s), true, false) = (text_s, matches!(kind, "ask" | "promise"), ev.is_empty()) else { continue };
        let dir = ev.first().and_then(|s| s.project_dir.as_deref());
        let at = ev.iter().map(|s| s.ended_at).max().unwrap_or_else(journal::now_ms);
        let Some(tid) = resolve(conn, e["thread"].as_str().unwrap_or_default(), dir, at, ev.first().map(|s| s.session_id.as_str()), &mut st)? else { continue };
        let existing = loops_where(conn, "thread_id = ?1 AND status = 'open'", &[&tid])?;
        if existing.iter().any(|l| l.kind == kind && similar_title(&l.text, &text_s)) {
            continue;
        }
        let who = if e["who"].as_str() == Some("user") { "user".to_string() } else { format!("agent:{}", ev[0].agent) };
        let due = e["due_on"].as_str().and_then(|d| super::store::normalize_date(d).ok());
        let quote = clean_opt(&e["quote"], 80);
        let evidence = json!(ev.iter().map(|s| json!({ "seg": s.segment_id, "session": s.session_id, "quote": quote })).collect::<Vec<_>>());
        let id = journal::new_id("wl_");
        conn.execute(
            &format!("INSERT INTO work_loop ({LOOP_COLS}) VALUES (?1,?2,?3,?4,?5,?6,'open',?7,?8,?9,NULL,NULL)"),
            params![id, tid, kind, text_s, who, due, evidence.to_string(), at, journal::now_ms()],
        )
        .map_err(|e| e.to_string())?;
        add_event(conn, &tid, "loop", "mnemo:daily", at, Some(&ev[0].session_id), None, Some(&format!("{}：{text_s}", if kind == "ask" { "待你拍板" } else { "答应过的事" })), None, None, Some(&evidence))?;
        st.loops_new += 1;
        touched.insert(tid);
    }

    // 4. 已经回答 / 做完 / 不做了的问题
    for e in work["resolved"].as_array().into_iter().flatten().take(20) {
        let id = e["loop"].as_str().unwrap_or_default().trim();
        let ev = seg_ids(&e["evidence"]);
        if !ctx.loops.contains(id) || ev.is_empty() {
            continue;
        }
        let status = match e["how"].as_str().unwrap_or_default() {
            "answered" => "answered",
            "done" => "done",
            "dropped" => "dropped",
            _ => continue,
        };
        let Some(l) = get_loop(conn, id)? else { continue };
        if l.status != "open" {
            continue;
        }
        let before = snapshot(conn, None, Some(id), None);
        set_loop_status(conn, id, status, "mnemo:daily")?;
        add_event(conn, &l.thread_id, "loop", "mnemo:daily", ev[0].ended_at, Some(&ev[0].session_id), None, Some(&format!("{}：{}", loop_done_label(status), l.text)), Some(&before), Some(&json!({ "status": status })), Some(&json!(ev.iter().map(|s| &s.segment_id).collect::<Vec<_>>())))?;
        st.resolved += 1;
    }
    Ok(st)
}

pub fn loop_done_label(status: &str) -> &'static str {
    match status {
        "answered" => "已回答",
        "done" => "做完了",
        "dropped" => "不做了",
        "expired" => "过期了",
        _ => "打开",
    }
}

/// 事做完时的几行总结（学 Grok Bot）：直接用时间线拼，不调模型
pub fn done_summary(t: &Thread) -> String {
    let agents: Vec<String> = {
        let mut a: Vec<(&String, &i64)> = t.agents.iter().collect();
        a.sort_by(|x, y| y.1.cmp(x.1));
        a.into_iter().map(|(k, _)| super::recall::agent_name(k)).collect()
    };
    let mut s = format!("做完了：{}（涉及 {} 个 Agent、{} 次会话", t.title, agents.len().max(1), t.sessions.max(1));
    if t.days > 1 {
        s.push_str(&format!("、跨 {} 天", t.days));
    }
    s.push('）');
    if let Some(p) = t.progress.as_deref().filter(|p| !p.is_empty()) {
        s.push_str(&format!("。{p}"));
    }
    if !agents.is_empty() {
        s.push_str(&format!("。参与：{}", agents.join("、")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store;

    fn seg(id: &str, session: &str, at: i64) -> SegRef {
        SegRef { segment_id: id.into(), session_id: session.into(), agent: session.split(':').next().unwrap().into(), project_dir: Some("/tmp/proj-a".into()), ended_at: at, files: vec![] }
    }

    #[test]
    fn overlap_tells_redo_from_continue() {
        assert!(overlap("定位为默认坐标覆盖真实坐标", "定位为资管无坐标时默认坐标覆盖") >= 0.5, "同样的结论又查了一遍");
        assert!(overlap("确认底座够用，需独立状态与意图层，待用户定四点后出 09 计划", "去掉手动待办改为四类自动分析，留 4 个问题待拍板") < 0.5, "接着往下做不算");
        assert_eq!(overlap("", "x"), 0.0);
    }

    #[test]
    fn similar_titles() {
        assert!(similar_title("排查光缆段经纬度异常点", "排查光缆段经纬度疑似异常点"));
        assert!(similar_title("Mnemo 1.0.0 打包", "mnemo 1.0.0 打包与签名"));
        assert!(!similar_title("重写 Wiki 图谱布局", "APK 加固与 Janus 告警"));
    }

    #[test]
    fn daily_creates_threads_touches_and_loops_with_evidence_only() {
        let conn = store::test_conn();
        let now = journal::now_ms();
        let segs = vec![seg("seg_1", "agy:a", now - 3 * HOUR), seg("seg_2", "agy:b", now - 2 * HOUR), seg("seg_3", "claude:c", now - HOUR)];
        let ctx = PromptCtx::default();
        let v = json!({
            "sessions": [
                { "segment": "seg_1", "title": "排查光缆坐标异常", "result": "拿到 6 个疑似点", "thread": "new:排查光缆坐标异常" },
                { "segment": "seg_2", "title": "再查光缆坐标", "result": "定位默认坐标覆盖", "thread": "new:排查光缆段坐标异常" },
                { "segment": "seg_3", "title": "闲聊", "result": "", "thread": "none" },
                { "segment": "seg_x", "title": "不存在的片段", "result": "", "thread": "new:不该出现" }
            ],
            "work": {
                "threads": [{ "ref": "new:排查光缆坐标异常", "progress": "根因定位到默认坐标覆盖", "next_step": "改兜底逻辑", "close": "", "evidence": ["seg_2"] }],
                "loops": [
                    { "thread": "new:排查光缆坐标异常", "kind": "ask", "text": "兜底坐标改成空还是保留旧值？", "who": "agent", "evidence": ["seg_2"], "quote": "要你定" },
                    { "thread": "new:排查光缆坐标异常", "kind": "ask", "text": "没有证据的问题", "who": "agent", "evidence": ["seg_9"] }
                ],
                "resolved": [{ "loop": "wl_nope", "how": "answered", "evidence": ["seg_2"] }]
            }
        });
        let st = apply_daily(&conn, &v, &segs, &ctx, &[("m_1".into(), vec!["agy:b#seg_2".into()])]).unwrap();
        assert_eq!(st.threads_new, 1, "相近的标题并成一件：{st:?}");
        assert_eq!(st.touched, 2);
        assert_eq!(st.loops_new, 1, "没有这批证据的问题不收");
        assert_eq!(st.resolved, 0, "不在清单里的问题不能被关");
        let t = &open_threads(&conn).unwrap()[0];
        assert_eq!(t.sessions, 2);
        assert_eq!(t.agents.get("agy"), Some(&2));
        assert_eq!(t.progress.as_deref(), Some("根因定位到默认坐标覆盖"));
        assert_eq!(t.memory_ids, vec!["m_1".to_string()]);
        // 重跑同一批：时间线不重复加格
        let ctx2 = PromptCtx { threads: [t.thread_id.clone()].into(), ..Default::default() };
        let v2 = json!({ "sessions": [{ "segment": "seg_1", "title": "排查光缆坐标异常", "result": "", "thread": t.thread_id }] });
        let st2 = apply_daily(&conn, &v2, &segs, &ctx2, &[]).unwrap();
        assert_eq!(st2.touched, 0);
    }

    #[test]
    fn close_needs_quote_and_locked_fields_stay() {
        let conn = store::test_conn();
        let now = journal::now_ms();
        let segs = vec![seg("seg_1", "claude:a", now)];
        let mut t = create_thread(&conn, "Mnemo 1.0.0 打包", Some("/tmp/proj-a"), now).unwrap();
        t.progress = Some("我写的进度".into());
        t.lock("progress");
        save_thread(&conn, &t).unwrap();
        let ctx = PromptCtx { threads: [t.thread_id.clone()].into(), ..Default::default() };
        // 没有原话：不收口，出「看起来做完了」
        let v = json!({ "work": { "threads": [{ "ref": t.thread_id, "progress": "模型的进度", "close": "done", "evidence": ["seg_1"] }] } });
        let st = apply_daily(&conn, &v, &segs, &ctx, &[]).unwrap();
        assert_eq!((st.closed, st.cards), (0, 1));
        let t2 = get_thread(&conn, &t.thread_id).unwrap().unwrap();
        assert_eq!(t2.progress.as_deref(), Some("我写的进度"), "你改过的字段模型不覆盖");
        assert!(t2.is_open());
        // 有原话：收口，并能撤销
        let v = json!({ "work": { "threads": [{ "ref": t.thread_id, "close": "done", "evidence": ["seg_1"], "quote": "打包好了" }] } });
        let st = apply_daily(&conn, &v, &segs, &ctx, &[]).unwrap();
        assert_eq!(st.closed, 1);
        assert_eq!(get_thread(&conn, &t.thread_id).unwrap().unwrap().status, "done");
        let ev: String = conn.query_row("SELECT event_id FROM work_event WHERE thread_id = ?1 AND kind = 'status'", [&t.thread_id], |r| r.get(0)).unwrap();
        undo(&conn, &ev).unwrap();
        assert!(get_thread(&conn, &t.thread_id).unwrap().unwrap().is_open(), "撤销后重新打开");
        assert!(undo(&conn, &ev).is_err(), "不能撤销两次");
    }

    #[test]
    fn closed_thread_reopens_when_a_new_session_brings_it_up() {
        let conn = store::test_conn();
        let now = journal::now_ms();
        let segs = vec![seg("seg_1", "claude:a", now)];
        let mut t = create_thread(&conn, "Mnemo 1.0.0 打包", Some("/tmp/proj-a"), now - DAY).unwrap();
        t.status = "done".into();
        t.closed_at = Some(now - DAY);
        t.closed_by = Some("human".into());
        t.lock("status");
        save_thread(&conn, &t).unwrap();
        let v = json!({ "sessions": [{ "segment": "seg_1", "title": "重新打包", "result": "签名出错", "thread": "new:Mnemo 1.0.0 打包与签名" }] });
        let st = apply_daily(&conn, &v, &segs, &PromptCtx::default(), &[]).unwrap();
        assert_eq!((st.reopened, st.threads_new, st.touched), (1, 0, 1), "{st:?}");
        let t2 = get_thread(&conn, &t.thread_id).unwrap().unwrap();
        assert!(t2.is_open() && !t2.locked("status"), "重新打开，进入新一轮");
        // 撤销重新打开：回到做完了
        let ev: String = conn.query_row("SELECT event_id FROM work_event WHERE thread_id = ?1 AND kind = 'status'", [&t.thread_id], |r| r.get(0)).unwrap();
        undo(&conn, &ev).unwrap();
        assert_eq!(get_thread(&conn, &t.thread_id).unwrap().unwrap().status, "done");
        // 30 天前收口的、或者别的项目里的：不重新打开，另开一件
        let segs_b = vec![SegRef { project_dir: Some("/tmp/proj-b".into()), ..seg("seg_2", "claude:b", now) }];
        let v = json!({ "sessions": [{ "segment": "seg_2", "title": "打包", "result": "", "thread": "new:Mnemo 1.0.0 打包" }] });
        let st = apply_daily(&conn, &v, &segs_b, &PromptCtx::default(), &[]).unwrap();
        assert_eq!((st.reopened, st.threads_new), (0, 1));
    }

    #[test]
    fn redaction_keeps_thread_ids() {
        let s = "- wt_0a1b2c3d4e [进行中] 联系 a@b.com（事 wl_9f8e7d6c5b）";
        let r = text::redact_for_remote(s);
        assert!(r.contains("wt_0a1b2c3d4e") && r.contains("wl_9f8e7d6c5b") && !r.contains("a@b.com"), "{r}");
    }

    #[test]
    fn horizon_long_after_three_days() {
        let conn = store::test_conn();
        let now = journal::now_ms();
        let mut t = create_thread(&conn, "08 补强", None, now - 3 * DAY).unwrap();
        for (i, d) in [3, 2, 0].iter().enumerate() {
            add_event(&conn, &t.thread_id, "touch", "mnemo:daily", now - d * DAY, Some(&format!("claude:s{i}")), None, Some("x"), None, None, None).unwrap();
        }
        recount(&conn, &mut t).unwrap();
        assert_eq!((t.days, t.sessions, t.horizon.as_str()), (3, 3, "long"));
    }
}
