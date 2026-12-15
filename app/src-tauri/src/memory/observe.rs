//! 观察（08 第四、五节）：Hindsight 的 Observations。由 Dreaming 的观察整合阶段（或人工）用 ≥ 2 条事实 / 经历合成，
//! 演变写进正文；依据记在 `observation_evidence`（每次变化加一行，不改旧行，有效立场取每对最新的一行）。
//!
//! 这里是不依赖 Dreaming 上下文的部分：
//! - 依据的读写、证据数（只数独立的 support，回声不算）；
//! - 新鲜度：新写入的事实如果落在某个观察的范围里（相似度 ≥ 0.5 或实体重合 ≥ 2），登记到 `observation_pending`，
//!   检索时提示「有 N 条新事实还没并入」，下次 Dreaming 优先处理；
//! - 规则分诊（替代 Hindsight 的决策模型）：能用规则挂上依据的不调模型；
//! - V2 整理信号：相对日期换绝对日期、被新记忆取代的预筛、会话里被推翻的预筛。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use super::{echo, entity, gate, recall};
use crate::retrieval::{journal, text};

/// 候选观察：相似度门槛
pub const OBS_SIMILAR: f64 = 0.5;
/// 候选观察：实体重合门槛
pub const OBS_ENTITIES: usize = 2;
/// 候选同伴（没并入任何观察的事实）
pub const PEER_SIMILAR: f64 = 0.6;
/// 依据摘录最长
pub const QUOTE_MAX: usize = 80;

pub const STANCES: [&str; 3] = ["support", "weaken", "history"];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRow {
    pub memory_id: String,
    pub quote: Option<String>,
    pub stance: String,
    pub echo: bool,
    pub added_at: i64,
    pub dream_id: Option<String>,
}

/// 观察的依据（每条记忆取最新的一行）
pub fn evidence(conn: &Connection, obs_id: &str) -> Vec<EvidenceRow> {
    let rows: Vec<EvidenceRow> = conn
        .prepare_cached("SELECT memory_id, quote, stance, echo, added_at, dream_id FROM observation_evidence WHERE obs_id = ?1 ORDER BY added_at, rowid")
        .and_then(|mut s| {
            s.query_map([obs_id], |r| {
                Ok(EvidenceRow { memory_id: r.get(0)?, quote: r.get(1)?, stance: r.get(2)?, echo: r.get::<_, i64>(3)? != 0, added_at: r.get(4)?, dream_id: r.get(5)? })
            })
            .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default();
    let mut latest: Vec<EvidenceRow> = Vec::new();
    for r in rows {
        match latest.iter_mut().find(|x| x.memory_id == r.memory_id) {
            Some(x) => *x = r,
            None => latest.push(r),
        }
    }
    latest
}

/// 证据数：独立的 support（回声不算）
pub fn proof_count(rows: &[EvidenceRow]) -> usize {
    rows.iter().filter(|r| r.stance == "support" && !r.echo).count()
}

/// 这条记忆是哪些有效观察的依据（立场不是 history 的）
pub fn observations_of(conn: &Connection, memory_id: &str) -> Vec<String> {
    let obs: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT e.obs_id FROM observation_evidence e JOIN memory_item o ON o.memory_id = e.obs_id
             WHERE e.memory_id = ?1 AND o.status = 'active' AND o.archived_at IS NULL AND o.layer = 'observation'",
        )
        .and_then(|mut s| s.query_map([memory_id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    obs.into_iter().filter(|o| evidence(conn, o).iter().any(|e| e.memory_id == memory_id && e.stance != "history")).collect()
}

/// 这条记忆最近一次成为有效观察依据的时间（立场不是 history；不属于任何有效观察时为 None）。
/// 观察整合用它跳过「并入之后没再改过」的存量，免得轮转时把已经整合过的事实再送一遍模型
pub fn joined_at(conn: &Connection, memory_id: &str) -> Option<i64> {
    observations_of(conn, memory_id)
        .into_iter()
        .filter_map(|o| evidence(conn, &o).into_iter().find(|e| e.memory_id == memory_id).map(|e| e.added_at))
        .max()
}

/// 一组记忆各自所属的有效观察（检索折叠用；一次查完）
pub fn observation_map(conn: &Connection, ids: &[String]) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for id in ids {
        let o = observations_of(conn, id);
        if !o.is_empty() {
            out.insert(id.clone(), o);
        }
    }
    out
}

/// 依据摘录：描述（没有就标题），不超过 80 字
pub fn quote_of(m: &MemoryItem) -> String {
    let src = if m.description.trim().is_empty() { &m.title } else { &m.description };
    text::truncate_chars(src.trim(), QUOTE_MAX)
}

/// 加一行依据（和这条记忆最新的一行相同就不加）。返回是否加了
pub fn add_evidence(conn: &Connection, obs_id: &str, m: &MemoryItem, stance: &str, echo: bool, dream_id: Option<&str>) -> Result<bool, String> {
    if !STANCES.contains(&stance) {
        return Err(format!("stance 只能是 {}", STANCES.join(" / ")));
    }
    if obs_id == m.memory_id {
        return Err("观察不能当自己的依据".into());
    }
    let cur = evidence(conn, obs_id).into_iter().find(|e| e.memory_id == m.memory_id);
    if cur.as_ref().is_some_and(|c| c.stance == stance && c.echo == echo) {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO observation_evidence (obs_id, memory_id, quote, stance, echo, added_at, dream_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![obs_id, m.memory_id, quote_of(m), stance, echo as i64, journal::now_ms(), dream_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM observation_pending WHERE obs_id = ?1 AND memory_id = ?2", params![obs_id, m.memory_id]).map_err(|e| e.to_string())?;
    Ok(true)
}

/// 这条记忆写进某个观察的依据时算不算回声：它是观察本身或观察的某条依据的回声
pub fn is_echo_for(conn: &Connection, memory_id: &str, obs_id: &str) -> bool {
    let mut targets: HashSet<String> = evidence(conn, obs_id).into_iter().map(|e| e.memory_id).collect();
    targets.insert(obs_id.to_string());
    targets.remove(memory_id);
    echo::is_echo_of_any(conn, memory_id, &targets)
}

/// 观察的类型：依据里最多的那个，持平取 project（「user / feedback 受保护」等按 kind 走的规则对观察照样生效）
pub fn majority_kind(items: &[MemoryItem]) -> String {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for m in items {
        *count.entry(m.kind.as_str()).or_default() += 1;
    }
    let max = count.values().copied().max().unwrap_or(0);
    let winners: Vec<&str> = count.iter().filter(|(_, n)| **n == max).map(|(k, _)| *k).collect();
    if winners.len() == 1 {
        winners[0].to_string()
    } else {
        "project".into()
    }
}

fn sim(a: &MemoryItem, b: &MemoryItem) -> f64 {
    text::jaccard(&text::token_set(&format!("{} {}", a.title, a.description)), &text::token_set(&format!("{} {}", b.title, b.description)))
}

fn entity_overlap(a: &HashSet<String>, b: &HashSet<String>) -> usize {
    a.intersection(b).count()
}

/// 有效观察：同空间（全局的按没有空间算）
fn active_observations(conn: &Connection, space: Option<&str>) -> Vec<MemoryItem> {
    let sql = format!(
        "SELECT {} FROM memory_item WHERE layer = 'observation' AND status = 'active' AND archived_at IS NULL AND COALESCE(space_id, 'global') = COALESCE(?1, 'global')",
        store::COLS
    );
    conn.prepare(&sql).and_then(|mut s| s.query_map([space], store::from_row).map(|rows| rows.flatten().collect())).unwrap_or_default()
}

/// 一批观察各自的实体（观察本身 + 依据的，查 `memory_entity`，一次查完）
fn observation_entities(conn: &Connection, obs: &[MemoryItem]) -> HashMap<String, HashSet<String>> {
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for o in obs {
        let ents: HashSet<String> = conn
            .prepare_cached(
                "SELECT entity FROM memory_entity WHERE memory_id = ?1
                 UNION SELECT me.entity FROM observation_evidence e JOIN memory_entity me ON me.memory_id = e.memory_id WHERE e.obs_id = ?1",
            )
            .and_then(|mut s| s.query_map([&o.memory_id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        out.insert(o.memory_id.clone(), ents);
    }
    out
}

/// 候选观察：(观察, 相似度, 实体重合数)，最多 3 个
pub fn candidate_observations(conn: &Connection, m: &MemoryItem) -> Vec<(MemoryItem, f64, usize)> {
    let obs = active_observations(conn, m.space_id.as_deref());
    if obs.is_empty() {
        return Vec::new();
    }
    let ents_m: HashSet<String> = entity::of_item(conn, m).into_iter().map(|e| e.entity).collect();
    let ents = observation_entities(conn, &obs);
    let mut out: Vec<(MemoryItem, f64, usize)> = Vec::new();
    for o in obs {
        if o.memory_id == m.memory_id {
            continue;
        }
        let j = sim(m, &o);
        let ov = ents.get(&o.memory_id).map(|e| entity_overlap(&ents_m, e)).unwrap_or(0);
        if j >= OBS_SIMILAR || ov >= OBS_ENTITIES {
            out.push((o, j, ov));
        }
    }
    out.sort_by(|a, b| (b.1 + b.2 as f64 * 0.1).total_cmp(&(a.1 + a.2 as f64 * 0.1)));
    out.truncate(3);
    out
}

/// 新写入的事实落在哪些观察的范围里：登记为「还没并入」（新鲜度）
pub fn note_pending(conn: &Connection, m: &MemoryItem) {
    if m.layer == "observation" || m.status != "active" || m.archived_at.is_some() {
        return;
    }
    // 没有观察的库不用算（大多数时候）
    let any: bool = conn.query_row("SELECT 1 FROM memory_item WHERE layer = 'observation' AND status = 'active' LIMIT 1", [], |_| Ok(true)).optional().ok().flatten().unwrap_or(false);
    if !any {
        return;
    }
    let now = journal::now_ms();
    for (o, _, _) in candidate_observations(conn, m) {
        if evidence(conn, &o.memory_id).iter().any(|e| e.memory_id == m.memory_id) {
            continue;
        }
        let _ = conn.execute("INSERT OR IGNORE INTO observation_pending (obs_id, memory_id, added_at) VALUES (?1, ?2, ?3)", params![o.memory_id, m.memory_id, now]);
    }
}

/// 显式把一条事实登记为某个观察「还没并入」（Agent / 每小时整理想改写观察时，改成新增事实挂过去，08 第四节第 2 小节）
pub fn mark_pending(conn: &Connection, obs_id: &str, memory_id: &str) {
    if obs_id == memory_id || evidence(conn, obs_id).iter().any(|e| e.memory_id == memory_id) {
        return;
    }
    let _ = conn.execute("INSERT OR IGNORE INTO observation_pending (obs_id, memory_id, added_at) VALUES (?1, ?2, ?3)", params![obs_id, memory_id, journal::now_ms()]);
}

/// 还没并入的新事实条数（已经成了依据、失效、归档的不算）
pub fn pending_count(conn: &Connection, obs_id: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM observation_pending p JOIN memory_item m ON m.memory_id = p.memory_id
         WHERE p.obs_id = ?1 AND m.status = 'active' AND m.archived_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM observation_evidence e WHERE e.obs_id = p.obs_id AND e.memory_id = p.memory_id)",
        [obs_id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

/// 观察的摘要（检索、溯源、界面用）
pub fn summary(conn: &Connection, obs: &MemoryItem) -> Value {
    let rows = evidence(conn, &obs.memory_id);
    json!({
        "proofs": proof_count(&rows),
        "evidence": rows.len(),
        "pending": pending_count(conn, &obs.memory_id),
        "refreshedAt": obs.refreshed_at,
    })
}

/// 观察详情（记忆页 / 溯源）：当前结论、演变、依据（每条带摘录、来源、立场）、证据数、新鲜度、每次改写的版本
pub fn detail(conn: &Connection, obs: &MemoryItem) -> Value {
    let rows = evidence(conn, &obs.memory_id);
    let ids: Vec<String> = rows.iter().map(|r| r.memory_id.clone()).collect();
    let items: HashMap<String, MemoryItem> = store::get_many(conn, &ids).unwrap_or_default().into_iter().map(|m| (m.memory_id.clone(), m)).collect();
    let evolution: String = obs.body.lines().skip_while(|l| l.trim().is_empty() || l.trim() == obs.description.trim()).collect::<Vec<_>>().join("\n");
    let rewrites: Vec<Value> = store::versions(conn, &obs.memory_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v["snapshot"].is_object())
        .map(|v| {
            json!({
                "at": v["createdAt"], "op": v["op"], "actor": v["actor"], "note": v["note"],
                "conclusion": v["snapshot"]["description"], "body": v["snapshot"]["body"],
            })
        })
        .collect();
    json!({
        "conclusion": obs.description,
        "evolution": evolution.trim(),
        "proofs": proof_count(&rows),
        "pending": pending_count(conn, &obs.memory_id),
        "refreshedAt": obs.refreshed_at,
        "evidence": rows.iter().map(|r| {
            let m = items.get(&r.memory_id);
            json!({
                "id": r.memory_id, "stance": r.stance, "echo": r.echo, "addedAt": r.added_at, "dreamId": r.dream_id,
                "quote": r.quote.clone().or_else(|| m.map(quote_of)),
                "title": m.map(|m| m.title.clone()), "kind": m.map(|m| m.kind.clone()), "occurredOn": m.map(|m| m.occurred_on.clone()),
                "source": m.map(recall::source_label), "status": m.map(|m| if m.archived_at.is_some() { "archived".to_string() } else { m.status.clone() }),
            })
        }).collect::<Vec<_>>(),
        "rewrites": rewrites,
    })
}

/// 人在记忆页「合成观察」：选 ≥ 2 条同一空间的有效事实 / 经历，写下结论。owner = human（人写的观察 Dreaming 不能直接改正文）
pub fn create_manual(conn: &Connection, ids: &[String], title: &str, text_in: &str) -> Result<MemoryItem, String> {
    let mut ids: Vec<String> = ids.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    ids.dedup();
    if ids.len() < 2 {
        return Err("观察至少要 2 条依据（单条事实不成观察）".into());
    }
    let (title, body) = (title.trim(), text_in.trim());
    if title.is_empty() || body.is_empty() {
        return Err("要写标题和结论".into());
    }
    let items = store::get_many(conn, &ids)?;
    if items.len() != ids.len() {
        return Err("有的依据找不到了".into());
    }
    if let Some(m) = items.iter().find(|m| m.status != "active" || m.archived_at.is_some()) {
        return Err(format!("「{}」已经不是有效记忆了", m.title));
    }
    if let Some(m) = items.iter().find(|m| m.layer == "observation") {
        return Err(format!("「{}」是观察，不能当依据", m.title));
    }
    let spaces: HashSet<Option<String>> = items.iter().map(|m| m.space_id.clone()).collect();
    if spaces.len() > 1 {
        return Err("依据要在同一个空间里".into());
    }
    let dirs: HashSet<Option<String>> = items.iter().map(|m| m.project_dir.clone()).collect();
    let o = MemoryItem {
        memory_id: journal::new_id("m_"),
        owner: "human".into(),
        writer: "human".into(),
        kind: majority_kind(&items),
        title: title.to_string(),
        description: body.lines().find(|l| !l.trim().is_empty()).unwrap_or(body).trim().to_string(),
        body: body.to_string(),
        project_dir: if dirs.len() == 1 { dirs.into_iter().next().flatten() } else { None },
        occurred_on: items.iter().map(|m| m.occurred_on.clone()).max().unwrap_or_else(store::today),
        trust: store::TRUST_HUMAN,
        layer: "observation".into(),
        space_id: spaces.into_iter().next().flatten(),
        refreshed_at: Some(journal::now_ms()),
        links: ids.clone(),
        ..Default::default()
    };
    let o = store::insert(conn, o, "human")?;
    for m in &items {
        let others: HashSet<String> = ids.iter().filter(|x| **x != m.memory_id).cloned().collect();
        let echo = echo::is_echo_of_any(conn, &m.memory_id, &others);
        add_evidence(conn, &o.memory_id, m, "support", echo, None)?;
    }
    Ok(o)
}

// ─── 规则分诊 ────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum Triage {
    /// 和某个观察的某条依据是同一结论：直接挂上（不调模型）
    Attach { obs_id: String, echo: bool },
    /// 和一条没并入观察的同伴是同一结论：重复，规则合并（不调模型），`drop` 标为被 `keep` 取代
    Duplicate { keep: String, drop: String },
    /// 没有候选观察，也没有同伴：单条事实不成观察
    Skip,
    /// 送模型：候选观察、候选同伴
    Model { observations: Vec<(MemoryItem, f64, usize)>, peers: Vec<(MemoryItem, f64)> },
}

/// 对一条新增 / 改动的事实做分诊
pub fn triage(conn: &Connection, m: &MemoryItem) -> Result<Triage, String> {
    let obs = candidate_observations(conn, m);
    for (o, _, _) in &obs {
        for e in evidence(conn, &o.memory_id).into_iter().filter(|e| e.stance == "support") {
            let Some(x) = store::get(conn, &e.memory_id)? else { continue };
            if x.memory_id != m.memory_id && sim(m, &x) >= gate::DEDUP_SAME && gate::same_conclusion(&x, m) {
                let echo = is_echo_for(conn, &m.memory_id, &o.memory_id);
                return Ok(Triage::Attach { obs_id: o.memory_id.clone(), echo });
            }
        }
    }
    let peers: Vec<(MemoryItem, f64)> = recall::similar(conn, &m.title, &m.description, Some(&m.memory_id), 6)?
        .into_iter()
        .filter(|(p, j)| {
            *j >= PEER_SIMILAR
                && p.layer != "observation"
                && p.status == "active"
                && p.archived_at.is_none()
                && p.space_id == m.space_id
                && observations_of(conn, &p.memory_id).is_empty()
        })
        .collect();
    for (p, j) in &peers {
        if *j >= gate::DEDUP_SAME && p.kind == m.kind && gate::same_conclusion(p, m) && p.owner == "mnemo" && m.owner == "mnemo" {
            // 保留更早、更可靠的那条
            let (keep, drop) = if (p.trust, -p.created_at) >= (m.trust, -m.created_at) { (p, m) } else { (m, p) };
            return Ok(Triage::Duplicate { keep: keep.memory_id.clone(), drop: drop.memory_id.clone() });
        }
    }
    if obs.is_empty() && peers.is_empty() {
        return Ok(Triage::Skip);
    }
    Ok(Triage::Model { observations: obs, peers })
}

// ─── V2 整理信号 ─────────────────────────────────────────────────────────────

static REL_DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(大前天|前天|昨天|今天|明天|后天|大后天|(?:上上|上|这|本|下)(?:周|星期|礼拜)[一二三四五六日天])").unwrap());

fn weekday_index(c: char) -> Option<i64> {
    "一二三四五六日".find(c).map(|i| (i / 3) as i64).or(if c == '天' { Some(6) } else { None })
}

/// 正文里的相对日期（昨天、上周三……）按 `occurred_on` 换成绝对日期（V2，不调模型）。没有可换的返回 None
pub fn absolutize_dates(text_in: &str, occurred_on: &str) -> Option<String> {
    let base = chrono::NaiveDate::parse_from_str(occurred_on, "%Y-%m-%d").ok()?;
    if !REL_DAY.is_match(text_in) {
        return None;
    }
    // 代码块里的不动
    if text_in.contains("```") {
        return None;
    }
    let out = REL_DAY.replace_all(text_in, |c: &regex::Captures| {
        let w = &c[1];
        let offset: Option<i64> = match w {
            "大前天" => Some(-3),
            "前天" => Some(-2),
            "昨天" => Some(-1),
            "今天" => Some(0),
            "明天" => Some(1),
            "后天" => Some(2),
            "大后天" => Some(3),
            _ => (|| {
                let day = weekday_index(w.chars().last().unwrap_or(' '))?;
                let monday = base - chrono::Days::new(base.format("%u").to_string().parse::<u64>().unwrap_or(1) - 1);
                let week: i64 = if w.starts_with("上上") {
                    -2
                } else if w.starts_with('上') {
                    -1
                } else if w.starts_with('下') {
                    1
                } else {
                    0
                };
                let target = monday + chrono::Duration::days(week * 7 + day);
                Some((target - base).num_days())
            })(),
        };
        match offset {
            Some(o) => {
                let d = base + chrono::Duration::days(o);
                format!("{}（{w}）", d.format("%Y-%m-%d"))
            }
            None => w.to_string(),
        }
    });
    let out = out.into_owned();
    (out != text_in).then_some(out)
}

/// 路径类片段（`a/b.rs`、`x.toml`）
fn paths_in(t: &str) -> HashSet<String> {
    entity::extract(t).into_iter().filter(|e| matches!(e.kind, "path" | "file" | "config")).map(|e| e.entity).collect()
}

/// 「被新记忆取代」的预筛：同空间、同类型、相似 ≥ 0.6，新的日期更晚，且数字、路径 / 配置或否定词不同
pub fn superseded_by_newer(conn: &Connection, old: &MemoryItem) -> Result<Vec<MemoryItem>, String> {
    let full = |m: &MemoryItem| format!("{} {}", m.title, m.description);
    let mut out = Vec::new();
    for (n, j) in recall::similar(conn, &old.title, &old.description, Some(&old.memory_id), 6)? {
        if j < PEER_SIMILAR || n.kind != old.kind || n.space_id != old.space_id || n.layer == "observation" || n.occurred_on <= old.occurred_on {
            continue;
        }
        let differs = gate::numbers(&full(&n)) != gate::numbers(&full(old)) || paths_in(&full(&n)) != paths_in(&full(old)) || gate::negations(&full(&n)) != gate::negations(&full(old));
        if differs {
            out.push(n);
        }
    }
    Ok(out)
}

/// 纠正用语
pub const CORRECTION_CUES: [&str; 10] = ["不对", "改成", "不再", "去掉了", "推翻", "改为", "已废弃", "instead", "no longer", "deprecated"];

/// 「会话里被推翻」的预筛：用这条记忆的关键词在它之后的历史会话里窄范围搜，片段里有纠正用语的返回片段
pub fn correction_snippets(m: &MemoryItem, limit: usize) -> Vec<Value> {
    let since = chrono::NaiveDate::parse_from_str(&m.occurred_on, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)).map(|d| d.and_utc().timestamp_millis() + 86_400_000);
    let Some(since) = since else { return Vec::new() };
    let req = crate::retrieval::search::SearchRequest {
        query: m.title.clone(),
        project: Some(m.project_dir.clone().unwrap_or_else(|| "all".into())),
        cwd: m.project_dir.clone(),
        time_from: Some(since),
        top_k: 5,
        ..Default::default()
    };
    let Ok(out) = crate::retrieval::search::search(&req) else { return Vec::new() };
    out.hits
        .into_iter()
        .filter(|h| {
            let t = format!("{} {} {}", h.title, h.summary, h.snippet).to_lowercase();
            CORRECTION_CUES.iter().any(|c| t.contains(c))
        })
        .take(limit)
        .map(|h| json!({ "segment": h.target_id, "session": h.session_id, "snippet": text::truncate_chars(&h.snippet, 240) }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::test_conn;

    fn fact(conn: &Connection, title: &str, desc: &str) -> MemoryItem {
        store::insert(conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: title.into(), description: desc.into(), trust: 0.7, ..Default::default() }, "t").unwrap()
    }

    fn obs(conn: &Connection, title: &str, desc: &str, ev: &[&MemoryItem]) -> MemoryItem {
        let o = store::insert(conn, MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "project".into(), title: title.into(), description: desc.into(), layer: "observation".into(), trust: 0.7, ..Default::default() }, "dream:dr_t").unwrap();
        for m in ev {
            add_evidence(conn, &o.memory_id, m, "support", false, Some("dr_t")).unwrap();
        }
        o
    }

    #[test]
    fn evidence_latest_row_wins_and_proofs_skip_echo() {
        let conn = test_conn();
        let a = fact(&conn, "Dreaming 只核验增量", "最近 14 天发生的和 30 天内用过的");
        let b = fact(&conn, "Dreaming 核验分三级", "V0 规则、V1 模型、V2 整理");
        let o = obs(&conn, "Dreaming 的核验范围", "只核验增量和能核对的", &[&a, &b]);
        assert_eq!(proof_count(&evidence(&conn, &o.memory_id)), 2);
        // 同一立场不重复加
        assert!(!add_evidence(&conn, &o.memory_id, &a, "support", false, None).unwrap());
        // 改立场加新行，旧行不动
        assert!(add_evidence(&conn, &o.memory_id, &a, "history", false, Some("dr_2")).unwrap());
        let rows = evidence(&conn, &o.memory_id);
        assert_eq!(rows.iter().find(|r| r.memory_id == a.memory_id).unwrap().stance, "history");
        assert_eq!(proof_count(&rows), 1);
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM observation_evidence WHERE obs_id = ?1", [&o.memory_id], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        assert_eq!(observations_of(&conn, &b.memory_id), vec![o.memory_id.clone()]);
        assert!(observations_of(&conn, &a.memory_id).is_empty(), "history 立场不算属于");
        assert_eq!(majority_kind(&[a.clone(), b.clone()]), "project");
        let mut p = a.clone();
        p.kind = "pitfall".into();
        assert_eq!(majority_kind(&[p.clone(), p, b]), "pitfall");
    }

    #[test]
    fn triage_branches_and_pending() {
        let conn = test_conn();
        let a = fact(&conn, "构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider");
        let b = fact(&conn, "Webpack 4 在 Node 17 构建失败", "原因是 OpenSSL 3，NODE_OPTIONS 加 legacy provider 解决");
        let o = obs(&conn, "Node 17+ 的 OpenSSL 3 构建问题", "旧构建链在 Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", &[&a, &b]);
        // 和某条依据是同一结论：直接挂上
        let same = store::insert(&conn, MemoryItem { memory_id: String::new(), writer: "agent:codex".into(), ..a.clone() }, "t").unwrap();
        match triage(&conn, &same).unwrap() {
            Triage::Attach { obs_id, echo } => {
                assert_eq!(obs_id, o.memory_id);
                assert!(!echo);
            }
            t => panic!("{t:?}"),
        }
        // 写入时登记为「还没并入」
        assert!(pending_count(&conn, &o.memory_id) >= 1);
        add_evidence(&conn, &o.memory_id, &same, "support", false, None).unwrap();
        assert_eq!(pending_count(&conn, &o.memory_id), 0, "并入后不再算落后");
        // 无关的单条：跳过
        let lone = fact(&conn, "周报每周五下午发", "发到团队群");
        assert!(matches!(triage(&conn, &lone).unwrap(), Triage::Skip));
        // 相关但不同的：送模型
        let near = fact(&conn, "Node 18 构建 OpenSSL 报错", "NODE_OPTIONS 加 legacy provider 之后还要升级 webpack 5");
        assert!(matches!(triage(&conn, &near).unwrap(), Triage::Model { .. }));
    }

    #[test]
    fn relative_dates_become_absolute() {
        // 2026-12-09 是周三
        let out = absolutize_dates("昨天把端口改成 7822，下周一再切回去；今天上线", "2026-12-09").unwrap();
        assert!(out.contains("2026-12-08（昨天）"), "{out}");
        assert!(out.contains("2026-12-14（下周一）"), "{out}");
        assert!(out.contains("2026-12-09（今天）"), "{out}");
        assert_eq!(absolutize_dates("没有相对日期", "2026-12-09"), None);
        let out = absolutize_dates("上周五定的方案", "2026-12-09").unwrap();
        assert!(out.contains("2026-12-04（上周五）"), "{out}");
    }

    #[test]
    fn newer_contradiction_prefilter() {
        let conn = test_conn();
        let mut old = fact(&conn, "MCP HTTP 端口默认 7821", "智忆 MCP 的 HTTP 端口默认是 7821");
        old.occurred_on = "2026-11-01".into();
        let old = store::save(&conn, old, "edit", "t", None).unwrap();
        let newer = fact(&conn, "MCP HTTP 端口默认 7822", "智忆 MCP 的 HTTP 端口默认是 7822");
        let same_num = fact(&conn, "智忆 MCP HTTP 端口默认 7821", "MCP 的 HTTP 端口默认是 7821，可以在设置里改");
        let found: Vec<String> = superseded_by_newer(&conn, &old).unwrap().into_iter().map(|m| m.memory_id).collect();
        assert!(found.contains(&newer.memory_id), "{found:?}");
        assert!(!found.contains(&same_num.memory_id), "数字、路径、否定都一样的不是取代：{found:?}");
    }

    #[test]
    fn manual_observation_and_detail() {
        let conn = test_conn();
        let a = fact(&conn, "构建失败 ERR_OSSL", "Node 17 要设 openssl-legacy-provider");
        let b = fact(&conn, "CI 报 ERR_OSSL", "CI 里也要加 NODE_OPTIONS");
        assert!(create_manual(&conn, &[a.memory_id.clone()], "ERR_OSSL", "结论").is_err(), "单条不成观察");
        let o = create_manual(&conn, &[a.memory_id.clone(), b.memory_id.clone()], "ERR_OSSL 的处理", "设 NODE_OPTIONS=--openssl-legacy-provider\n\n12-03 本机遇到，12-05 CI 也遇到").unwrap();
        assert_eq!((o.layer.as_str(), o.owner.as_str()), ("observation", "human"));
        assert!(create_manual(&conn, &[o.memory_id.clone(), a.memory_id.clone()], "x", "y").is_err(), "观察不能当依据");
        let d = detail(&conn, &o);
        assert_eq!(d["proofs"], 2);
        assert_eq!(d["conclusion"], "设 NODE_OPTIONS=--openssl-legacy-provider");
        assert!(d["evolution"].as_str().unwrap().contains("CI 也遇到"), "{d}");
        let ev = d["evidence"].as_array().unwrap();
        assert!(ev.iter().any(|e| e["title"] == "CI 报 ERR_OSSL" && e["stance"] == "support"), "{d}");
        assert_eq!(observations_of(&conn, &a.memory_id), vec![o.memory_id.clone()]);
        let mut f = store::ListFilter::default();
        f.layers = vec!["observation".into()];
        let (rows, total) = store::list(&conn, &f).unwrap();
        assert_eq!((total, rows[0].memory_id.as_str()), (1, o.memory_id.as_str()));
    }

    #[test]
    fn fresh_observation_over_old_evidence_is_not_stale() {
        let conn = test_conn();
        let a = fact(&conn, "回答用简体中文", "回答用简体中文");
        let b = fact(&conn, "回答一律使用简体中文", "回答一律使用简体中文");
        conn.execute("UPDATE memory_item SET occurred_on = '2024-03-02', last_confirmed_at = NULL", []).unwrap();
        let o = create_manual(&conn, &[a.memory_id.clone(), b.memory_id.clone()], "回答语言", "回答一律用简体中文").unwrap();
        assert_eq!(recall::age_days(&o), 0, "刚整合的观察按整合时间算新鲜度");
        assert!(recall::stale_reason(&o).is_none());
        let old = store::get(&conn, &a.memory_id).unwrap().unwrap();
        assert!(recall::stale_reason(&old).is_some(), "依据本身照旧按年龄提示");
    }
}
