//! 记忆检索（参照 Claude 查看记忆的方式增强；08 第七节补了时间、实体、术语、扩展、重排、折叠）：
//!
//! - 候选（各是一路）：`fts_memory` BM25（标题 3 / 描述 2 / 正文 1）＋ 代码符号子串兜底 ＋ 可选向量（`vectors.db` 的 `memory_vec`）
//!   ＋ 实体路线（共享文件名、符号、项目名，权重 0.5）＋ 中英术语（同义词，权重 0.5）＋ 时间路线（查询里的「昨天」「上周」解析成窗口，
//!   窗口内的按相关度排，权重 1）＋ 一跳扩展（关联、观察依据、同页引用，权重 0.3，深度 mid / high 才做）；
//! - 融合：RRF（k = 10），再乘可靠度（疑似过期减一档）、时间衰减（按最后确认 / 发生日期）、本项目加权、使用、覆盖率；
//! - 规则重排前 30 名：短语、标题覆盖、实体重合、意图 × 类型、观察层，有界因子 0.8～1.25；
//! - 折叠：观察和它的依据同时命中只留观察；同一来源家族（同会话、同原生文件、互为回声）只留得分最高的一条，其余进 `folded`；
//! - 失效 / 被取代的默认不返回，命中被取代的条目时换成取代它的那条；`as_of` 时点查询只要那天有效的；
//! - 返回「索引行」（标题、一句话描述、日期、来源、可靠度、时效、层级），正文另取（`memory_get`）。
//!
//! 每项优化单独开关（设置 → 索引，`RetrievalFeatures`），检索回放逐项对比。不用模型。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use crate::retrieval::{embed, journal, text, timeq};
use crate::settings::RetrievalFeatures;

const RRF_K: f64 = 10.0;
/// 超过这么多天没确认（也没更新）标「可能过时」
const STALE_DAYS: i64 = 90;
/// 实体、术语两路的权重
const SIDE_ROUTE_WEIGHT: f64 = 0.5;
/// 一跳扩展的权重
const EXPAND_WEIGHT: f64 = 0.3;
/// 一跳扩展从融合后的前几名出发
const EXPAND_FROM: usize = 20;
/// 规则重排只排前几名
const RERANK_TOP: usize = 30;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RecallRequest {
    pub query: String,
    pub since: Option<String>,
    pub until: Option<String>,
    pub agent: Option<String>,
    pub kinds: Vec<String>,
    pub owners: Vec<String>,
    /// auto（默认，本项目加权）/ strict（只要本项目和全局）/ all / 项目目录
    pub project: Option<String>,
    pub cwd: Option<String>,
    pub top_k: Option<usize>,
    /// 也返回失效、被取代、标为错误的
    pub include_inactive: bool,
    /// 向量：none / local（只用本机模型）/ all（默认）
    pub vectors: Option<String>,
    /// 也返回 Dreaming 核验为「与事实不符」的（默认不返回，只在 mismatches 里给出警示）
    pub include_mismatches: bool,
    /// 也返回已软归档的（默认不返回）
    pub include_archived: bool,
    /// 时间说法的基准日期 YYYY-MM-DD（默认今天；检索回放传当时的提问日期）
    pub anchor_date: Option<String>,
    /// 检索深度 low / mid（默认）/ high：候选池 100 / 200 / 400，mid 和 high 做一跳扩展
    pub budget: Option<String>,
    /// 时点查询 YYYY-MM-DD：只要那天有效的记忆（发生在那天或之前、那天还没被取代 / 到期）
    pub as_of: Option<String>,
    /// 各项优化的开关（默认按设置；检索回放对比时逐项关）
    pub features: Option<RetrievalFeatures>,
    /// 外部调用方的目录范围（08 第九节）：看不到的项目的记忆不返回、也不折叠进结果；None = 不限（界面、后台）
    #[serde(skip)]
    pub scope: Option<super::connector::Scope>,
}

/// 折叠进某条结果的记忆
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folded {
    pub id: String,
    pub title: String,
    /// evidence（观察的依据）/ same_session / same_file / echo
    pub why: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallHit {
    pub item: MemoryItem,
    pub score: f64,
    /// 查询关键词有多大比例出现在这条记忆里
    pub coverage: f64,
    /// 命中的路线：lexical / code / vector / entity / glossary / time / expand
    pub via: Vec<String>,
    /// 命中的是被它取代的旧条目
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// 折叠进来的：观察的依据、同源的其他记忆
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded: Vec<Folded>,
    /// 这条事实是某个有效观察的依据（观察本身没进结果时提示）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<String>,
}

impl RecallHit {
    pub fn new(item: MemoryItem, score: f64, coverage: f64, via: Vec<String>, replaces: Option<String>) -> Self {
        RecallHit { item, score, coverage, via, replaces, folded: Vec::new(), observation: None }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallOutput {
    pub hits: Vec<RecallHit>,
    /// 命中了但被核验为「与事实不符」的条目（默认不进 hits，作为纠偏警示返回）
    pub mismatches: Vec<RecallHit>,
    pub terms: Vec<String>,
    pub vector_models: Vec<String>,
    /// 认出的时间窗口（「2026-11-30～2026-12-06」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// 术语扩展加上的同义词
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub synonyms: Vec<String>,
}

/// 检索深度
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Budget {
    Low,
    Mid,
    High,
}

impl Budget {
    pub fn of(s: Option<&str>) -> Self {
        match s.map(|x| x.trim().to_ascii_lowercase()).as_deref() {
            Some("low") => Budget::Low,
            Some("high") => Budget::High,
            _ => Budget::Mid,
        }
    }

    /// 候选池（词法一路）；其余各路取一半
    pub fn pool(self) -> usize {
        match self {
            Budget::Low => 100,
            Budget::Mid => 200,
            Budget::High => 400,
        }
    }

    pub fn expands(self) -> bool {
        self != Budget::Low
    }
}

fn under(cwd: &str, project: &str) -> bool {
    let (a, b) = (cwd.trim_end_matches('/'), project.trim_end_matches('/'));
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

pub fn age_days(item: &MemoryItem) -> i64 {
    let today = chrono::Local::now().date_naive();
    let occurred = chrono::NaiveDate::parse_from_str(&item.occurred_on, "%Y-%m-%d").unwrap_or(today);
    // 观察每次整合（Dreaming 或人工合成）都按依据重新核对过结论，整合时间也算一次确认
    let confirmed = item.last_confirmed_at.into_iter().chain(item.refreshed_at).max().map(store::date_of_ms).and_then(|d| chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok());
    let latest = confirmed.map(|c| c.max(occurred)).unwrap_or(occurred);
    (today - latest).num_days().max(0)
}

/// 记忆的全文（分词、覆盖率、向量用）
fn item_text(m: &MemoryItem) -> String {
    format!("{}\n{}\n{}", m.title, m.description, m.body)
}

/// 词法检索（BM25 列加权），先按状态 / 归档过滤再取前 `limit`
fn lexical_ids(conn: &Connection, terms: &[String], limit: usize, inactive: bool, archived: bool) -> Result<Vec<String>, String> {
    let Some(m) = text::terms_match(terms) else { return Ok(Vec::new()) };
    let mut stmt = conn
        .prepare(&format!(
            "SELECT i.memory_id FROM fts_memory f JOIN memory_item i ON i.rowid = f.rowid WHERE fts_memory MATCH ?1
               AND (i.status IN ('active', 'superseded') OR ?2) AND (i.archived_at IS NULL OR ?3)
             ORDER BY bm25(fts_memory, 3.0, 2.0, 1.0), i.memory_id LIMIT {limit}"
        ))
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = stmt.query_map(params![m, inactive, archived], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect();
    Ok(ids)
}

/// 一跳扩展的邻居：关联（links）、观察依据 / 所属观察、被同一问题页引用的
fn neighbors(conn: &Connection, item: &MemoryItem) -> Vec<String> {
    let mut out: Vec<String> = item.links.iter().filter(|l| l.starts_with("m_")).cloned().collect();
    if item.layer == "observation" {
        out.extend(super::observe::evidence(conn, &item.memory_id).into_iter().filter(|e| e.stance != "history").map(|e| e.memory_id));
    } else {
        out.extend(super::observe::observations_of(conn, &item.memory_id));
    }
    out.extend(super::wiki::co_cited(conn, &item.memory_id, 5));
    let mut seen = HashSet::new();
    out.retain(|x| *x != item.memory_id && seen.insert(x.clone()));
    out.truncate(8);
    out
}

/// 查询的意图（规则）：怎么办 → solution / pitfall；偏好 → user / feedback；为什么 / 决定 → project / 观察
fn intent_kinds(content: &str) -> HashSet<&'static str> {
    let q = content.to_lowercase();
    let any = |ws: &[&str]| ws.iter().any(|w| q.contains(w));
    let mut out = HashSet::new();
    if any(&["怎么", "如何", "怎样", "报错", "失败", "不行", "出错", "错误", "解决", "how to", "how do", "error", "fail", "crash", "fix "]) {
        out.extend(["solution", "pitfall"]);
    }
    if any(&["偏好", "习惯", "喜欢", "不要", "别再", "别用", "别把", "讨厌", "prefer", "habit", "don't", "do not"]) {
        out.extend(["user", "feedback"]);
    }
    if any(&["为什么", "为何", "决定", "方案", "定了", "定的", "选型", "why ", "decision", "decide", "chose"]) {
        out.extend(["project", "observation"]);
    }
    out
}

/// 查询里引号括起来的短语
fn quoted_phrases(content: &str) -> Vec<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"[「“"‘'`]([^」”"’'`]{2,40})[」”"’'`]"#).unwrap());
    RE.captures_iter(content).map(|c| c[1].trim().to_lowercase()).filter(|p| p.chars().count() >= 2).collect()
}

struct RerankCtx {
    phrase: String,
    quoted: Vec<String>,
    terms: Vec<String>,
    entities: HashSet<String>,
    intent: HashSet<&'static str>,
}

/// 规则重排的有界因子（0.8～1.25）
fn rerank_factor(h: &RecallHit, ents: Option<&HashSet<String>>, cx: &RerankCtx) -> f64 {
    let title = h.item.title.to_lowercase();
    let desc = h.item.description.to_lowercase();
    let mut f = 1.0;
    if !cx.phrase.is_empty() && (title.contains(&cx.phrase) || desc.contains(&cx.phrase)) {
        f *= 1.12;
    } else if cx.quoted.iter().any(|p| title.contains(p) || desc.contains(p)) {
        f *= 1.08;
    }
    if !cx.terms.is_empty() {
        let tc = cx.terms.iter().filter(|t| title.contains(t.as_str())).count() as f64 / cx.terms.len() as f64;
        f *= 0.92 + 0.12 * tc;
    }
    if let Some(e) = ents {
        let n = e.intersection(&cx.entities).count().min(3);
        f *= 1.0 + 0.04 * n as f64;
    }
    let observation = h.item.layer == "observation";
    if cx.intent.contains(h.item.kind.as_str()) || (observation && cx.intent.contains("observation")) {
        f *= 1.1;
    }
    if observation {
        f *= 1.05;
    }
    f.clamp(0.8, 1.25)
}

/// 同源家族：同一会话写的、同一份原生文件、互为回声（观察和人工写的不折）
fn same_family(a: &MemoryItem, b: &MemoryItem, echoes: &HashSet<(String, String)>) -> Option<&'static str> {
    if a.layer == "observation" || b.layer == "observation" || a.owner == "human" || b.owner == "human" {
        return None;
    }
    if echoes.contains(&(a.memory_id.clone(), b.memory_id.clone())) || echoes.contains(&(b.memory_id.clone(), a.memory_id.clone())) {
        return Some("echo");
    }
    if a.caller_session_id.is_some() && a.caller_session_id == b.caller_session_id {
        return Some("same_session");
    }
    let base = |p: &Option<String>| p.as_deref().map(|x| x.split('#').next().unwrap_or(x).to_string());
    if a.native_path.is_some() && base(&a.native_path) == base(&b.native_path) {
        return Some("same_file");
    }
    None
}

/// 观察优先 + 依据折叠 + 同源折叠（输入已按分数排好）
fn fold(conn: &Connection, hits: Vec<RecallHit>) -> Vec<RecallHit> {
    let ids: Vec<String> = hits.iter().map(|h| h.item.memory_id.clone()).collect();
    let evidence_of: HashMap<String, HashSet<String>> = hits
        .iter()
        .filter(|h| h.item.layer == "observation")
        .map(|h| (h.item.memory_id.clone(), super::observe::evidence(conn, &h.item.memory_id).into_iter().filter(|e| e.stance != "history").map(|e| e.memory_id).collect()))
        .collect();
    let mut echoes: HashSet<(String, String)> = HashSet::new();
    if ids.len() > 1 {
        let marks = vec!["?"; ids.len()].join(",");
        let sql = format!("SELECT memory_id, echo_of FROM memory_echo WHERE memory_id IN ({marks}) AND echo_of IN ({marks})");
        let args: Vec<&dyn rusqlite::ToSql> = ids.iter().chain(ids.iter()).map(|s| s as &dyn rusqlite::ToSql).collect();
        if let Ok(mut st) = conn.prepare(&sql) {
            if let Ok(rows) = st.query_map(args.as_slice(), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                echoes.extend(rows.flatten());
            }
        }
    }
    let fold_into = |k: &mut RecallHit, h: RecallHit, why: &'static str| {
        k.folded.push(Folded { id: h.item.memory_id.clone(), title: h.item.title.clone(), why });
        k.folded.extend(h.folded);
    };
    let mut kept: Vec<RecallHit> = Vec::new();
    for h in hits {
        // 已留下的观察的依据 → 折进观察
        if let Some(k) = kept.iter_mut().find(|k| evidence_of.get(&k.item.memory_id).is_some_and(|e| e.contains(&h.item.memory_id))) {
            fold_into(k, h, "evidence");
            continue;
        }
        // 观察排在它的依据后面 → 观察顶替最前那条依据的位置，依据折进观察
        if let Some(ev) = evidence_of.get(&h.item.memory_id) {
            let pos: Vec<usize> = kept.iter().enumerate().filter(|(_, k)| ev.contains(&k.item.memory_id)).map(|(i, _)| i).collect();
            if let Some(&first) = pos.first() {
                let mut obs = h;
                obs.score = obs.score.max(kept[first].score);
                let mut taken: Vec<RecallHit> = pos.iter().rev().map(|&i| kept.remove(i)).collect();
                taken.reverse();
                for t in taken {
                    fold_into(&mut obs, t, "evidence");
                }
                kept.insert(first, obs);
                continue;
            }
        }
        if let Some((k, why)) = kept.iter_mut().find_map(|k| same_family(&k.item, &h.item, &echoes).map(|w| (k, w))) {
            fold_into(k, h, why);
            continue;
        }
        kept.push(h);
    }
    kept
}

/// 时点查询：这条记忆那天是否有效（发生在那天或之前；那天还没被取代 / 标过时；没过到期日；
/// 那天还没被人工归档 / 整合归档——久未使用的自动归档只是变冷，不算失效）。
/// 到期日 `valid_until` 当天仍有效，和遗忘日检、Dreaming 退役（`valid_until < 今天`）一个口径
pub(crate) fn valid_on(m: &MemoryItem, day: &str) -> bool {
    if m.occurred_on.as_str() > day || matches!(m.status.as_str(), "rejected" | "invalid") {
        return false;
    }
    if m.valid_to.is_some_and(|t| store::date_of_ms(t).as_str() <= day) {
        return false;
    }
    let auto_archived = m.archive_reason.as_deref().is_some_and(|r| super::forget::AUTO_REASONS.contains(&r));
    if !auto_archived && m.archived_at.is_some_and(|t| store::date_of_ms(t).as_str() <= day) {
        return false;
    }
    !m.valid_until.as_deref().is_some_and(|u| u < day)
}

pub fn search(conn: &Connection, req: &RecallRequest) -> Result<RecallOutput, String> {
    search_inner(conn, req, false)
}

pub fn search_hook(conn: &Connection, req: &RecallRequest) -> Result<RecallOutput, String> {
    search_inner(conn, req, true)
}

fn search_inner(conn: &Connection, req: &RecallRequest, hook: bool) -> Result<RecallOutput, String> {
    let query = req.query.trim();
    if query.is_empty() {
        return Err("query 不能为空".into());
    }
    let settings = crate::settings::load();
    let feats = req.features.clone().unwrap_or_else(|| settings.retrieval.features.clone());
    let top_k = req.top_k.unwrap_or(5).clamp(1, 50);
    let budget = Budget::of(req.budget.as_deref());
    let pool = budget.pool();
    let as_of = req.as_of.as_deref().and_then(|d| store::normalize_date(d).ok());
    // 时点查询要看当时有效、现在已归档的
    let (inactive, archived) = (req.include_inactive, req.include_archived || as_of.is_some());

    // 时间说法：解析成窗口，从查询里拿掉（「昨天」不当关键词）
    let window = if feats.time_route { timeq::parse(query, timeq::anchor_of(req.anchor_date.as_deref())) } else { None };
    let stripped = window.as_ref().map(|w| timeq::strip(query, w));
    let content: &str = stripped.as_deref().unwrap_or(query);
    let terms = if content.is_empty() { Vec::new() } else { text::query_tokens(content, true, true) };
    let mut ranks: Vec<(String, Vec<String>, f64)> = Vec::new(); // (路线, 有序 ID, 权重)

    // 1. 词法：BM25 列加权
    let lexical = lexical_ids(conn, &terms, pool, inactive, archived)?;
    if !lexical.is_empty() {
        ranks.push(("lexical".into(), lexical, 1.0));
    }
    // 2. 代码符号、报错码、路径：子串兜底（记忆条目不多，直接扫）
    let code: Vec<String> = text::trigram_terms(content).into_iter().filter(|t| text::is_code_like(t)).map(|t| t.to_lowercase()).collect();
    if !code.is_empty() {
        let mut stmt = conn
            .prepare("SELECT memory_id, lower(title || ' ' || description || ' ' || body) FROM memory_item WHERE (status IN ('active', 'superseded') OR ?1) AND (archived_at IS NULL OR ?2) ORDER BY memory_id")
            .map_err(|e| e.to_string())?;
        let mut hits: Vec<(String, usize)> = stmt
            .query_map(params![inactive, archived], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|(id, t)| {
                let n = code.iter().filter(|c| t.contains(c.as_str())).count();
                (n > 0).then_some((id, n))
            })
            .collect();
        hits.sort_by(|a, b| b.1.cmp(&a.1));
        ranks.push(("code".into(), hits.into_iter().map(|h| h.0).take(pool / 2).collect(), 1.0));
    }
    // 3. 向量
    let mut vector_models = Vec::new();
    let mode = req.vectors.as_deref().unwrap_or("all");
    if hook || mode == "all" {
        let ids = super::viking_sync::find_scoped(conn, "memory", query, hook);
        if !ids.is_empty() {
            vector_models.push("OpenViking".to_owned());
            ranks.push(("openviking".into(), ids, 1.0));
        }
    }
    if mode != "none" && super::viking_sync::local_vectors(conn) {
        let vq = if content.is_empty() { query } else { content };
        for model in embed::active_models(None).into_iter().filter(|m| mode == "all" || m.is_local()) {
            let Ok(qv) = embed::embed_query(&model, vq) else { continue };
            // 先按状态 / 归档过滤再取（和词法检索一样），失效、归档的条目不占名额
            let set = memory_vectors(conn, &model.model_id, inactive, archived);
            if set.is_empty() {
                continue;
            }
            let mut scored: Vec<(String, f32)> = set.iter().map(|(id, v)| (id.clone(), embed::cosine(&qv, v))).filter(|(_, c)| *c as f64 >= model.min_cosine).collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            vector_models.push(model.model_id.clone());
            ranks.push(("vector".into(), scored.into_iter().take(pool / 2).map(|s| s.0).collect(), model.weight));
        }
    }
    // 4. 实体：查询和记忆共享文件名、符号、项目名等（按稀有度排）
    let q_entities: Vec<String> = if (feats.entity_route || feats.rerank) && !content.is_empty() { super::entity::of_query(conn, content) } else { Vec::new() };
    if feats.entity_route && !q_entities.is_empty() {
        let ids = super::entity::sharing_live(conn, &q_entities, pool / 2, inactive, archived);
        if !ids.is_empty() {
            ranks.push(("entity".into(), ids, SIDE_ROUTE_WEIGHT));
        }
    }
    // 5. 中英术语：同义词单独一路
    let synonyms = if feats.glossary && !content.is_empty() { super::glossary::expand(content, &settings.retrieval.glossary) } else { Vec::new() };
    if !synonyms.is_empty() {
        let ids = lexical_ids(conn, &synonyms, pool / 2, inactive, archived)?;
        if !ids.is_empty() {
            ranks.push(("glossary".into(), ids, SIDE_ROUTE_WEIGHT));
        }
    }
    // 6. 时间：窗口内的候选按它在其他路线里的最好名次排（不按新近度）；只有时间说法时窗口内按日期新到旧
    if let Some(w) = &window {
        let in_window: Vec<String> = conn
            .prepare(
                "SELECT memory_id FROM memory_item WHERE occurred_on BETWEEN ?1 AND ?2 AND (status IN ('active', 'superseded') OR ?3) AND (archived_at IS NULL OR ?4)
                 ORDER BY occurred_on DESC, updated_at DESC, memory_id",
            )
            .and_then(|mut s| s.query_map(params![w.from_str(), w.to_str(), inactive, archived], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .map_err(|e| e.to_string())?;
        let set: HashSet<&String> = in_window.iter().collect();
        let mut best: HashMap<String, usize> = HashMap::new();
        for (_, ids, _) in &ranks {
            for (i, id) in ids.iter().enumerate() {
                if set.contains(id) {
                    let e = best.entry(id.clone()).or_insert(i);
                    *e = (*e).min(i);
                }
            }
        }
        let ids: Vec<String> = if terms.is_empty() && code.is_empty() {
            in_window.into_iter().take(pool / 2).collect()
        } else {
            let mut v: Vec<(String, usize)> = best.into_iter().collect();
            v.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            v.into_iter().map(|x| x.0).collect()
        };
        if !ids.is_empty() {
            ranks.push(("time".into(), ids, 1.0));
        }
    }

    // RRF
    let mut fused: HashMap<String, (f64, Vec<String>)> = HashMap::new();
    let add = |fused: &mut HashMap<String, (f64, Vec<String>)>, route: &str, ids: &[String], w: f64| {
        for (i, id) in ids.iter().enumerate() {
            let e = fused.entry(id.clone()).or_insert((0.0, Vec::new()));
            e.0 += w / (RRF_K + i as f64 + 1.0);
            if !e.1.iter().any(|r| r == route) {
                e.1.push(route.to_string());
            }
        }
    };
    for (route, ids, w) in &ranks {
        add(&mut fused, route, ids, *w);
    }
    // 7. 一跳扩展：从融合后的前 20 名沿关联、观察依据、同页引用走一步
    if feats.expand && budget.expands() && !fused.is_empty() {
        let mut top: Vec<(&String, f64)> = fused.iter().map(|(id, (s, _))| (id, *s)).collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let from: Vec<String> = top.into_iter().take(EXPAND_FROM).map(|(id, _)| id.clone()).collect();
        let from_set: HashSet<&String> = from.iter().collect();
        let mut out: Vec<String> = Vec::new();
        for id in &from {
            let Some(item) = store::get(conn, id)? else { continue };
            for n in neighbors(conn, &item) {
                if !from_set.contains(&n) && !out.contains(&n) {
                    out.push(n);
                }
            }
            if out.len() >= pool / 4 {
                break;
            }
        }
        add(&mut fused, "expand", &out, EXPAND_WEIGHT);
    }

    let filter = store::ListFilter { since: req.since.clone(), until: req.until.clone(), ..Default::default() };
    let project_mode = req.project.as_deref().unwrap_or("auto");
    // global：只要全局记忆（没有项目目录的调用方、目录范围外，08 第九节）
    let global_only = project_mode == "global";
    let cwd = match project_mode {
        "auto" | "strict" | "all" => req.cwd.clone(),
        "global" => None,
        dir => Some(dir.to_string()),
    };
    let strict = project_mode == "strict" || (!matches!(project_mode, "auto" | "all" | "global"));
    let half_life = settings.retrieval.half_life_days.max(1.0);
    let boost = settings.retrieval.same_project_boost;
    // 同 Project（最高）> 同 Space 的关联 Project（中高）> 全局
    let cwd_space = cwd.as_deref().and_then(|c| super::space::space_of_existing(conn, c));
    let mut mismatches: Vec<RecallHit> = Vec::new();
    // 覆盖率：记忆里出现查询词本身或它的同义词都算
    let term_syn: Vec<(String, Vec<String>)> = terms
        .iter()
        .map(|t| (t.clone(), if feats.glossary { super::glossary::synonyms_of(t, &settings.retrieval.glossary) } else { Vec::new() }))
        .collect();

    // 遗忘曲线（08 第八节）：开着「按激活排序」时，新近度按激活算（常用的旧条目不再因为年纪掉分），采用加成不再另算
    let forgetting = &settings.memory.forgetting;
    let by_activation = forgetting.enabled && forgetting.rank_by_activation;
    let fcx = super::forget::Ctx::with_usage(conn, super::usage::UsageMap::load(conn), by_activation);
    let usage = &fcx.usage;
    let now = journal::now_ms();
    let mut hits: Vec<RecallHit> = Vec::new();
    let mut seen = HashSet::new();
    // HashMap 的遍历顺序不固定：按融合分、ID 排好再处理（同分、取代链去重时结果才稳定）
    let mut fused: Vec<(String, (f64, Vec<String>))> = fused.into_iter().collect();
    fused.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
    for (id, (rrf, via)) in fused {
        let Some(mut item) = store::get(conn, &id)? else { continue };
        let mut replaces = None;
        if let Some(day) = as_of.as_deref() {
            // 时点查询：不换成取代者，只看那天是否有效
            if !valid_on(&item, day) && !req.include_inactive {
                continue;
            }
        } else if item.status == "superseded" && !req.include_inactive {
            // 被取代的换成取代它的那条（最多追 5 层）
            let mut cur = item.clone();
            for _ in 0..5 {
                let Some(next) = cur.superseded_by.clone() else { break };
                let Some(n) = store::get(conn, &next)? else { break };
                cur = n;
                if cur.status == "active" {
                    break;
                }
            }
            if cur.status != "active" {
                continue;
            }
            replaces = Some(item.memory_id.clone());
            item = cur;
        } else if item.status != "active" && !req.include_inactive {
            continue;
        }
        if item.archived_at.is_some() && !req.include_archived && as_of.is_none() {
            continue;
        }
        if !seen.insert(item.memory_id.clone()) {
            continue;
        }
        // 目录范围：看不到的项目的记忆连同它的取代链都不给
        if req.scope.as_ref().is_some_and(|s| !s.sees_item(&item)) {
            continue;
        }
        // 过滤
        if filter.since.as_deref().is_some_and(|s| item.occurred_on.as_str() < s) || filter.until.as_deref().is_some_and(|u| item.occurred_on.as_str() > u) {
            continue;
        }
        if req.agent.as_deref().is_some_and(|a| !a.is_empty() && item.agent.as_deref() != Some(a)) {
            continue;
        }
        if !req.kinds.is_empty() && !req.kinds.contains(&item.kind) {
            continue;
        }
        if !req.owners.is_empty() && !req.owners.contains(&item.owner) {
            continue;
        }
        let global = item.project_dir.is_none() || matches!(item.kind.as_str(), "user" | "feedback");
        let same = match (&cwd, &item.project_dir) {
            (Some(c), Some(p)) => under(c, p),
            _ => false,
        };
        let same_space = !same && cwd_space.is_some() && item.space_id == cwd_space;
        if (strict && cwd.is_some() && !global && !same && !same_space) || (global_only && !global) {
            continue;
        }
        // 打分
        let full = item_text(&item);
        let lower = full.to_lowercase();
        let toks = text::token_set(&full);
        let has = |t: &str| toks.contains(t) || lower.contains(t);
        let coverage = if term_syn.is_empty() { 0.0 } else { term_syn.iter().filter(|(t, syn)| has(t) || syn.iter().any(|s| has(s))).count() as f64 / term_syn.len() as f64 };
        let age = age_days(&item) as f64;
        // 保底条目（人工 / 已确认的偏好）不衰减；落在查询时间窗口里的也不按新近度衰减（问的就是那段时间）
        let in_window = window.as_ref().is_some_and(|w| w.contains(&item.occurred_on));
        let recency = if store::is_protected(&item) || in_window {
            1.0
        } else if by_activation {
            super::forget::recency(super::forget::activation(&item, &fcx, now, forgetting).a)
        } else {
            0.5 + 0.5 * 0.5f64.powf(age / half_life)
        };
        // 疑似过期（V0 / V2 标的 stale）可靠度减一档，降级不累加
        let trust = 0.4 + 0.6 * super::anchor::effective_trust(&item).clamp(0.0, 1.0);
        let project = if same { boost } else if same_space { 1.0 + (boost - 1.0) / 2.0 } else { 1.0 };
        let used = super::usage::factor_with(usage.get(&item.memory_id), &item, by_activation);
        let score = rrf * trust * recency * project * used * (0.6 + 0.4 * coverage);
        let hit = RecallHit::new(item, score, coverage, via, replaces);
        if hit.item.verify_status == "fact_mismatch" && !req.include_mismatches && !req.include_inactive {
            mismatches.push(hit);
        } else {
            hits.push(hit);
        }
    }
    let by_score = |a: &RecallHit, b: &RecallHit| b.score.total_cmp(&a.score).then_with(|| a.item.memory_id.cmp(&b.item.memory_id));
    hits.sort_by(by_score);
    // 规则重排前 30 名
    if feats.rerank && !hits.is_empty() {
        let n = hits.len().min(RERANK_TOP);
        let ids: Vec<String> = hits[..n].iter().map(|h| h.item.memory_id.clone()).collect();
        let ent_sets = super::entity::sets_of(conn, &ids);
        let phrase = content.trim().to_lowercase();
        let cx = RerankCtx {
            phrase: if (2..=40).contains(&phrase.chars().count()) { phrase } else { String::new() },
            quoted: quoted_phrases(content),
            terms: terms.clone(),
            entities: q_entities.iter().cloned().collect(),
            intent: intent_kinds(content),
        };
        for h in hits[..n].iter_mut() {
            h.score *= rerank_factor(h, ent_sets.get(&h.item.memory_id), &cx);
        }
        hits.sort_by(by_score);
    }
    if feats.fold {
        hits = fold(conn, hits);
    }
    hits.truncate(top_k);
    // 只命中了依据、观察本身不在结果里：提示属于哪个观察
    let in_hits: HashSet<String> = hits.iter().map(|h| h.item.memory_id.clone()).collect();
    for h in hits.iter_mut().filter(|h| h.item.layer != "observation") {
        h.observation = super::observe::observations_of(conn, &h.item.memory_id).into_iter().find(|o| !in_hits.contains(o));
    }
    mismatches.sort_by(by_score);
    mismatches.truncate(3);
    Ok(RecallOutput { hits, mismatches, terms, vector_models, window: window.map(|w| w.label()), synonyms })
}

/// 来源的说明：智忆·模型汇总 / 智忆·Claude Code 写入 / Codex 原生记忆 / 人工
pub fn source_label(m: &MemoryItem) -> String {
    match m.owner.as_str() {
        "human" if m.writer.starts_with("import:") => format!("导入·{}", import_source_name(&m.writer["import:".len()..])),
        "human" => "人工".into(),
        "agent_native" => format!("{} 原生记忆", agent_name(m.agent.as_deref().unwrap_or("agent"))),
        _ if m.writer.starts_with("model:") => "智忆·模型汇总".into(),
        _ => format!("智忆·{} 写入", m.writer.trim_start_matches("agent:")),
    }
}

/// 导入来源（writer = import:来源）的显示名，和界面 IMPORT_SOURCES 对应
pub fn import_source_name(id: &str) -> String {
    match id {
        "chatgpt" => "ChatGPT",
        "gemini" => "Gemini",
        "claude" => "Claude",
        "doubao" => "豆包",
        "kimi" => "Kimi",
        "deepseek" => "DeepSeek",
        "qwen" => "通义千问",
        "yuanbao" => "元宝",
        "other" => "其他 AI",
        other => other,
    }
    .into()
}

pub fn agent_name(id: &str) -> String {
    match id {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "qoder" => "Qoder (Global)",
        "qoder_cn" => "Qoder CN",
        "workbuddy" => "WorkBuddy",
        "qwenwork" => "千问办公",
        "hermes" => "Hermes",
        "opencode" => "OpenCode",
        "openclaw" => "OpenClaw",
        "dsh" => "DeepSeek Harness",
        "agy" => "Antigravity",
        "muse" => "Muse",
        "cma" => "Claude Managed Agents",
        "cursor" => "Cursor",
        "windsurf" => "Windsurf",
        "gemini" => "Gemini CLI",
        "codebuddy" => "CodeBuddy Code",
        "qwen" => "Qwen Code",
        "droid" => "Factory Droid",
        "iflow" => "iFlow CLI",
        "trae" => "Trae",
        "trae_cn" => "Trae CN",
        "kimi" => "Kimi Code",
        "kiro" => "Kiro",
        "cline" => "Cline",
        "copilot" => "GitHub Copilot",
        "pi" => "Pi",
        "mcode" => "MiniMax Code",
        "octop" => "Octop",
        "cli" => "CLI",
        other => other,
    }
    .to_string()
}

pub fn age_label(days: i64) -> String {
    match days {
        0 => "今天".into(),
        1 => "昨天".into(),
        d if d < 30 => format!("{d} 天前"),
        d if d < 365 => format!("{} 个月前", d / 30),
        d => format!("{} 年前", d / 365),
    }
}

/// 可能过时的原因（没有返回 None）
pub fn stale_reason(m: &MemoryItem) -> Option<String> {
    match m.status.as_str() {
        "superseded" => return Some("已被新记忆取代".into()),
        "invalid" => return Some("原文件已删除".into()),
        "rejected" => return Some("人工标为错误".into()),
        _ => {}
    }
    if m.review.as_deref() == Some("pending") && m.trust < 0.5 {
        return Some("有 Agent 标为错误或过时，待人工复核".into());
    }
    // 离线核验标的疑似过期优先（带上缺了什么或文件何时变动，引导 Agent 读时核验）；单纯看年龄的提示只在没有核验结论时给
    if m.verify_status == "stale" {
        let note = m.verify_note.as_deref().map(|n| text::truncate_chars(n, 160)).unwrap_or_else(|| "离线核验发现可能已过时".into());
        return Some(format!("疑似过期：{note}；采用前先核实，核完用 memory_annotate 标 accurate 或 outdated"));
    }
    if m.verify_status != "unverified" {
        return None;
    }
    let days = age_days(m);
    (days > STALE_DAYS).then(|| format!("{days} 天没有确认过，引用前先核实"))
}

/// 给 Agent 的索引行（紧凑）
pub fn index_line(m: &MemoryItem) -> Value {
    let days = age_days(m);
    let mut v = json!({
        "id": m.memory_id,
        "kind": m.kind,
        "layer": m.layer,
        "title": m.title,
        "description": m.description,
        "date": m.occurred_on,
        "age": age_label(days),
        "source": source_label(m),
        "trust": (m.trust * 100.0).round() / 100.0,
        "project": m.project_dir.as_deref().and_then(|p| p.rsplit('/').next()),
        "stale": stale_reason(m),
        "pending_review": (m.review.as_deref() == Some("pending")).then_some(true),
        "links": m.links,
        "verify_status": (m.verify_status != "unverified").then_some(m.verify_status.as_str()),
        "fact_warning": fact_warning(m),
        "archived": archived_label(m),
    });
    // 没有的可选字段不输出（省 token，也不让 Agent 把 null 当成一种状态）
    if let Some(o) = v.as_object_mut() {
        o.retain(|_, x| !x.is_null());
    }
    v
}

/// 归档原因的说明
pub fn archive_reason_label(reason: &str) -> &'static str {
    match reason {
        "unused_180d" => "180 天没被用过",
        "retired_365d" => "被取代 / 判错超过 365 天",
        "consolidated" => "Dreaming 观察整合时退休",
        "expired" => "过了到期日（valid_until）",
        "cold" => "遗忘曲线判为冷（长期没用）",
        "manual" => "人工归档",
        _ => "已归档",
    }
}

/// 「已归档（原因，日期）」；没归档 None
pub fn archived_label(m: &MemoryItem) -> Option<String> {
    m.archived_at.map(|t| format!("已归档（{}，{}）", archive_reason_label(m.archive_reason.as_deref().unwrap_or_default()), store::date_of_ms(t)))
}

/// 「与事实不符」的纠偏说明（不是就 None）
pub fn fact_warning(m: &MemoryItem) -> Option<String> {
    (m.verify_status == "fact_mismatch").then(|| {
        format!("与事实不符：{}", m.verify_note.as_deref().map(|n| text::truncate_chars(n, 240)).unwrap_or_else(|| "离线核验发现与当前代码 / 事实不一致".into()))
    })
}

// ─── 记忆条目向量 ────────────────────────────────────────────────────────────

fn open_vectors() -> rusqlite::Result<Connection> {
    let conn = Connection::open(embed::vectors_path())?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS memory_vec (
             model_id TEXT NOT NULL, text_hash TEXT NOT NULL, data BLOB NOT NULL, embedded_at INTEGER NOT NULL,
             PRIMARY KEY (model_id, text_hash)
         ) WITHOUT ROWID;",
    )?;
    Ok(conn)
}

fn vec_text_of(title: &str, description: &str, body: &str) -> String {
    text::truncate_chars(&format!("{title}\n{description}\n{body}"), 1500)
}

/// 记忆的 (memory_id, 向量文字)：按状态、归档在 SQL 里先过滤，不设条数上限
fn memory_texts(conn: &Connection, include_inactive: bool, include_archived: bool) -> Vec<(String, String)> {
    conn.prepare(
        "SELECT memory_id, title, description, body FROM memory_item
         WHERE (status IN ('active', 'superseded') OR ?1) AND (archived_at IS NULL OR ?2) ORDER BY memory_id",
    )
    .and_then(|mut s| {
        s.query_map(params![include_inactive, include_archived], |r| {
            Ok((r.get::<_, String>(0)?, vec_text_of(&r.get::<_, String>(1)?, &r.get::<_, String>(2)?, &r.get::<_, String>(3)?)))
        })
        .map(|rows| rows.flatten().collect())
    })
    .unwrap_or_default()
}

/// 某个模型下记忆的向量（memory_id → 向量）；失效、归档的按请求决定带不带
fn memory_vectors(conn: &Connection, model_id: &str, include_inactive: bool, include_archived: bool) -> HashMap<String, Vec<f32>> {
    let Ok(vconn) = open_vectors() else { return HashMap::new() };
    let mut by_hash: HashMap<String, Vec<f32>> = HashMap::new();
    if let Ok(mut stmt) = vconn.prepare("SELECT text_hash, data FROM memory_vec WHERE model_id = ?1") {
        if let Ok(rows) = stmt.query_map([model_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))) {
            for (h, b) in rows.flatten() {
                by_hash.insert(h, b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect());
            }
        }
    }
    memory_texts(conn, include_inactive, include_archived).into_iter().filter_map(|(id, t)| by_hash.get(&text::sha16(&t)).map(|v| (id, v.clone()))).collect()
}

/// 给还没有向量的记忆补向量（各启用的向量模型；远程模型只在用户确认过时才发）。返回补了多少条
pub fn embed_pending() -> usize {
    let Ok(conn) = store::open() else { return 0 };
    if !super::viking_sync::local_vectors(&conn) { return 0; }
    let models = embed::active_models(None);
    if models.is_empty() {
        return 0;
    }
    let Ok(vconn) = open_vectors() else { return 0 };
    // 不设条数上限：以前只取最近 2000 条，老条目永远补不上向量
    let texts: Vec<String> = conn
        .prepare("SELECT title, description, body FROM memory_item WHERE status = 'active' AND archived_at IS NULL")
        .and_then(|mut s| s.query_map([], |r| Ok(vec_text_of(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?, &r.get::<_, String>(2)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    let mut done = 0;
    for model in models {
        let have: HashSet<String> = vconn
            .prepare("SELECT text_hash FROM memory_vec WHERE model_id = ?1")
            .and_then(|mut s| s.query_map([&model.model_id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        let pending: Vec<(String, String)> = texts.iter().map(|t| (text::sha16(t), t.clone())).filter(|(h, _)| !have.contains(h)).collect();
        for chunk in pending.chunks(model.batch_size.clamp(1, 32)) {
            let inputs: Vec<String> = chunk
                .iter()
                .map(|(_, t)| format!("{}{}", model.doc_prefix, if model.is_local() && !model.redact { text::redact(t) } else { text::redact_for_remote(t) }))
                .collect();
            let Ok(vecs) = embed::embed_texts(&model, &inputs, Duration::from_secs(60)) else { break };
            for ((h, _), v) in chunk.iter().zip(vecs) {
                let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
                let _ = vconn.execute(
                    "INSERT OR REPLACE INTO memory_vec (model_id, text_hash, data, embedded_at) VALUES (?1, ?2, ?3, ?4)",
                    params![model.model_id, h, blob, journal::now_ms()],
                );
                done += 1;
            }
        }
    }
    done
}

/// 和这条记忆最像的有效记忆（写入前查重用）：词法 Jaccard，同类型、同项目范围优先
pub fn similar(conn: &Connection, title: &str, description: &str, exclude: Option<&str>, limit: usize) -> Result<Vec<(MemoryItem, f64)>, String> {
    similar_in(conn, title, description, exclude, limit, false)
}

/// 同 [`similar`]；`all = true` 时也比对失效、被取代、判错、与事实不符、已归档的（否决账本用）
pub fn similar_in(conn: &Connection, title: &str, description: &str, exclude: Option<&str>, limit: usize, all: bool) -> Result<Vec<(MemoryItem, f64)>, String> {
    let probe = format!("{title} {description}");
    let req = RecallRequest {
        query: probe.clone(),
        top_k: Some(if all { 40 } else { 20 }),
        vectors: Some("none".into()),
        project: Some("all".into()),
        include_inactive: all,
        include_mismatches: all,
        include_archived: all,
        ..Default::default()
    };
    let a = text::token_set(&probe);
    let mut out: Vec<(MemoryItem, f64)> = search(conn, &req)?
        .hits
        .into_iter()
        .filter(|h| Some(h.item.memory_id.as_str()) != exclude)
        .map(|h| {
            let b = text::token_set(&format!("{} {}", h.item.title, h.item.description));
            let j = text::jaccard(&a, &b);
            (h.item, j)
        })
        .collect();
    out.sort_by(|x, y| y.1.total_cmp(&x.1));
    out.truncate(limit);
    Ok(out)
}

/// 语义相近的门槛：模型自己的相关度门槛（`min_cosine`）再加这么多。各模型余弦分布不同，所以用相对值
pub const SEMANTIC_NEAR_MARGIN: f64 = 0.3;

/// 换了说法的相近记忆（学 Mnemon `remember` 返回语义候选）：[`similar`] 只比字面，同一件事换个说法就漏掉。
/// 只用已启用的向量模型，新条目按入库时的文本嵌入（文档对文档比）；没配模型、模型连不上都返回空，不报错。只比有效、未归档的
pub fn semantic_similar(conn: &Connection, title: &str, description: &str, body: &str, limit: usize) -> Vec<(MemoryItem, f32)> {
    if !super::viking_sync::local_vectors(conn) { return vec![]; }
    let doc = vec_text_of(title, description, body);
    let mut best: HashMap<String, f32> = HashMap::new();
    for model in embed::active_models(None) {
        let Ok(v) = embed::embed_doc(&model, &doc) else { continue };
        let set = memory_vectors(conn, &model.model_id, false, false);
        for (id, c) in near_by_cosine(&v, &set, model.min_cosine + SEMANTIC_NEAR_MARGIN) {
            let e = best.entry(id).or_insert(c);
            *e = e.max(c);
        }
    }
    let mut ranked: Vec<(String, f32)> = best.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(limit);
    let ids: Vec<String> = ranked.iter().map(|r| r.0.clone()).collect();
    let items: HashMap<String, MemoryItem> = store::get_many(conn, &ids).unwrap_or_default().into_iter().map(|m| (m.memory_id.clone(), m)).collect();
    ranked.into_iter().filter_map(|(id, c)| items.get(&id).cloned().map(|m| (m, c))).collect()
}

/// 余弦不低于 `min` 的，按余弦从高到低
fn near_by_cosine(q: &[f32], set: &HashMap<String, Vec<f32>>, min: f64) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = set.iter().map(|(id, v)| (id.clone(), embed::cosine(q, v))).filter(|(_, c)| *c as f64 >= min).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn near_by_cosine_keeps_only_close_vectors_in_order() {
        let set: HashMap<String, Vec<f32>> = [("a", vec![1.0, 0.0]), ("b", vec![0.9, 0.1]), ("c", vec![0.0, 1.0])].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let got = near_by_cosine(&[1.0, 0.0], &set, 0.75);
        assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert!(near_by_cosine(&[1.0, 0.0], &HashMap::new(), 0.0).is_empty());
    }

    #[test]
    fn vector_candidates_are_filtered_before_ranking() {
        let conn = store::test_conn();
        let mk = |title: &str| store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "project".into(), title: title.into(), description: "d".into(), ..Default::default() }, "t").unwrap();
        let live = mk("有效");
        let gone = mk("判错");
        let old = mk("归档");
        conn.execute("UPDATE memory_item SET status = 'rejected' WHERE memory_id = ?1", [&gone.memory_id]).unwrap();
        conn.execute("UPDATE memory_item SET archived_at = 1 WHERE memory_id = ?1", [&old.memory_id]).unwrap();
        let ids = |a: bool, b: bool| memory_texts(&conn, a, b).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(false, false), vec![live.memory_id.clone()]);
        assert_eq!(ids(true, false).len(), 2);
        assert_eq!(ids(false, true).len(), 2);
        assert_eq!(ids(true, true).len(), 3);
    }
    use super::*;

    #[test]
    fn index_line_omits_empty_optional_fields() {
        let m = MemoryItem { memory_id: "m_0123456789".into(), kind: "project".into(), title: "t".into(), verify_status: "unverified".into(), status: "active".into(), trust: 0.6, ..Default::default() };
        let v = index_line(&m);
        let o = v.as_object().unwrap();
        for k in ["archived", "fact_warning", "verify_status", "pending_review"] {
            assert!(!o.contains_key(k), "{k} 不该输出 null");
        }
        assert!(o.values().all(|x| !x.is_null()));
        assert_eq!(v["id"], "m_0123456789");
    }
    use crate::memory::store::{insert, test_conn, MemoryItem};

    fn add(conn: &Connection, title: &str, desc: &str, kind: &str, project: Option<&str>) -> MemoryItem {
        insert(
            conn,
            MemoryItem { owner: "human".into(), writer: "human".into(), kind: kind.into(), title: title.into(), description: desc.into(), body: String::new(), project_dir: project.map(str::to_string), trust: 1.0, ..Default::default() },
            "t",
        )
        .unwrap()
    }

    #[test]
    fn finds_by_title_and_code_terms_and_follows_supersede() {
        let conn = test_conn();
        let a = add(&conn, "资源清查工单的删除流程", "清查工单要先撤销派单再删除", "solution", Some("/w/ops"));
        add(&conn, "用户偏好简体中文", "回复都用简体中文", "user", None);
        let c = add(&conn, "构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17+ 要设 NODE_OPTIONS", "pitfall", None);
        let req = |q: &str| RecallRequest { query: q.into(), vectors: Some("none".into()), ..Default::default() };
        let out = search(&conn, &req("清查工单怎么删")).unwrap();
        assert_eq!(out.hits[0].item.memory_id, a.memory_id);
        assert!(out.hits[0].coverage > 0.5);
        let out = search(&conn, &req("又遇到 ERR_OSSL_EVP_UNSUPPORTED")).unwrap();
        assert_eq!(out.hits[0].item.memory_id, c.memory_id);
        assert!(out.hits[0].via.contains(&"code".to_string()));
        // 被取代：返回新的那条
        let b = add(&conn, "资源清查工单改为软删除", "清查工单现在只做软删除", "solution", Some("/w/ops"));
        store::supersede(&conn, &a.memory_id, &b.memory_id, "t").unwrap();
        let out = search(&conn, &req("清查工单的删除流程")).unwrap();
        assert_eq!(out.hits[0].item.memory_id, b.memory_id);
        assert!(out.hits.iter().all(|h| h.item.memory_id != a.memory_id));
        // strict：别的项目的不要，全局的照样要
        let out = search(&conn, &RecallRequest { project: Some("strict".into()), cwd: Some("/w/other".into()), ..req("清查工单 简体中文") }).unwrap();
        assert!(out.hits.iter().all(|h| h.item.project_dir.is_none()), "{:?}", out.hits.iter().map(|h| &h.item.title).collect::<Vec<_>>());
    }

    #[test]
    fn lexical_limit_applies_after_filtering_and_order_is_stable() {
        let conn = test_conn();
        // 210 条被判错的「完全匹配」挤在前面
        for i in 0..210 {
            let m = add(&conn, &format!("清查工单删除 {i}"), "清查工单删除", "solution", None);
            conn.execute("UPDATE memory_item SET status = 'rejected' WHERE memory_id = ?1", [&m.memory_id]).unwrap();
        }
        let good = add(&conn, "工单处理经验汇总", &format!("{}，最后提到清查工单删除要先撤销派单", "很长的背景说明".repeat(40)), "solution", None);
        let req = RecallRequest { query: "清查工单删除".into(), vectors: Some("none".into()), project: Some("all".into()), ..Default::default() };
        let out = search(&conn, &req).unwrap();
        assert!(out.hits.iter().any(|h| h.item.memory_id == good.memory_id), "有效的那条不能被判错的挤出前 200");
        // 两条一模一样的：多次查询顺序一致
        add(&conn, "端口冲突用 5173", "vite 默认端口", "project", None);
        add(&conn, "端口冲突用 5173", "vite 默认端口", "project", None);
        let req = RecallRequest { query: "端口冲突".into(), vectors: Some("none".into()), project: Some("all".into()), ..Default::default() };
        let first: Vec<String> = search(&conn, &req).unwrap().hits.into_iter().map(|h| h.item.memory_id).collect();
        for _ in 0..5 {
            let again: Vec<String> = search(&conn, &req).unwrap().hits.into_iter().map(|h| h.item.memory_id).collect();
            assert_eq!(again, first);
        }
    }

    #[test]
    fn labels() {
        let mut m = MemoryItem { owner: "mnemo".into(), writer: "model:DeepSeek/deepseek-chat".into(), ..Default::default() };
        assert_eq!(source_label(&m), "智忆·模型汇总");
        m.writer = "agent:claude-code".into();
        assert_eq!(source_label(&m), "智忆·claude-code 写入");
        assert_eq!(age_label(0), "今天");
        assert_eq!(age_label(45), "1 个月前");
    }

    // ─── 08 第七节：时间、实体、术语、扩展、折叠、重排、时点、预算 ─────────────────

    fn fact(conn: &Connection, title: &str, desc: &str, day: &str) -> MemoryItem {
        insert(
            conn,
            MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: title.into(), description: desc.into(), occurred_on: day.into(), trust: 0.7, ..Default::default() },
            "t",
        )
        .unwrap()
    }

    fn on() -> RetrievalFeatures {
        RetrievalFeatures::default()
    }

    fn q(query: &str, f: RetrievalFeatures) -> RecallRequest {
        RecallRequest { query: query.into(), vectors: Some("none".into()), project: Some("all".into()), top_k: Some(10), features: Some(f), ..Default::default() }
    }

    fn ids(out: &RecallOutput) -> Vec<String> {
        out.hits.iter().map(|h| h.item.memory_id.clone()).collect()
    }

    #[test]
    fn global_mode_returns_only_global_memories() {
        let conn = test_conn();
        let proj = insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: "部署脚本约定".into(), description: "部署脚本放 scripts 目录".into(), project_dir: Some("/w/app".into()), trust: 0.7, ..Default::default() }, "t").unwrap();
        let glob = insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "feedback".into(), title: "部署前先问我".into(), description: "部署脚本运行前要确认".into(), trust: 0.7, ..Default::default() }, "t").unwrap();
        let req = |p: &str| RecallRequest { query: "部署脚本".into(), vectors: Some("none".into()), project: Some(p.into()), cwd: Some("/w/app".into()), ..Default::default() };
        let all = ids(&search(&conn, &req("auto")).unwrap());
        assert!(all.contains(&proj.memory_id) && all.contains(&glob.memory_id));
        assert_eq!(ids(&search(&conn, &req("global")).unwrap()), vec![glob.memory_id.clone()]);
    }

    #[test]
    fn time_route_prefers_window_and_uses_anchor() {
        let conn = test_conn();
        let old = fact(&conn, "检索方案（第一版）", "检索方案的说明", "2026-11-01");
        let new = fact(&conn, "检索方案（第二版）", "检索方案的说明", "2026-12-01");
        // 写入时间和发生日期一致（按激活排序时新近度看的是写入时间）
        for (m, day) in [(&old, "2026-11-01"), (&new, "2026-12-01")] {
            let ms = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp_millis();
            conn.execute("UPDATE memory_item SET created_at = ?2, updated_at = ?2 WHERE memory_id = ?1", params![m.memory_id, ms]).unwrap();
        }
        // 回放 11-02 那天问的「昨天」：窗口是 11-01，旧的那条排第一
        let req = RecallRequest { anchor_date: Some("2026-11-02".into()), ..q("昨天定的检索方案", on()) };
        let out = search(&conn, &req).unwrap();
        assert_eq!(out.window.as_deref(), Some("2026-11-01"));
        assert_eq!(out.hits[0].item.memory_id, old.memory_id, "{:?}", ids(&out));
        assert!(out.hits[0].via.contains(&"time".to_string()));
        assert!(!out.terms.contains(&"昨天".to_string()), "时间说法不当关键词：{:?}", out.terms);
        // 关掉时间路线：新的那条（更近）排第一
        let off = RetrievalFeatures { time_route: false, ..on() };
        let out = search(&conn, &RecallRequest { anchor_date: Some("2026-11-02".into()), ..q("昨天定的检索方案", off) }).unwrap();
        assert_eq!(out.hits[0].item.memory_id, new.memory_id);
        assert!(out.window.is_none());
        // 只有时间说法：窗口内的直接给
        let out = search(&conn, &RecallRequest { anchor_date: Some("2026-12-02".into()), ..q("昨天", on()) }).unwrap();
        assert_eq!(ids(&out), vec![new.memory_id.clone()]);
    }

    #[test]
    fn entity_and_glossary_routes_find_what_keywords_miss() {
        let conn = test_conn();
        let pool = insert(
            &conn,
            MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: "连接池上限 20".into(), description: "数据库连接池最多 20 个连接".into(), project_dir: Some("/w/acme-shop".into()), trust: 0.7, ..Default::default() },
            "t",
        )
        .unwrap();
        let out = search(&conn, &q("acme-shop 有什么约定", on())).unwrap();
        let hit = out.hits.iter().find(|h| h.item.memory_id == pool.memory_id).expect("实体路线找到同项目的记忆");
        assert!(hit.via.contains(&"entity".to_string()));
        let out = search(&conn, &q("acme-shop 有什么约定", RetrievalFeatures { entity_route: false, ..on() })).unwrap();
        assert!(!ids(&out).contains(&pool.memory_id));

        let hook = fact(&conn, "hook config lives in settings.json", "put hooks under settings.json", "2026-12-01");
        let out = search(&conn, &q("钩子配置在哪", on())).unwrap();
        let hit = out.hits.iter().find(|h| h.item.memory_id == hook.memory_id).expect("术语扩展找到英文写的");
        assert!(hit.via.contains(&"glossary".to_string()) && hit.coverage > 0.0, "{:?}", hit.via);
        assert!(out.synonyms.contains(&"hook".to_string()));
        let out = search(&conn, &q("钩子配置在哪", RetrievalFeatures { glossary: false, ..on() })).unwrap();
        assert!(!ids(&out).contains(&hook.memory_id));
    }

    #[test]
    fn observation_folds_its_evidence_and_same_session_folds() {
        let conn = test_conn();
        let e1 = fact(&conn, "构建缓存坏了清 target", "cargo 构建缓存坏了要清 target 目录", "2026-11-20");
        let e2 = fact(&conn, "构建缓存又坏了", "构建缓存坏了清 target 就好", "2026-11-25");
        let obs = insert(
            &conn,
            MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "solution".into(), layer: "observation".into(), title: "构建缓存坏了的处理".into(), description: "构建缓存坏了就清 target 目录（多次验证）".into(), trust: 0.8, ..Default::default() },
            "dream:t",
        )
        .unwrap();
        super::super::observe::add_evidence(&conn, &obs.memory_id, &e1, "support", false, Some("t")).unwrap();
        super::super::observe::add_evidence(&conn, &obs.memory_id, &e2, "support", false, Some("t")).unwrap();
        let out = search(&conn, &q("构建缓存坏了怎么办", on())).unwrap();
        assert_eq!(out.hits[0].item.memory_id, obs.memory_id, "{:?}", ids(&out));
        let folded: Vec<&str> = out.hits[0].folded.iter().map(|f| f.id.as_str()).collect();
        assert!(folded.contains(&e1.memory_id.as_str()) && folded.contains(&e2.memory_id.as_str()), "{folded:?}");
        assert!(out.hits[0].folded.iter().all(|f| f.why == "evidence"));
        assert!(!ids(&out).contains(&e1.memory_id), "依据不再单列");
        let out = search(&conn, &q("构建缓存坏了怎么办", RetrievalFeatures { fold: false, ..on() })).unwrap();
        assert!(ids(&out).contains(&e1.memory_id) && ids(&out).contains(&obs.memory_id));

        // 同一会话写的两条：只留得分高的，另一条折进去
        let mk = |title: &str| {
            insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:claude".into(), kind: "pitfall".into(), title: title.into(), description: "端口冲突".into(), caller_session_id: Some("sess-1".into()), trust: 0.7, ..Default::default() }, "t").unwrap()
        };
        let a = mk("端口冲突改用 5174");
        let b = mk("端口冲突的原因是旧进程没退");
        let out = search(&conn, &q("端口冲突", on())).unwrap();
        let kept: Vec<&RecallHit> = out.hits.iter().filter(|h| h.item.memory_id == a.memory_id || h.item.memory_id == b.memory_id).collect();
        assert_eq!(kept.len(), 1, "{:?}", ids(&out));
        assert_eq!(kept[0].folded.first().map(|f| f.why), Some("same_session"));
    }

    #[test]
    fn observation_hint_and_one_hop_expansion() {
        let conn = test_conn();
        let f = fact(&conn, "vite 端口 5173", "前端开发服务器用 5173", "2026-12-01");
        let obs = insert(
            &conn,
            MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "project".into(), layer: "observation".into(), title: "本地开发环境约定".into(), description: "开发服务器、数据库都用固定配置".into(), trust: 0.8, ..Default::default() },
            "dream:t",
        )
        .unwrap();
        super::super::observe::add_evidence(&conn, &obs.memory_id, &f, "support", false, Some("t")).unwrap();
        // 深度 low 不扩展：只命中事实，带上「属于哪个观察」
        let out = search(&conn, &RecallRequest { budget: Some("low".into()), ..q("vite 端口", on()) }).unwrap();
        assert_eq!(out.hits[0].item.memory_id, f.memory_id);
        assert_eq!(out.hits[0].observation.as_deref(), Some(obs.memory_id.as_str()));

        // 关联扩展一跳：mid 能带出只被链接的那条，low 不会
        let a = fact(&conn, "发布流程第一步", "先跑 release 脚本", "2026-12-01");
        let b = fact(&conn, "签名证书放在钥匙串", "macOS 签名证书在钥匙串里", "2026-12-01");
        conn.execute("UPDATE memory_item SET links_json = ?2 WHERE memory_id = ?1", params![a.memory_id, serde_json::to_string(&vec![b.memory_id.clone()]).unwrap()]).unwrap();
        let out = search(&conn, &q("发布流程", on())).unwrap();
        let hit = out.hits.iter().find(|h| h.item.memory_id == b.memory_id).expect("一跳扩展");
        assert_eq!(hit.via, vec!["expand".to_string()]);
        let out = search(&conn, &RecallRequest { budget: Some("low".into()), ..q("发布流程", on()) }).unwrap();
        assert!(!ids(&out).contains(&b.memory_id));
        assert_eq!((Budget::of(Some("HIGH")).pool(), Budget::of(None).pool(), Budget::of(Some("low")).expands()), (400, 200, false));
    }

    #[test]
    fn as_of_returns_what_was_valid_then() {
        let conn = test_conn();
        let old = fact(&conn, "默认半衰期 30 天", "检索时间衰减的半衰期是 30 天", "2026-10-01");
        let new = fact(&conn, "默认半衰期改成 60 天", "检索时间衰减的半衰期改成 60 天", "2026-11-15");
        store::supersede(&conn, &old.memory_id, &new.memory_id, "t").unwrap();
        let switched = chrono::NaiveDate::from_ymd_opt(2026, 11, 15).unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp_millis();
        conn.execute("UPDATE memory_item SET valid_to = ?2 WHERE memory_id = ?1", params![old.memory_id, switched]).unwrap();
        let then = search(&conn, &RecallRequest { as_of: Some("2026-11-01".into()), ..q("默认半衰期", on()) }).unwrap();
        assert_eq!(ids(&then), vec![old.memory_id.clone()]);
        let now = search(&conn, &q("默认半衰期", on())).unwrap();
        assert_eq!(ids(&now), vec![new.memory_id.clone()]);
        // 到期日（valid_until）之后的不算那天有效
        conn.execute("UPDATE memory_item SET valid_until = '2026-11-20' WHERE memory_id = ?1", [&new.memory_id]).unwrap();
        let later = search(&conn, &RecallRequest { as_of: Some("2026-11-30".into()), ..q("默认半衰期", on()) }).unwrap();
        assert!(later.hits.is_empty(), "{:?}", ids(&later));
        // 到期日当天仍有效（和遗忘日检 valid_until < 今天 一个口径）
        let on_day = search(&conn, &RecallRequest { as_of: Some("2026-11-20".into()), ..q("默认半衰期", on()) }).unwrap();
        assert_eq!(ids(&on_day), vec![new.memory_id.clone()]);
        // 人工归档之后的时点不算有效；久未使用的自动归档只是变冷，仍有效
        let mut m = store::get(&conn, &new.memory_id).unwrap().unwrap();
        m.valid_until = None;
        m.archived_at = Some(chrono::NaiveDate::from_ymd_opt(2026, 11, 25).unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp_millis());
        m.archive_reason = Some("manual".into());
        assert!(valid_on(&m, "2026-11-24") && !valid_on(&m, "2026-11-30"));
        m.archive_reason = Some("cold".into());
        assert!(valid_on(&m, "2026-11-30"));
    }

    #[test]
    fn rerank_factor_is_bounded_and_uses_intent_and_phrase() {
        let cx = RerankCtx {
            phrase: "构建缓存坏了".into(),
            quoted: vec![],
            terms: vec!["构建".into(), "缓存".into()],
            entities: ["target".to_string()].into_iter().collect(),
            intent: intent_kinds("构建缓存坏了怎么办"),
        };
        let mk = |title: &str, kind: &str, layer: &str| RecallHit::new(MemoryItem { title: title.into(), kind: kind.into(), layer: layer.into(), ..Default::default() }, 1.0, 1.0, vec![], None);
        let ents: HashSet<String> = ["target".to_string()].into_iter().collect();
        let best = rerank_factor(&mk("构建缓存坏了清 target", "pitfall", "fact"), Some(&ents), &cx);
        let plain = rerank_factor(&mk("无关的标题", "user", "fact"), None, &cx);
        assert!(best > 1.2 && best <= 1.25, "{best}");
        assert!(plain < 1.0 && plain >= 0.8, "{plain}");
        assert!(intent_kinds("为什么这样定").contains("observation"));
        assert!(intent_kinds("我偏好简体中文").contains("feedback"));
        assert_eq!(quoted_phrases("搜「时间路线」和 \"as_of\""), vec!["时间路线".to_string(), "as_of".to_string()]);
    }

    #[test]
    fn stale_hint_prefers_verification() {
        let mut m = MemoryItem { status: "active".into(), verify_status: "stale".into(), verify_note: Some("锚点 src/a.rs 不存在了".into()), occurred_on: "2026-12-01".into(), ..Default::default() };
        assert!(stale_reason(&m).unwrap().contains("src/a.rs"));
        // 核验过的不再按年龄提示
        m.verify_status = "verified".into();
        m.occurred_on = "2020-01-01".into();
        assert!(stale_reason(&m).is_none());
        m.verify_status = "unverified".into();
        assert!(stale_reason(&m).unwrap().contains("天没有确认过"));
        // 疑似过期排序时可靠度减一档
        let conn = test_conn();
        let a = fact(&conn, "端口约定", "开发服务器端口约定", "2026-12-01");
        let score = || search(&conn, &q("端口约定", on())).unwrap().hits[0].score;
        let before = score();
        conn.execute("UPDATE memory_item SET verify_status = 'stale' WHERE memory_id = ?1", [&a.memory_id]).unwrap();
        let after = score();
        // 可靠度 0.7 → 0.6：0.4 + 0.6 × 可靠度 从 0.82 降到 0.76
        assert!((after / before - 0.76 / 0.82).abs() < 1e-6, "{before} → {after}");
    }

    #[test]
    fn memory_search_fills_by_token_budget() {
        let conn = test_conn();
        for i in 0..8 {
            fact(&conn, &format!("缓存策略第 {i} 条"), &format!("缓存策略的说明，第 {i} 条，{}", "很长的补充".repeat(10)), "2026-12-01");
        }
        let full = super::super::mcp_tools::search_core(&conn, &["缓存策略".to_string()], &json!({ "history": false, "notes": false }), None).unwrap();
        assert_eq!(full["results"].as_array().unwrap().len(), 5);
        assert!(full.get("tokens").is_none());
        let small = super::super::mcp_tools::search_core(&conn, &["缓存策略".to_string()], &json!({ "history": false, "notes": false, "max_tokens": 150 }), None).unwrap();
        let n = small["results"].as_array().unwrap().len();
        assert!((1..5).contains(&n), "{n}");
        assert!(small["tokens"]["omitted"].as_u64().unwrap() > 0 && small["tokens"]["used"].as_u64().unwrap() <= 150 + 80);
        assert_eq!(small["results"][0]["layer"], "fact");
    }
}
