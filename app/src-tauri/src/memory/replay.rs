//! 整理后自测：检索回放（05 第八节）。借 MemDream「整理后先自测检索」的思路，不训练、不用模型，只用真实历史查询。
//!
//! - 题库：最近 30 天里，检索结果前 5 出现、并且之后在同一链路里被取用（memory_get / memory_explain）或被标为有效的（查询 → 记忆）对；
//!   同一记忆最多 2 题，最多 50 题；按空间跑 Dreaming 时只用该空间的题；不足 10 题跳过；
//! - 跑法：Dreaming 开始前跑一次基线，结束后再跑一次，检索参数和 memory_search 一样（多问法按名次融合，不用远程向量）；
//! - 命中：目标记忆、沿 `superseded_by` 链取代它的那条、或把它当依据的有效观察（08 第五节第 6 小节：并入观察的事实检索时被折叠）在前 5；
//!   丢失：之前在前 5、之后前 10 都没有，且没有取代者、观察接替；
//! - 命中率下降 ≥ 10 个百分点或丢失 ≥ 3 题：标为变差，只提示、建议回滚，不自动回滚。
//! - 每道题带上当时的提问时间，重跑时作为时间说法的基准日期（不然 20 天前的「昨天」会算错）；
//! - 检索优化逐项对比（08 第七节第 3 小节）：同一批题在「全开 / 逐项关掉一项 / 全关」下各跑一遍，比命中率、平均名次、丢失题、返回 Token，
//!   关掉反而更好的那项建议默认关。题库额外标出时间题（查询里有时间说法）和实体题（有文件名、符号），分开给命中率。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::recall::{self, RecallRequest};
use super::{observe, store};
use crate::retrieval::{journal, timeq};
use crate::settings::RetrievalFeatures;

const WINDOW_DAYS: i64 = 30;
const MAX_QUESTIONS: usize = 50;
const PER_MEMORY: usize = 2;
pub const MIN_QUESTIONS: usize = 10;
const HIT_TOP: usize = 5;
const LOST_TOP: usize = 10;
/// 命中率下降这么多个百分点算变差
pub const WORSE_DROP_PCT: f64 = 10.0;
/// 丢失这么多题算变差
pub const WORSE_LOST: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub query: String,
    pub memory_id: String,
    #[serde(default)]
    pub before_rank: Option<usize>,
    #[serde(default)]
    pub after_rank: Option<usize>,
    /// 之后是由取代它的哪条（或把它当依据的哪个观察）命中的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_via: Option<String>,
    /// 接替的是取代者（successor）还是观察（observation）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_via_kind: Option<String>,
    /// 目标这次被有意移出检索（与事实不符 / 归档 / 作废）：不算变差，单独列出让人确认判得对不对
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<String>,
    /// 整理前 / 后这道题的前 5（丢了的题方便看是被谁挤掉的）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before_top: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after_top: Vec<String>,
    /// 当时的提问时间（毫秒）：重跑时作为时间说法的基准日期
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Score {
    pub hit: usize,
    pub total: usize,
    pub mean_rank: f64,
}

impl Score {
    pub fn rate(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.hit as f64 * 100.0 / self.total as f64 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eval {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Score>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Score>,
    /// 去掉「有意移出」的题后，之前的成绩（和 after 同一批题，用来判断变差）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_kept: Option<Score>,
    #[serde(default)]
    pub lost: Vec<Question>,
    /// 目标被这次整理有意移出检索的题
    #[serde(default)]
    pub removed: Vec<Question>,
    #[serde(default)]
    pub questions: Vec<Question>,
    #[serde(default)]
    pub worse: bool,
}

/// memory_search 记的查询：多个问法用「 | 」拼在一起
fn split_queries(q: &str) -> Vec<String> {
    q.split(" | ").map(str::trim).filter(|s| !s.is_empty()).take(3).map(str::to_string).collect()
}

/// 题库：memory_search 前 5 里之后被取用 / 采用的，加上自动召回注入的前 5 里之后被取用 / 采用的
pub fn questions(conn: &Connection, space: Option<&str>) -> Vec<Question> {
    questions_with(conn, space, WINDOW_DAYS, MAX_QUESTIONS)
}

/// 同上，窗口和题数可调（检索优化评测用更长的窗口、更多的题）
pub fn questions_with(conn: &Connection, space: Option<&str>, window_days: i64, max_questions: usize) -> Vec<Question> {
    let since = journal::now_ms() - window_days * 86_400_000;
    // 检索结果前 5 的记忆 + 同一链路里之后有没有取用
    let mut rows: Vec<(String, Option<String>, i64, String)> = conn
        .prepare(
            "SELECT r.query, r.trace_id, r.created_at, sr.target_id FROM search_record r JOIN search_result sr ON sr.search_id = r.search_id
             WHERE r.created_at >= ?1 AND sr.rank < ?2 AND sr.target_id LIKE 'm\\_%' ESCAPE '\\' ORDER BY r.created_at DESC LIMIT 5000",
        )
        .and_then(|mut s| s.query_map(params![since, HIT_TOP as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    // 自动召回（hook）注入的前 5：没有链路 ID，看之后一小时内有没有取用、一天内有没有被标有效 / 佐证
    let recalls: Vec<(String, i64, Option<String>)> = conn
        .prepare("SELECT prompt, created_at, hits_json FROM recall_log WHERE created_at >= ?1 AND status = 'ok' ORDER BY created_at DESC LIMIT 2000")
        .and_then(|mut s| s.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    for (prompt, at, hits) in recalls {
        let query = crate::retrieval::text::truncate_chars(crate::retrieval::text::strip_wrappers(&prompt).trim(), 500);
        if query.is_empty() {
            continue;
        }
        let hits: Vec<Value> = hits.and_then(|h| serde_json::from_str(&h).ok()).unwrap_or_default();
        for id in hits.iter().take(HIT_TOP).filter_map(|h| h["id"].as_str()) {
            rows.push((query.clone(), None, at, id.to_string()));
        }
    }
    rows.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.3.cmp(&b.3)));
    let used_soon = |at: i64, id: &str| -> bool {
        conn.query_row(
            "SELECT 1 FROM tool_call WHERE created_at >= ?1 AND created_at <= ?2 AND status = 'ok' AND tool IN ('memory_get', 'memory_explain') AND params_json LIKE ?3 LIMIT 1",
            params![at, at + 3_600_000, format!("%{id}%")],
            |_| Ok(()),
        )
        .is_ok()
    };
    let used_in_trace = |trace: &str, at: i64, id: &str| -> bool {
        conn.query_row(
            "SELECT 1 FROM tool_call WHERE trace_id = ?1 AND created_at >= ?2 AND status = 'ok' AND tool IN ('memory_get', 'memory_explain') AND params_json LIKE ?3 LIMIT 1",
            params![trace, at, format!("%{id}%")],
            |_| Ok(()),
        )
        .is_ok()
    };
    let adopted_after = |at: i64, id: &str| -> bool {
        conn.query_row(
            "SELECT 1 FROM memory_version WHERE memory_id = ?1 AND op IN ('annotate', 'corroborate') AND (op = 'corroborate' OR note LIKE 'accurate%') AND created_at >= ?2 AND created_at <= ?3 LIMIT 1",
            params![id, at, at + 86_400_000],
            |_| Ok(()),
        )
        .is_ok()
    };
    let space_of = |id: &str| -> Option<Option<String>> { store::get(conn, id).ok().flatten().map(|m| m.space_id) };
    let mut per_memory: HashMap<String, usize> = HashMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for (query, trace, at, id) in rows {
        if out.len() >= max_questions {
            break;
        }
        if per_memory.get(&id).copied().unwrap_or(0) >= PER_MEMORY || seen.contains(&(query.clone(), id.clone())) {
            continue;
        }
        // 先看这次有没有被用到，再去重：同一问题第一次没用、后来用了的照样能进题库
        let ok = match trace.as_deref() {
            Some(t) => used_in_trace(t, at, &id),
            None => used_soon(at, &id),
        } || adopted_after(at, &id);
        if !ok {
            continue;
        }
        seen.insert((query.clone(), id.clone()));
        if let Some(sp) = space {
            if space_of(&id).flatten().as_deref() != Some(sp) {
                continue;
            }
        }
        *per_memory.entry(id.clone()).or_default() += 1;
        out.push(Question {
            query,
            memory_id: id,
            before_rank: None,
            after_rank: None,
            after_via: None,
            after_via_kind: None,
            removed: None,
            before_top: Vec::new(),
            after_top: Vec::new(),
            asked_at: Some(at),
        });
    }
    out
}

/// 一道题现在排第几（1 起；前 10 都没有 → None）。目标、取代它的那条、把它当依据的观察都算，折进某条结果里的也算（folded）；
/// 返回 (名次, 由谁接替（ID, 种类）, 现在的前 5)
fn rank_of(conn: &Connection, q: &Question) -> (Option<usize>, Option<(String, &'static str)>, Vec<String>) {
    let r = rank_with(conn, q, None);
    (r.rank, r.via, r.top)
}

struct Ranked {
    rank: Option<usize>,
    via: Option<(String, &'static str)>,
    top: Vec<String>,
    /// 前 5 的索引行估算 Token（返回量）
    tokens: usize,
}

fn rank_with(conn: &Connection, q: &Question, features: Option<&RetrievalFeatures>) -> Ranked {
    let queries = split_queries(&q.query);
    let multi = queries.len() > 1;
    let anchor = q.asked_at.map(|t| timeq::anchor_of_ms(t).format("%Y-%m-%d").to_string());
    let mut lists: Vec<Vec<recall::RecallHit>> = Vec::new();
    for one in &queries {
        let req = RecallRequest {
            query: one.clone(),
            top_k: Some(if multi { 20 } else { LOST_TOP }),
            vectors: Some("local".into()),
            project: Some("all".into()),
            anchor_date: anchor.clone(),
            features: features.cloned(),
            ..Default::default()
        };
        if let Ok(out) = recall::search(conn, &req) {
            lists.push(out.hits);
        }
    }
    // 多问法按名次融合（同 memory_search）
    let mut score: HashMap<String, f64> = HashMap::new();
    let mut hit_of: HashMap<String, recall::RecallHit> = HashMap::new();
    for l in lists {
        for (i, h) in l.into_iter().enumerate() {
            *score.entry(h.item.memory_id.clone()).or_default() += 1.0 / (10.0 + i as f64 + 1.0);
            hit_of.entry(h.item.memory_id.clone()).or_insert(h);
        }
    }
    let mut ranked: Vec<(String, f64)> = score.into_iter().collect();
    // 同分按 ID 排，结果才稳定（HashMap 遍历顺序不固定）
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top: Vec<String> = ranked.iter().take(HIT_TOP).map(|(id, _)| id.clone()).collect();
    let tokens = top.iter().filter_map(|id| hit_of.get(id)).map(|h| super::assistant::estimate_tokens(&recall::index_line(&h.item).to_string()) as usize).sum();
    // 接替者：沿 superseded_by 链往后，链上每条所属的有效观察（立场不是 history）也算；观察被合并了再沿它的链走
    let target = q.memory_id.as_str();
    let mut chain: Vec<(String, &'static str)> = vec![(target.to_string(), "self")];
    let mut i = 0;
    while i < chain.len() && chain.len() <= 20 {
        let (id, kind) = chain[i].clone();
        let mut next: Vec<(String, &'static str)> = Vec::new();
        if let Some(n) = store::get(conn, &id).ok().flatten().and_then(|m| m.superseded_by) {
            next.push((n, if kind == "observation" { "observation" } else { "successor" }));
        }
        for o in observe::observations_of(conn, &id) {
            next.push((o, "observation"));
        }
        for n in next {
            if !chain.iter().any(|(c, _)| *c == n.0) {
                chain.push(n);
            }
        }
        i += 1;
    }
    for (i, (id, _)) in ranked.iter().take(LOST_TOP).enumerate() {
        if let Some((_, kind)) = chain.iter().find(|(c, _)| c == id) {
            return Ranked { rank: Some(i + 1), via: (*kind != "self").then(|| (id.clone(), *kind)), top, tokens };
        }
        // 目标（或接替者）被折进了这条结果（同源折叠）：Agent 在 folded 里能看到，算命中
        if hit_of.get(id).is_some_and(|h| h.folded.iter().any(|f| chain.iter().any(|(c, _)| *c == f.id))) {
            return Ranked { rank: Some(i + 1), via: Some((id.clone(), "folded")), top, tokens };
        }
    }
    Ranked { rank: None, via: None, top, tokens }
}

fn score(ranks: &[Option<usize>]) -> Score {
    let hit = ranks.iter().filter(|r| r.is_some_and(|x| x <= HIT_TOP)).count();
    let total = ranks.len();
    let mean_rank = if total == 0 { 0.0 } else { ranks.iter().map(|r| r.unwrap_or(LOST_TOP + 1) as f64).sum::<f64>() / total as f64 };
    Score { hit, total, mean_rank: (mean_rank * 100.0).round() / 100.0 }
}

/// 基线：出题并跑一遍
pub fn baseline(conn: &Connection, space: Option<&str>) -> Eval {
    let mut qs = questions(conn, space);
    if qs.len() < MIN_QUESTIONS {
        return Eval { skipped: Some(format!("题库不足（最近 30 天只有 {} 道可用的题，至少要 {MIN_QUESTIONS} 道）", qs.len())), ..Default::default() };
    }
    let ranks: Vec<Option<usize>> = qs.iter_mut().map(|q| {
        let (r, _, top) = rank_of(conn, q);
        q.before_rank = r;
        q.before_top = top;
        q.before_rank
    }).collect();
    Eval { before: Some(score(&ranks)), questions: qs, ..Default::default() }
}

/// 目标（沿取代链走到最新那条）现在是不是被有意移出了检索：与事实不符、归档、作废
fn removed_reason(conn: &Connection, target: &str) -> Option<String> {
    let mut id = target.to_string();
    for _ in 0..10 {
        let m = store::get(conn, &id).ok().flatten()?;
        match m.superseded_by.clone() {
            Some(next) if m.status == "superseded" => id = next,
            _ => {
                return if m.verify_status == "fact_mismatch" {
                    Some("与事实不符".into())
                } else if m.archived_at.is_some() {
                    Some("已归档".into())
                } else if matches!(m.status.as_str(), "rejected" | "invalid") {
                    Some("已作废".into())
                } else if m.status == "superseded" {
                    // 人工标为过时（没有取代者）
                    Some("已过时".into())
                } else {
                    None
                };
            }
        }
    }
    None
}

/// 整理后再跑一遍同样的题。目标被这次有意移出检索（判为与事实不符、退休归档、作废）的题单列，不算变差；
/// 变差只看剩下的题：命中率下降 ≥ 10 个百分点或丢失 ≥ 3 题
pub fn finish(conn: &Connection, mut ev: Eval) -> Eval {
    if ev.skipped.is_some() || ev.before.is_none() {
        return ev;
    }
    for q in ev.questions.iter_mut() {
        let (r, via, top) = rank_of(conn, q);
        q.after_rank = r;
        q.after_via_kind = via.as_ref().map(|v| v.1.to_string());
        q.after_via = via.map(|v| v.0);
        q.after_top = top;
        q.removed = if r.is_none() { removed_reason(conn, &q.memory_id) } else { None };
    }
    let kept: Vec<&Question> = ev.questions.iter().filter(|q| q.removed.is_none()).collect();
    let a = score(&kept.iter().map(|q| q.after_rank).collect::<Vec<_>>());
    let b = score(&kept.iter().map(|q| q.before_rank).collect::<Vec<_>>());
    ev.lost = kept.iter().filter(|q| q.before_rank.is_some_and(|b| b <= HIT_TOP) && q.after_rank.is_none()).map(|q| (*q).clone()).collect();
    ev.removed = ev.questions.iter().filter(|q| q.removed.is_some()).cloned().collect();
    ev.worse = b.rate() - a.rate() >= WORSE_DROP_PCT || ev.lost.len() >= WORSE_LOST;
    ev.before_kept = Some(b);
    ev.after = Some(a);
    ev
}

/// 「41/50 → 43/50」（有题目标被有意移出时只比剩下的题，后面注明）
pub fn label(ev: &Eval) -> Option<String> {
    let b = ev.before.as_ref()?;
    Some(match &ev.after {
        Some(a) => {
            let bk = ev.before_kept.as_ref().unwrap_or(b);
            let removed = if ev.removed.is_empty() { String::new() } else { format!("（另 {} 题的目标被判掉）", ev.removed.len()) };
            format!("{}/{} → {}/{}{removed}", bk.hit, bk.total, a.hit, a.total)
        }
        None => format!("{}/{}", b.hit, b.total),
    })
}

// ─── 检索优化逐项对比（08 第七节第 3 小节） ───────────────────────────────────

/// 评测用的题：最近 90 天，最多 120 道
const EVAL_WINDOW_DAYS: i64 = 90;
const EVAL_MAX_QUESTIONS: usize = 120;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRun {
    /// all_on / all_off / 关掉的那项（time_route、entity_route、expand、fold、rerank、glossary）
    pub name: String,
    pub score: Score,
    /// 时间题、实体题的成绩
    pub time: Score,
    pub entity: Score,
    /// 全开时在前 5、这一跑前 10 都没有的题数
    pub lost: usize,
    /// 全开时不在前 5、这一跑在前 5 的题数
    pub gained: usize,
    /// 每题前 5 的索引行平均 Token
    pub tokens: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureEval {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub total: usize,
    pub time_questions: usize,
    pub entity_questions: usize,
    pub runs: Vec<FeatureRun>,
    /// 建议：关掉反而更好（命中更多，或命中相同而平均名次更靠前）的项建议关
    pub recommend: Option<RetrievalFeatures>,
    /// 建议关掉的项
    pub harmful: Vec<String>,
}

pub const FEATURE_NAMES: [&str; 6] = ["time_route", "entity_route", "expand", "fold", "rerank", "glossary"];

fn with_off(f: &RetrievalFeatures, name: &str) -> RetrievalFeatures {
    let mut x = f.clone();
    match name {
        "time_route" => x.time_route = false,
        "entity_route" => x.entity_route = false,
        "expand" => x.expand = false,
        "fold" => x.fold = false,
        "rerank" => x.rerank = false,
        "glossary" => x.glossary = false,
        _ => {}
    }
    x
}

/// 同一批真实题在各种开关组合下各跑一遍
pub fn compare_features(conn: &Connection) -> FeatureEval {
    let qs = questions_with(conn, None, EVAL_WINDOW_DAYS, EVAL_MAX_QUESTIONS);
    if qs.len() < MIN_QUESTIONS {
        return FeatureEval { skipped: Some(format!("题库不足（最近 {EVAL_WINDOW_DAYS} 天只有 {} 道可用的题，至少要 {MIN_QUESTIONS} 道）", qs.len())), total: qs.len(), ..Default::default() };
    }
    let is_time: Vec<bool> = qs.iter().map(|q| timeq::parse(&q.query, q.asked_at.map(timeq::anchor_of_ms).unwrap_or_else(|| timeq::anchor_of(None))).is_some()).collect();
    let is_entity: Vec<bool> = qs.iter().map(|q| !super::entity::extract(&q.query).is_empty()).collect();
    let all_on = RetrievalFeatures::default();
    let all_off = RetrievalFeatures { time_route: false, entity_route: false, expand: false, fold: false, rerank: false, glossary: false };
    let mut configs: Vec<(String, RetrievalFeatures)> = vec![("all_on".into(), all_on.clone())];
    configs.extend(FEATURE_NAMES.iter().map(|n| (n.to_string(), with_off(&all_on, n))));
    configs.push(("all_off".into(), all_off));
    let mut runs: Vec<(FeatureRun, Vec<Option<usize>>)> = Vec::new();
    for (name, f) in &configs {
        let ranked: Vec<Ranked> = qs.iter().map(|q| rank_with(conn, q, Some(f))).collect();
        let ranks: Vec<Option<usize>> = ranked.iter().map(|r| r.rank).collect();
        let pick = |mask: &[bool]| score(&ranks.iter().zip(mask).filter(|(_, m)| **m).map(|(r, _)| *r).collect::<Vec<_>>());
        let tokens = ranked.iter().map(|r| r.tokens).sum::<usize>() / ranked.len().max(1);
        runs.push((FeatureRun { name: name.clone(), score: score(&ranks), time: pick(&is_time), entity: pick(&is_entity), lost: 0, gained: 0, tokens }, ranks));
    }
    let base = runs[0].1.clone();
    for (run, ranks) in runs.iter_mut() {
        run.lost = base.iter().zip(ranks.iter()).filter(|(b, r)| b.is_some_and(|x| x <= HIT_TOP) && r.is_none()).count();
        run.gained = base.iter().zip(ranks.iter()).filter(|(b, r)| !b.is_some_and(|x| x <= HIT_TOP) && r.is_some_and(|x| x <= HIT_TOP)).count();
    }
    let on = runs[0].0.score.clone();
    let mut recommend = all_on.clone();
    let mut harmful = Vec::new();
    for (run, _) in runs.iter().skip(1).take(FEATURE_NAMES.len()) {
        // 关掉这项反而更好：这项有害，建议关
        let better = run.score.hit > on.hit || (run.score.hit == on.hit && run.score.mean_rank + 0.05 < on.mean_rank);
        if better {
            recommend = with_off(&recommend, &run.name);
            harmful.push(run.name.clone());
        }
    }
    FeatureEval {
        skipped: None,
        total: qs.len(),
        time_questions: is_time.iter().filter(|x| **x).count(),
        entity_questions: is_entity.iter().filter(|x| **x).count(),
        runs: runs.into_iter().map(|(r, _)| r).collect(),
        recommend: Some(recommend),
        harmful,
    }
}

pub fn to_value(ev: &Eval) -> Value {
    serde_json::to_value(ev).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::{insert, supersede, test_conn, MemoryItem};
    use serde_json::json;

    fn add(conn: &Connection, title: &str, desc: &str) -> MemoryItem {
        insert(conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "solution".into(), title: title.into(), description: desc.into(), trust: 0.7, ..Default::default() }, "t").unwrap()
    }

    /// 一次检索 + 同一链路里取用了第一条
    fn asked(conn: &Connection, query: &str, id: &str) {
        let trace = journal::new_id("t_");
        let sid = journal::new_id("s_");
        let now = journal::now_ms();
        conn.execute("INSERT INTO search_record (search_id, trace_id, query, created_at) VALUES (?1, ?2, ?3, ?4)", params![sid, trace, query, now]).unwrap();
        conn.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES (?1, 0, 'memory', ?2)", params![sid, id]).unwrap();
        conn.execute(
            "INSERT INTO tool_call (call_id, trace_id, tool, params_json, status, created_at) VALUES (?1, ?2, 'memory_get', ?3, 'ok', ?4)",
            params![journal::new_id("c_"), trace, json!({ "ids": [id] }).to_string(), now + 1],
        )
        .unwrap();
    }

    #[test]
    fn replays_questions_and_detects_loss() {
        let conn = test_conn();
        let topics = ["登录超时", "订单导出", "缓存击穿", "日志轮转", "证书续期", "数据库迁移", "消息重试", "权限校验", "图片压缩", "定时任务", "接口限流", "配置热更"];
        let mut ids = Vec::new();
        for t in topics {
            let m = add(&conn, &format!("{t}的处理办法"), &format!("{t}要按固定步骤处理"));
            asked(&conn, &format!("{t}怎么处理"), &m.memory_id);
            ids.push(m);
        }
        let ev = baseline(&conn, None);
        assert!(ev.skipped.is_none(), "{ev:?}");
        assert_eq!(ev.before.as_ref().unwrap().hit, topics.len());
        // 一条被取代：取代者接替，不算丢；三条被改写得查不到了：丢了；两条被判与事实不符 / 一条人工判错：有意移出，单列、不算变差
        let newer = add(&conn, "登录超时的新处理办法", "登录超时改用指数退避处理");
        supersede(&conn, &ids[0].memory_id, &newer.memory_id, "t").unwrap();
        for m in &ids[1..4] {
            let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
            x.title = format!("杂项 {}", &m.memory_id[2..6]);
            x.description = "无关的说明".into();
            store::save(&conn, x, "consolidate", "dream:t", None).unwrap();
        }
        for m in &ids[4..6] {
            let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
            x.verify_status = "fact_mismatch".into();
            store::save(&conn, x, "fact_mismatch", "dream:t", None).unwrap();
        }
        store::annotate(&conn, &ids[6].memory_id, "inaccurate", "human", true, None).unwrap();
        // 一条并入观察、自己被改写得查不到了：观察接替，不算丢（08 第五节第 6 小节）
        let obs = store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "project".into(), layer: "observation".into(), title: "权限校验的处理办法（观察）".into(), description: "权限校验要按固定步骤处理".into(), ..Default::default() }, "dream:t").unwrap();
        super::observe::add_evidence(&conn, &obs.memory_id, &ids[7], "support", false, Some("t")).unwrap();
        let mut x = store::get(&conn, &ids[7].memory_id).unwrap().unwrap();
        x.title = "杂项 观察依据".into();
        x.description = "无关的说明".into();
        store::save(&conn, x, "consolidate", "dream:t", None).unwrap();
        let ev = finish(&conn, ev);
        let q7 = ev.questions.iter().find(|q| q.memory_id == ids[7].memory_id).unwrap();
        assert_eq!((q7.after_via.as_deref(), q7.after_via_kind.as_deref()), (Some(obs.memory_id.as_str()), Some("observation")), "观察接替");
        assert_eq!(ev.lost.len(), 3, "{:?}", ev.lost);
        assert_eq!(ev.removed.len(), 3, "{:?}", ev.removed);
        assert_eq!(ev.removed.iter().filter(|q| q.removed.as_deref() == Some("与事实不符")).count(), 2);
        assert!(ev.worse);
        assert_eq!(ev.before_kept.as_ref().unwrap().total, topics.len() - 3, "变差只比剩下的题");
        let q0 = ev.questions.iter().find(|q| q.memory_id == ids[0].memory_id).unwrap();
        assert_eq!((q0.after_via.as_deref(), q0.after_via_kind.as_deref()), (Some(newer.memory_id.as_str()), Some("successor")), "取代者接替");
        assert!(label(&ev).unwrap().contains("另 3 题"), "{:?}", label(&ev));
    }

    #[test]
    fn deliberate_removals_are_not_regressions() {
        let conn = test_conn();
        let topics = ["登录超时", "订单导出", "缓存击穿", "日志轮转", "证书续期", "数据库迁移", "消息重试", "权限校验", "图片压缩", "定时任务", "接口限流", "配置热更"];
        let ids: Vec<MemoryItem> = topics.iter().map(|t| {
            let m = add(&conn, &format!("{t}的处理办法"), &format!("{t}要按固定步骤处理"));
            asked(&conn, &format!("{t}怎么处理"), &m.memory_id);
            m
        }).collect();
        let ev = baseline(&conn, None);
        for m in &ids[..8] {
            let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
            x.verify_status = "fact_mismatch".into();
            store::save(&conn, x, "fact_mismatch", "dream:t", None).unwrap();
        }
        let ev = finish(&conn, ev);
        assert!(!ev.worse, "{ev:?}");
        assert!(ev.lost.is_empty());
        assert_eq!(ev.removed.len(), 8);
    }

    #[test]
    fn outdated_by_human_counts_as_removed_and_lost_keeps_top5() {
        let conn = test_conn();
        let topics = ["登录超时", "订单导出", "缓存击穿", "日志轮转", "证书续期", "数据库迁移", "消息重试", "权限校验", "图片压缩", "定时任务", "接口限流", "配置热更"];
        let ids: Vec<MemoryItem> = topics.iter().map(|t| {
            let m = add(&conn, &format!("{t}的处理办法"), &format!("{t}要按固定步骤处理"));
            asked(&conn, &format!("{t}怎么处理"), &m.memory_id);
            m
        }).collect();
        let ev = baseline(&conn, None);
        assert!(ev.questions.iter().all(|q| !q.before_top.is_empty()));
        store::annotate(&conn, &ids[0].memory_id, "outdated", "human", true, None).unwrap();
        let mut x = store::get(&conn, &ids[1].memory_id).unwrap().unwrap();
        x.title = "杂项".into();
        x.description = "无关的说明".into();
        store::save(&conn, x, "consolidate", "dream:t", None).unwrap();
        let ev = finish(&conn, ev);
        assert_eq!(ev.removed.len(), 1);
        assert_eq!(ev.removed[0].removed.as_deref(), Some("已过时"));
        assert_eq!(ev.lost.len(), 1);
        assert!(ev.lost[0].before_top.contains(&ids[1].memory_id));
    }

    #[test]
    fn questions_include_adopted_auto_recall_and_dedup_after_ok() {
        let conn = test_conn();
        let m = add(&conn, "登录超时的处理办法", "登录超时要按固定步骤处理");
        let now = journal::now_ms();
        // 自动召回注入了它，随后被 memory_get 取用
        conn.execute(
            "INSERT INTO recall_log (log_id, agent, prompt, hits_json, injected_chars, latency_ms, status, created_at) VALUES ('l1', 'claude', '登录老是超时怎么办', ?1, 10, 1, 'ok', ?2)",
            params![json!([{ "id": m.memory_id }]).to_string(), now - 1000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tool_call (call_id, tool, params_json, status, created_at) VALUES ('c1', 'memory_get', ?1, 'ok', ?2)",
            params![json!({ "ids": [m.memory_id] }).to_string(), now - 500],
        )
        .unwrap();
        // 同一个问法：较新的一次没用上、较早的一次用上了
        let sid = journal::new_id("s_");
        conn.execute("INSERT INTO search_record (search_id, trace_id, query, created_at) VALUES (?1, 't_x', '登录超时怎么处理', ?2)", params![sid, now]).unwrap();
        conn.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES (?1, 0, 'memory', ?2)", params![sid, m.memory_id]).unwrap();
        let sid2 = journal::new_id("s_");
        conn.execute("INSERT INTO search_record (search_id, trace_id, query, created_at) VALUES (?1, 't_y', '登录超时怎么处理', ?2)", params![sid2, now - 10_000_000]).unwrap();
        conn.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES (?1, 0, 'memory', ?2)", params![sid2, m.memory_id]).unwrap();
        conn.execute(
            "INSERT INTO tool_call (call_id, trace_id, tool, params_json, status, created_at) VALUES ('c2', 't_y', 'memory_get', ?1, 'ok', ?2)",
            params![json!({ "ids": [m.memory_id] }).to_string(), now - 9_000_000],
        )
        .unwrap();
        let qs = questions(&conn, None);
        let queries: Vec<&str> = qs.iter().map(|q| q.query.as_str()).collect();
        assert!(queries.contains(&"登录老是超时怎么办"), "{queries:?}");
        assert!(queries.contains(&"登录超时怎么处理"), "{queries:?}");
    }

    #[test]
    fn skips_when_too_few_questions() {
        let conn = test_conn();
        let m = add(&conn, "唯一的结论", "只有一条");
        asked(&conn, "唯一的结论", &m.memory_id);
        assert!(baseline(&conn, None).skipped.is_some());
    }

    #[test]
    fn feature_comparison_runs_each_switch_and_keeps_asked_time() {
        let conn = test_conn();
        let topics = ["登录超时", "订单导出", "缓存击穿", "日志轮转", "证书续期", "数据库迁移", "消息重试", "权限校验", "图片压缩", "定时任务", "接口限流", "配置热更"];
        for t in topics {
            let m = add(&conn, &format!("{t}的处理办法"), &format!("{t}要按固定步骤处理"));
            asked(&conn, &format!("{t}怎么处理"), &m.memory_id);
        }
        let qs = questions(&conn, None);
        assert!(qs.iter().all(|q| q.asked_at.is_some()), "题目带上提问时间");
        let ev = compare_features(&conn);
        assert!(ev.skipped.is_none(), "{ev:?}");
        assert_eq!(ev.runs.len(), FEATURE_NAMES.len() + 2);
        assert_eq!(ev.runs[0].name, "all_on");
        assert_eq!(ev.runs[0].score.total, topics.len());
        assert_eq!(ev.runs[0].score.hit, topics.len());
        assert!(ev.runs.iter().all(|r| r.tokens > 0));
        assert!(ev.recommend.is_some());
        // 题少于 10 道跳过
        let empty = test_conn();
        assert!(compare_features(&empty).skipped.is_some());
    }
}
