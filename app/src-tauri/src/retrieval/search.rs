//! 历史会话检索与打分：`Score = R^α × T × N × S`。
//!
//! - R 相关度：两路各自排名，按名次融合（RRF）——整段词法（中文词 BM25、trigram 子串；查询实词只命中一部分的打折）、
//!   提问词法（只在提问上算 BM25；查询和历史提问是同一种文本）；各路的绝对分只用来过门槛；查询里的稀有符号精确命中时直通；
//! - T 时间：`0.7 + 0.3·e^(−λΔt)`，半衰期 30 天；
//! - N 相对新旧：同一项目里有更新的同类记录（共享文件且文本相近，或文本很相近）就降权；
//! - S 工作空间：同项目 1.3；也可只查当前项目；
//! - 时间路线（08 第七节）：查询里的「昨天」「上周」解析成窗口（`timeq`），窗口内的片段作为第三路按相关度排进融合；
//!   没传 time_from / time_to 时才做，不做硬过滤；时间说法从查询词里拿掉。

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::Instant;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{index, text, timeq};

const BM25_K: f64 = 6.0;
const MIN_RELEVANCE: f64 = 0.18;

/// 排序参数。默认值就是正式使用的；评测（tests/vector_diag.rs）可以临时换一组对比
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// Score = R^α × …：α 越大，强相关和弱相关拉得越开，时间、本项目加权越难反超
    pub alpha: f64,
    /// `fts_words` 里会话标题这一列的权重（正文 1.0、文件名 1.5）
    pub title_weight: f64,
    /// 查询用精确分词（入库仍用 cut_for_search）
    pub precise_query: bool,
    /// 查询去掉虚词（怎么、一下、的……）
    pub stopwords: bool,
    /// 覆盖率折损：查询实词只命中一部分时，词法分乘 `floor + (1 − floor) × 覆盖率`；1.0 = 不折
    pub coverage_floor: f64,
    /// 整段和提问两路怎么合：false = 四路名次直接相加；true = 词法、语义各取「0.8 × 较好 + 0.2 × 较差」，
    /// 答案只在回复里（提问没提这个词）的片段不再天生只有一半分
    pub best_of_pair: bool,
    /// 空洞过渡段（回复很短、没改过文件）的折损；1.0 = 不折
    pub echo_factor: f64,
    /// 稀有符号精确命中直通：命中的片段不超过这么多条才算稀有
    pub exact_df: usize,
}

/// 默认值来自评测（tests/vector_diag.rs，47 条查询）：
/// 标题权重 2、精确分词、覆盖率折损 0.6、α 1.3 在纯词法和混合检索下都不比原来差；
/// 去虚词、两路取优（混合检索下变差）、空洞段降权（没效果）试过，默认不开
impl Default for Tuning {
    fn default() -> Self {
        Tuning { alpha: 1.3, title_weight: 2.0, precise_query: true, stopwords: false, coverage_floor: 0.6, best_of_pair: false, echo_factor: 1.0, exact_df: 30 }
    }
}

static TUNING: LazyLock<RwLock<Tuning>> = LazyLock::new(|| RwLock::new(Tuning::default()));

pub fn tuning() -> Tuning {
    TUNING.read().map(|t| *t).unwrap_or_default()
}

/// 评测用：换一组排序参数
#[doc(hidden)]
pub fn set_tuning(t: Tuning) {
    if let Ok(mut g) = TUNING.write() {
        *g = t;
    }
}
/// RRF 的平滑常数：越小，第 1 名和第 20 名拉得越开
const RRF_K: f64 = 10.0;
/// 时间因子 T 的下限：旧内容最多打七折（0.5 时时间压过相关度，评测里正确答案常被近期的无关内容挤下去）
const T_FLOOR: f64 = 0.7;

/// 返回历史里的工具调用细节到什么程度（MCP 的 `tool_calls` 参数）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolDetail {
    /// 只给提问和回复正文
    None,
    /// 附上调用过的工具：工具名、目标、成败
    Summary,
    /// 再附上工具输出
    Full,
}

impl ToolDetail {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(ToolDetail::None),
            "summary" => Some(ToolDetail::Summary),
            "full" => Some(ToolDetail::Full),
            _ => None,
        }
    }

    /// 调用方没指定时用设置里的默认值（默认 none）
    pub fn or_default(value: Option<&str>) -> Result<Self, String> {
        match value {
            Some(v) => Self::parse(v).ok_or_else(|| "tool_calls 只能是 none / summary / full".to_string()),
            None => Ok(Self::parse(&crate::settings::load().retrieval.mcp.tool_calls_default).unwrap_or(ToolDetail::None)),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchRequest {
    pub query: String,
    /// `auto`（当前项目加权）/ `strict`（只查当前项目）/ 具体目录（只查这个项目）/ `all`
    pub project: Option<String>,
    /// 调用方所在目录（MCP 连接的工作目录）
    pub cwd: Option<String>,
    pub agent: Option<String>,
    /// 毫秒时间戳范围
    pub time_from: Option<i64>,
    pub time_to: Option<i64>,
    pub top_k: usize,
    /// 时间说法的基准时间（毫秒；默认现在，检索回放传当时的提问时间）
    pub anchor_ms: Option<i64>,
    /// 时间路线开关（默认按设置）
    pub time_route: Option<bool>,
}

impl Default for SearchRequest {
    fn default() -> Self {
        SearchRequest {
            query: String::new(),
            project: None,
            cwd: None,
            agent: None,
            time_from: None,
            time_to: None,
            top_k: crate::settings::load().retrieval.default_top_k as usize,
            anchor_ms: None,
            time_route: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScoreDetail {
    pub bm25: f64,
    /// 只在提问上算的 BM25
    pub ask: f64,
    pub trigram: f64,
    pub exact: bool,
    pub r_lex: f64,
    /// 词法一路的名次（从 1 起）
    pub rank_lex: Option<usize>,
    /// 提问一路的名次
    pub rank_ask: Option<usize>,
    /// 名次融合后的相关度 0~1
    pub r: f64,
    pub t: f64,
    pub n: f64,
    pub s: f64,
    /// 信息量：空洞的过渡段（回复很短、没改过文件）打折
    pub info: f64,
    /// 查询实词在这段里出现的比例（整段 / 提问）
    pub coverage: f64,
    pub mode: String,
    /// 落在查询里时间说法的窗口内（时间路线）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub in_window: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub target_type: &'static str,
    pub target_id: String,
    pub session_id: String,
    pub session_key: String,
    pub agent: String,
    pub project_dir: Option<String>,
    pub project_name: Option<String>,
    pub title: String,
    pub summary: String,
    /// 提问本身没信息量（「继续」「再试一次」）时是原提问，summary 换成它接的那一问
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<String>,
    /// 长任务切出来的续段（没有自己的提问，summary 是原问题）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub continued: bool,
    pub snippet: String,
    /// 片段没有回复正文，snippet 取自工具调用（MCP 不要工具细节时要去掉）
    #[serde(skip)]
    pub snippet_from_tools: bool,
    pub files: Vec<String>,
    pub time: Option<i64>,
    pub first_msg_index: i64,
    pub superseded_by: Option<String>,
    pub newer_count: usize,
    pub injection_warning: bool,
    pub score: f64,
    pub why: String,
    pub detail: ScoreDetail,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOutput {
    pub hits: Vec<SearchHit>,
    /// 只有 lexical（历史会话不用向量）
    pub mode: String,
    pub candidates: usize,
    pub took_ms: u64,
}

struct Candidate {
    rid: i64,
    bm25: f64,
    /// 只在提问（含续段的原问题）上算的 BM25
    ask: f64,
    trigram: f64,
    exact: bool,
    /// 查询实词覆盖率：整段、提问
    cov_all: f64,
    cov_ask: f64,
    /// 落在查询的时间窗口里
    in_window: bool,
}

struct Row {
    rid: i64,
    segment_id: String,
    session_id: String,
    provider: String,
    project_dir: Option<String>,
    ask: String,
    context: String,
    reply: String,
    files: Vec<String>,
    actions_text: String,
    content_hash: String,
    injection: bool,
    /// 这段成功改过 / 写过文件
    changed_files: bool,
    first_msg_index: i64,
    started_at: Option<i64>,
    ended_at: Option<i64>,
    title: String,
    session_key: String,
}

fn cand(map: &mut HashMap<i64, Candidate>, rid: i64) -> &mut Candidate {
    map.entry(rid).or_insert_with(|| Candidate { rid, bm25: 0.0, ask: 0.0, trigram: 0.0, exact: false, cov_all: 1.0, cov_ask: 1.0, in_window: false })
}

fn bm25_norm(score: f64) -> f64 {
    let s = score.max(0.0);
    s / (s + BM25_K)
}

pub fn search(req: &SearchRequest) -> Result<SearchOutput, String> {
    let started = Instant::now();
    let query = req.query.trim();
    if query.is_empty() {
        return Err("查询词不能为空".into());
    }
    let conn = index::open().map_err(|e| e.to_string())?;
    let tn = tuning();
    let mut candidates: HashMap<i64, Candidate> = HashMap::new();
    // 时间说法 → 窗口（显式给了时间范围就不做），从查询里拿掉
    let time_on = req.time_route.unwrap_or_else(|| crate::settings::load().retrieval.features.time_route) && req.time_from.is_none() && req.time_to.is_none();
    let window = if time_on {
        let anchor = req.anchor_ms.map(timeq::anchor_of_ms).unwrap_or_else(|| timeq::anchor_of(None));
        timeq::parse(query, anchor)
    } else {
        None
    };
    let stripped = window.as_ref().map(|w| timeq::strip(query, w));
    let query: &str = stripped.as_deref().filter(|s| !s.is_empty()).unwrap_or(query);
    let only_time = stripped.as_deref().is_some_and(str::is_empty);
    let query_terms = if only_time { Vec::new() } else { text::query_tokens(query, tn.precise_query, tn.stopwords) };

    // 1. 中文词 BM25（列权重：标题、正文、文件名）+ 提问
    if let Some(m) = text::terms_match(&query_terms) {
        let w = format!("{:.2}, 1.0, 1.5", tn.title_weight);
        let sql = format!("SELECT rowid, -bm25(fts_words, {w}) FROM fts_words WHERE fts_words MATCH ?1 ORDER BY bm25(fts_words, {w}) LIMIT 200");
        for (rid, s) in fts_query(&conn, &sql, &m) {
            cand(&mut candidates, rid).bm25 = s;
        }
        for (rid, s) in fts_query(&conn, "SELECT rowid, -bm25(fts_ask) FROM fts_ask WHERE fts_ask MATCH ?1 ORDER BY bm25(fts_ask) LIMIT 200", &m) {
            cand(&mut candidates, rid).ask = s;
        }
    }
    // 2. 代码符号、报错码：trigram 子串；稀有词精确命中直通
    let terms = if only_time { Vec::new() } else { text::trigram_terms(query) };
    if let Some(m) = text::trigram_match(&terms) {
        for (rid, s) in fts_query(&conn, "SELECT rowid, -bm25(fts_trigram) FROM fts_trigram WHERE fts_trigram MATCH ?1 ORDER BY bm25(fts_trigram) LIMIT 100", &m) {
            cand(&mut candidates, rid).trigram = s;
        }
        for term in terms.iter().filter(|t| text::is_code_like(t)) {
            let hits = fts_query(&conn, &format!("SELECT rowid, 0 FROM fts_trigram WHERE fts_trigram MATCH ?1 LIMIT {}", tn.exact_df + 1), &format!("\"{}\"", term.replace('"', "")));
            if !hits.is_empty() && hits.len() <= tn.exact_df {
                for (rid, _) in hits {
                    cand(&mut candidates, rid).exact = true;
                }
            }
        }
    }
    // 2.5 时间窗口：标出窗口内的候选；只有时间说法（「昨天做了什么」）时，窗口内的片段直接当候选
    if let Some(w) = &window {
        let (from, to) = w.ms_range();
        if only_time {
            let sql = "SELECT rid FROM segment WHERE COALESCE(ended_at, started_at) >= ?1 AND COALESCE(ended_at, started_at) < ?2 ORDER BY COALESCE(ended_at, started_at) DESC LIMIT 100";
            let rids: Vec<i64> = conn.prepare(sql).and_then(|mut st| st.query_map(params![from, to], |r| r.get::<_, i64>(0)).map(|rows| rows.flatten().collect())).unwrap_or_default();
            for rid in rids {
                cand(&mut candidates, rid).in_window = true;
            }
        } else if !candidates.is_empty() {
            let list = candidates.keys().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
            let sql = format!("SELECT rid FROM segment WHERE rid IN ({list}) AND COALESCE(ended_at, started_at) >= ?1 AND COALESCE(ended_at, started_at) < ?2");
            let rids: Vec<i64> = conn.prepare(&sql).and_then(|mut st| st.query_map(params![from, to], |r| r.get::<_, i64>(0)).map(|rows| rows.flatten().collect())).unwrap_or_default();
            for rid in rids {
                if let Some(c) = candidates.get_mut(&rid) {
                    c.in_window = true;
                }
            }
        }
    }
    let candidate_count = candidates.len();
    let mode = "lexical";
    if tn.coverage_floor < 1.0 {
        fill_coverage(&conn, &mut candidates, &query_terms);
    }

    // 3. 相关度 R：先用各路的绝对分过门槛，再按名次融合（RRF）
    let mut scored: Vec<(Candidate, ScoreDetail)> = candidates
        .into_values()
        .filter_map(|c| {
            let r_lex = bm25_norm(c.bm25).max(bm25_norm(c.trigram)).max(bm25_norm(c.ask));
            (c.exact || r_lex >= MIN_RELEVANCE || (only_time && c.in_window)).then(|| {
                let d = ScoreDetail { bm25: c.bm25, ask: c.ask, trigram: c.trigram, exact: c.exact, r_lex, mode: mode.into(), ..Default::default() };
                (c, d)
            })
        })
        .collect();
    fuse_ranks(&mut scored, &tn);
    scored.sort_by(|a, b| b.1.r.total_cmp(&a.1.r));
    scored.truncate(150);

    // 4. 读出片段，按条件过滤
    let rows = load_rows(&conn, &scored.iter().map(|(c, _)| c.rid).collect::<Vec<_>>());
    let here = req.cwd.as_deref().map(crate::workspace::resolve);
    let mut project_of: HashMap<String, (String, String)> = HashMap::new();
    let mut resolve = |dir: &Option<String>| -> Option<(String, String)> {
        let d = dir.as_ref()?;
        Some(project_of.entry(d.clone()).or_insert_with(|| {
            let w = crate::workspace::resolve(d);
            (w.project_id, w.project_name)
        }).clone())
    };
    let strict_project: Option<String> = match req.project.as_deref() {
        Some("strict") => here.as_ref().map(|w| w.project_id.clone()),
        Some(p) if !matches!(p, "auto" | "all" | "") => Some(crate::workspace::resolve(p).project_id),
        _ => None,
    };
    let cfg = crate::settings::load().retrieval;
    let now = chrono::Utc::now().timestamp_millis();

    struct Scored {
        row: Row,
        detail: ScoreDetail,
        project: Option<(String, String)>,
    }
    let mut list: Vec<Scored> = Vec::new();
    for (cand, mut detail) in scored {
        let Some(row) = rows.get(&cand.rid) else { continue };
        let row = row.clone_row();
        if let Some(a) = req.agent.as_deref().filter(|a| !a.is_empty() && *a != "all") {
            if row.provider != a {
                continue;
            }
        }
        let at = row.ended_at.or(row.started_at);
        if let (Some(from), Some(at)) = (req.time_from, at) {
            if at < from {
                continue;
            }
        }
        if let (Some(to), Some(at)) = (req.time_to, at) {
            if at > to {
                continue;
            }
        }
        let project = resolve(&row.project_dir);
        if let Some(p) = &strict_project {
            if project.as_ref().map(|x| &x.0) != Some(p) {
                continue;
            }
        }
        let days = at.map(|a| (now - a).max(0) as f64 / 86_400_000.0).unwrap_or(365.0);
        // 落在查询时间窗口里的不按新近度衰减（问的就是那段时间）
        detail.t = if detail.in_window { 1.0 } else { T_FLOOR + (1.0 - T_FLOOR) * (-(std::f64::consts::LN_2 / cfg.half_life_days) * days).exp() };
        detail.s = match (&here, &project) {
            (Some(h), Some(p)) if h.project_id == p.0 => cfg.same_project_boost,
            _ => 1.0,
        };
        detail.n = 1.0;
        detail.info = if tn.echo_factor < 1.0 && row.reply.trim().chars().count() < 80 && !row.changed_files { tn.echo_factor } else { 1.0 };
        list.push(Scored { row, detail, project });
    }

    // 5. 相对新旧 N：候选之间两两比较（同项目、更新、相近）
    let sets: Vec<HashSet<String>> = list.iter().map(|s| text::token_set(&format!("{}\n{}", s.row.ask, s.row.reply))).collect();
    // 「问的是同一件事」看真正的问题：没信息量的提问换成它接的那一问；续段没有自己的提问，不参与
    let asks: Vec<HashSet<String>> = list
        .iter()
        .map(|s| if s.row.ask.is_empty() { HashSet::new() } else { text::token_set(s.row.topic()) })
        .collect();
    let mut newer: Vec<Vec<usize>> = vec![Vec::new(); list.len()];
    for i in 0..list.len() {
        for j in 0..list.len() {
            if i == j {
                continue;
            }
            let (old, new) = (&list[i], &list[j]);
            if old.row.project_dir.is_none() || old.row.project_dir != new.row.project_dir || old.row.content_hash == new.row.content_hash {
                continue;
            }
            let (Some(a), Some(b)) = (old.row.started_at, new.row.started_at) else { continue };
            if b <= a {
                continue;
            }
            let shared_files = old.row.files.iter().any(|f| new.row.files.contains(f));
            let sim = text::jaccard(&sets[i], &sets[j]);
            // 问的是同一件事（提问很像）也算
            let ask_sim = text::jaccard(&asks[i], &asks[j]);
            if (shared_files && sim >= 0.2) || sim >= 0.45 || ask_sim >= 0.45 {
                newer[i].push(j);
            }
        }
    }
    let mut superseded: Vec<Option<String>> = vec![None; list.len()];
    for i in 0..list.len() {
        let ns = &newer[i];
        if ns.is_empty() {
            continue;
        }
        let latest = ns.iter().max_by_key(|j| list[**j].row.started_at).copied();
        superseded[i] = latest.map(|j| list[j].row.segment_id.clone());
        // 问的就是那段时间：窗口内的旧记录照样标出被谁取代，但不降权
        if !list[i].detail.in_window {
            list[i].detail.n = if ns.len() >= 2 { 0.6 } else { 0.75 };
        }
    }

    // 6. 综合分、按内容去重（续接会话复制过来的同一段）
    let mut hits: Vec<SearchHit> = list
        .into_iter()
        .zip(superseded)
        .zip(newer.iter().map(Vec::len))
        .map(|((s, sup), newer_count)| {
            let mut d = s.detail;
            let score = d.r.powf(tn.alpha) * d.t * d.n * d.s * d.info;
            let why = explain(&d, newer_count, &terms);
            d.mode = mode.into();
            let topic = s.row.topic();
            let summary = text::truncate_chars(if topic.is_empty() { &s.row.title } else { topic }, 200);
            // 续段、没信息量的提问：summary 换成它接的那一问，原提问另外带上（界面显示成小标签）
            let continued = !s.row.context.is_empty() && s.row.ask.is_empty();
            let follow_up = (!s.row.context.is_empty() && !s.row.ask.is_empty()).then(|| text::truncate_chars(&s.row.ask, 40));
            SearchHit {
                target_type: "segment",
                target_id: s.row.segment_id,
                session_id: s.row.session_id,
                session_key: s.row.session_key,
                agent: s.row.provider,
                project_dir: s.row.project_dir,
                project_name: s.project.map(|p| p.1),
                title: s.row.title,
                summary,
                follow_up,
                continued,
                snippet: snippet(&s.row.reply, &s.row.actions_text, query),
                snippet_from_tools: s.row.reply.trim().is_empty(),
                files: s.row.files.into_iter().take(8).collect(),
                time: s.row.ended_at.or(s.row.started_at),
                first_msg_index: s.row.first_msg_index,
                superseded_by: sup,
                newer_count,
                injection_warning: s.row.injection,
                score,
                why,
                detail: d,
            }
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut seen_hash = HashSet::new();
    let hash_of: HashMap<String, String> = rows.values().map(|r| (r.segment_id.clone(), r.content_hash.clone())).collect();
    hits.retain(|h| seen_hash.insert(hash_of.get(&h.target_id).cloned().unwrap_or_default()));
    let mut hits = diversify(hits, cfg.per_session as usize);
    hits.truncate(req.top_k.clamp(1, 50));
    Ok(SearchOutput { hits, mode: mode.into(), candidates: candidate_count, took_ms: started.elapsed().as_millis() as u64 })
}

/// 按名次融合（RRF）：整段词法一路、提问一路，各自排名后 `R = Σ 1 / (k + 名次)`，再除以「两路都第一」时的值归一到 0~1。
///
/// - 不比较两路分数的绝对大小，两路都靠前的自然排前面；
/// - 某一路这次没有任何候选（查询里没有可用的词）就不计入分母；
/// - 稀有符号精确命中仍然直通：排在词法一路最前，且 `R ≥ 0.85`。
fn fuse_ranks(scored: &mut [(Candidate, ScoreDetail)], tn: &Tuning) {
    let cov = |c: f64| tn.coverage_floor + (1.0 - tn.coverage_floor) * c;
    // 分数相同的（同一段内容的多个副本）名次相同
    let rank_by = |key: &dyn Fn(&(Candidate, ScoreDetail)) -> Option<(bool, f64)>| -> HashMap<i64, usize> {
        let mut v: Vec<(i64, (bool, f64))> = scored.iter().filter_map(|x| key(x).map(|k| (x.0.rid, k))).collect();
        v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(b.1 .1.total_cmp(&a.1 .1)));
        let mut out = HashMap::with_capacity(v.len());
        let mut rank = 0;
        for (i, (rid, key)) in v.iter().enumerate() {
            if i == 0 || *key != v[i - 1].1 {
                rank = i + 1;
            }
            out.insert(*rid, rank);
        }
        out
    };
    let lex = rank_by(&|(c, _)| (c.exact || c.bm25 > 0.0 || c.trigram > 0.0).then_some((c.exact, (bm25_norm(c.bm25) * cov(c.cov_all)).max(bm25_norm(c.trigram)))));
    let ask = rank_by(&|(c, _)| (c.ask > 0.0).then_some((false, c.ask * cov(c.cov_ask))));
    // 时间路线：窗口内的按相关度排（不按新近度）；只有时间说法时都没有相关度，按 rid（入库先后）稳定排
    let time = rank_by(&|(c, _)| c.in_window.then_some((c.exact, (bm25_norm(c.bm25) * cov(c.cov_all)).max(bm25_norm(c.trigram)).max(bm25_norm(c.ask)) + c.rid as f64 * 1e-12)));
    let k = RRF_K;
    let lex_weight: f64 = if lex.is_empty() { 0.0 } else { 1.0 };
    let ask_weight: f64 = if ask.is_empty() { 0.0 } else { 1.0 };
    let time_weight: f64 = if time.is_empty() { 0.0 } else { 1.0 };
    // 两路合一：较好的占 0.8、较差的 0.2（两路都第一时还是满分）
    let pair = |a: f64, b: f64| 0.8 * a.max(b) + 0.2 * a.min(b);
    let best = if tn.best_of_pair { lex_weight.max(ask_weight) / (k + 1.0) } else { (lex_weight + ask_weight) / (k + 1.0) } + time_weight / (k + 1.0);
    if best <= 0.0 {
        return;
    }
    for (c, d) in scored.iter_mut() {
        d.rank_lex = lex.get(&c.rid).copied();
        d.rank_ask = ask.get(&c.rid).copied();
        d.coverage = c.cov_all;
        d.in_window = c.in_window;
        let a = d.rank_lex.map(|r| lex_weight / (k + r as f64)).unwrap_or(0.0);
        let b = d.rank_ask.map(|r| ask_weight / (k + r as f64)).unwrap_or(0.0);
        let t = time.get(&c.rid).map(|r| time_weight / (k + *r as f64)).unwrap_or(0.0);
        // 某一路这次整体没有候选，就只用另一路，不打 0.8 的折
        let raw = if tn.best_of_pair && lex_weight > 0.0 && ask_weight > 0.0 { pair(a, b) } else { a + b } + t;
        d.r = raw / best;
        if c.exact {
            d.r = d.r.max(0.85 + 0.15 * d.r);
        }
    }
}

/// 查询实词（≥ 2 个字）在候选片段里出现的比例：整段（标题、提问、上下文、回复、动作、文件）和提问（含原问题）。
/// 只算词法命中的候选
fn fill_coverage(conn: &Connection, candidates: &mut HashMap<i64, Candidate>, terms: &[String]) {
    let words: Vec<&String> = terms.iter().filter(|t| t.chars().count() >= 2).collect();
    if words.len() < 2 {
        return;
    }
    let rids: Vec<i64> = candidates.values().filter(|c| c.bm25 > 0.0 || c.ask > 0.0).map(|c| c.rid).collect();
    if rids.is_empty() {
        return;
    }
    let list = rids.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT g.rid, COALESCE(s.title, '') || ' ' || COALESCE(g.ask, '') || ' ' || COALESCE(g.context, '') || ' ' || COALESCE(g.reply, '') || ' ' || COALESCE(g.actions_json, '') || ' ' || COALESCE(g.files_json, ''),
                COALESCE(g.ask, '') || ' ' || COALESCE(g.context, '')
         FROM segment g LEFT JOIN session s ON s.session_id = g.session_id WHERE g.rid IN ({list})"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else { return };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))) else { return };
    let n = words.len() as f64;
    for (rid, all, ask) in rows.flatten() {
        let (all, ask) = (all.to_lowercase(), ask.to_lowercase());
        if let Some(c) = candidates.get_mut(&rid) {
            c.cov_all = words.iter().filter(|w| all.contains(w.as_str())).count() as f64 / n;
            c.cov_ask = words.iter().filter(|w| ask.contains(w.as_str())).count() as f64 / n;
        }
    }
}

/// 同一个会话最多占前排 `cap` 个位置，其余的排到后面（不丢）
fn diversify(hits: Vec<SearchHit>, cap: usize) -> Vec<SearchHit> {
    let mut per: HashMap<String, usize> = HashMap::new();
    let (mut front, mut back) = (Vec::new(), Vec::new());
    for h in hits {
        let n = per.entry(h.session_id.clone()).or_default();
        *n += 1;
        if *n <= cap {
            front.push(h);
        } else {
            back.push(h);
        }
    }
    front.extend(back);
    front
}

fn explain(d: &ScoreDetail, newer: usize, terms: &[String]) -> String {
    let mut parts = Vec::new();
    if d.exact {
        parts.push(format!("精确命中 {}", terms.first().cloned().unwrap_or_default()));
    } else if d.bm25 > 0.0 {
        parts.push("关键词命中".to_string());
    } else if d.trigram > 0.0 {
        parts.push("子串命中".to_string());
    }
    if d.in_window {
        parts.push("时间对得上".into());
    }
    if d.s > 1.0 {
        parts.push("本项目".into());
    }
    if newer > 0 {
        parts.push(format!("有 {newer} 条更新的相关记录"));
    }
    parts.join(" · ")
}

fn snippet(reply: &str, actions: &str, query: &str) -> String {
    let source = if reply.trim().is_empty() { actions } else { reply };
    let lower = source.to_lowercase();
    let pos = text::tokens(query).iter().filter(|t| t.chars().count() >= 2).find_map(|t| lower.find(t.as_str()));
    match pos {
        Some(p) => {
            let start = source[..p.min(source.len())].char_indices().rev().nth(80).map(|(i, _)| i).unwrap_or(0);
            let s = text::truncate_chars(&source[start..], 320);
            if start > 0 {
                format!("…{s}")
            } else {
                s
            }
        }
        None => text::truncate_chars(source, 320),
    }
}

fn fts_query(conn: &Connection, sql: &str, m: &str) -> Vec<(i64, f64)> {
    let Ok(mut stmt) = conn.prepare(sql) else { return Vec::new() };
    stmt.query_map(params![m], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

impl Row {
    /// 这段真正在做的事：有信息量的提问，否则是它接着的那一问
    fn topic(&self) -> &str {
        text::topic(&self.ask, &self.context)
    }

    fn clone_row(&self) -> Row {
        Row {
            rid: self.rid,
            segment_id: self.segment_id.clone(),
            session_id: self.session_id.clone(),
            provider: self.provider.clone(),
            project_dir: self.project_dir.clone(),
            ask: self.ask.clone(),
            context: self.context.clone(),
            reply: self.reply.clone(),
            files: self.files.clone(),
            actions_text: self.actions_text.clone(),
            content_hash: self.content_hash.clone(),
            injection: self.injection,
            changed_files: self.changed_files,
            first_msg_index: self.first_msg_index,
            started_at: self.started_at,
            ended_at: self.ended_at,
            title: self.title.clone(),
            session_key: self.session_key.clone(),
        }
    }
}

fn load_rows(conn: &Connection, rids: &[i64]) -> HashMap<i64, Row> {
    let mut out = HashMap::new();
    if rids.is_empty() {
        return out;
    }
    let list = rids.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT g.rid, g.segment_id, g.session_id, g.provider, g.project_dir, COALESCE(g.ask,''), COALESCE(g.reply,''), g.files_json,
                g.actions_json, g.content_hash, g.injection_flag, g.first_msg_index, g.started_at, g.ended_at,
                COALESCE(s.title, ''), {key}, COALESCE(g.context, '')
         FROM segment g LEFT JOIN session s ON s.session_id = g.session_id WHERE g.rid IN ({list})",
        key = index::SEGMENT_SESSION_KEY
    );
    let Ok(mut stmt) = conn.prepare(&sql) else { return out };
    let rows = stmt.query_map([], |r| {
        let files: Vec<String> = r.get::<_, Option<String>>(7)?.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let actions: Vec<index::Action> = r.get::<_, Option<String>>(8)?.and_then(|j| serde_json::from_str::<Vec<Value>>(&j).ok()).map(|v| {
            v.into_iter()
                .map(|a| index::Action {
                    tool: a["tool"].as_str().unwrap_or_default().into(),
                    title: a["title"].as_str().unwrap_or_default().into(),
                    kind: a["kind"].as_str().unwrap_or_default().into(),
                    status: a["status"].as_str().unwrap_or_default().into(),
                })
                .collect()
        }).unwrap_or_default();
        let changed_files = actions.iter().any(|a| matches!(a.kind.as_str(), "edit" | "write") && a.status == "success");
        Ok(Row {
            rid: r.get(0)?,
            segment_id: r.get(1)?,
            session_id: r.get(2)?,
            provider: r.get(3)?,
            project_dir: r.get(4)?,
            ask: r.get(5)?,
            reply: r.get(6)?,
            files,
            actions_text: actions.iter().map(|a| format!("{} {}", a.tool, a.title)).collect::<Vec<_>>().join("\n"),
            content_hash: r.get(9)?,
            injection: r.get::<_, i64>(10)? != 0,
            changed_files,
            first_msg_index: r.get(11)?,
            started_at: r.get(12)?,
            ended_at: r.get(13)?,
            title: r.get(14)?,
            session_key: r.get(15)?,
            context: r.get(16)?,
        })
    });
    if let Ok(rows) = rows {
        for row in rows.flatten() {
            out.insert(row.rid, row);
        }
    }
    out
}

// ─── 查看片段 ──────────────────────────────────────────────────────────────

/// 片段详情：完整的提问、回复、动作、文件，前后片段；`include_raw` 时再读原始记录里这段的消息
/// 若干片段的工具调用细节：Summary 只有工具名、目标、成败；Full 再加工具输出摘录
pub fn tool_details(target_ids: &[String], detail: ToolDetail) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    if detail == ToolDetail::None || target_ids.is_empty() {
        return out;
    }
    let Ok(conn) = index::open() else { return out };
    for id in target_ids {
        let row = conn.query_row(
            "SELECT actions_json, COALESCE(raw_excerpt, '') FROM segment WHERE segment_id = ?1",
            params![id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
        );
        let Ok((actions, raw)) = row else { continue };
        let calls: Vec<Value> = actions
            .and_then(|j| serde_json::from_str::<Vec<Value>>(&j).ok())
            .unwrap_or_default()
            .into_iter()
            .take(40)
            .map(|a| json!({ "tool": a["tool"], "target": a["title"], "status": a["status"] }))
            .collect();
        let mut v = json!({ "tool_calls": calls });
        if detail == ToolDetail::Full {
            v["tool_output"] = json!(text::truncate_chars(&raw, 3000));
        }
        out.insert(id.clone(), v);
    }
    out
}

pub fn inspect(target_id: &str, include_raw: bool) -> Result<Value, String> {
    inspect_with(target_id, include_raw, ToolDetail::Full)
}

/// 查看片段。`detail` 控制工具调用细节：None 去掉执行过的动作，原始消息里也不带工具调用；
/// Summary 带动作列表和原始消息里的工具调用（不带输出）；Full 全带
pub fn inspect_with(target_id: &str, include_raw: bool, detail: ToolDetail) -> Result<Value, String> {
    let conn = index::open().map_err(|e| e.to_string())?;
    let seg = conn
        .query_row(
            &format!("SELECT g.segment_id, g.session_id, g.seq, g.provider, g.project_dir, g.ask, g.reply, g.actions_json, g.files_json,
                    g.injection_flag, g.first_msg_index, g.last_msg_index, g.started_at, g.ended_at, g.content_hash,
                    s.title, {key}, COALESCE(g.source_path, s.source_path), s.seg_count, g.first_msg_id, g.last_msg_id, g.context
             FROM segment g LEFT JOIN session s ON s.session_id = g.session_id WHERE g.segment_id = ?1", key = index::SEGMENT_SESSION_KEY),
            params![target_id],
            |r| {
                Ok(json!({
                    "segmentId": r.get::<_, String>(0)?, "sessionId": r.get::<_, String>(1)?, "seq": r.get::<_, i64>(2)?,
                    "agent": r.get::<_, String>(3)?, "projectDir": r.get::<_, Option<String>>(4)?,
                    "ask": r.get::<_, Option<String>>(5)?, "reply": r.get::<_, Option<String>>(6)?,
                    "actions": r.get::<_, Option<String>>(7)?.and_then(|j| serde_json::from_str::<Value>(&j).ok()),
                    "files": r.get::<_, Option<String>>(8)?.and_then(|j| serde_json::from_str::<Value>(&j).ok()),
                    "injectionWarning": r.get::<_, i64>(9)? != 0,
                    "firstMsgIndex": r.get::<_, i64>(10)?, "lastMsgIndex": r.get::<_, i64>(11)?,
                    "startedAt": r.get::<_, Option<i64>>(12)?, "endedAt": r.get::<_, Option<i64>>(13)?,
                    "contentHash": r.get::<_, String>(14)?, "title": r.get::<_, Option<String>>(15)?,
                    "sessionKey": r.get::<_, Option<String>>(16)?, "sourcePath": r.get::<_, Option<String>>(17)?,
                    "segmentCount": r.get::<_, Option<i64>>(18)?, "firstMsgId": r.get::<_, Option<String>>(19)?,
                    "lastMsgId": r.get::<_, Option<String>>(20)?,
                    "context": r.get::<_, Option<String>>(21)?.filter(|c| !c.is_empty()),
                }))
            },
        )
        .map_err(|_| format!("没有这个片段：{target_id}"))?;
    let session_id = seg["sessionId"].as_str().unwrap_or_default().to_string();
    let seq = seg["seq"].as_i64().unwrap_or(0);
    let neighbor = |delta: i64| -> Option<String> {
        conn.query_row("SELECT segment_id FROM segment WHERE session_id = ?1 AND seq = ?2", params![session_id, seq + delta], |r| r.get(0)).ok()
    };
    let mut out = seg.clone();
    out["prevSegmentId"] = json!(neighbor(-1));
    out["nextSegmentId"] = json!(neighbor(1));
    if detail == ToolDetail::None {
        if let Some(obj) = out.as_object_mut() {
            obj.remove("actions");
        }
    }
    if include_raw {
        out["raw"] = raw_messages(&seg, detail).unwrap_or_else(|e| json!({ "error": e }));
    }
    Ok(out)
}

fn raw_messages(seg: &Value, detail: ToolDetail) -> Result<Value, String> {
    let source = seg["sourcePath"].as_str().ok_or("会话源文件未知")?;
    let agent = seg["agent"].as_str().unwrap_or_default();
    let messages = crate::session_manager::load_messages(agent, source).map_err(|_| "原始记录已不在本机（可能已被 Agent 清理）".to_string())?;
    let (from, to) = (seg["firstMsgIndex"].as_i64().unwrap_or(0) as usize, seg["lastMsgIndex"].as_i64().unwrap_or(0) as usize);
    let mut budget = 20_000usize;
    let mut out = Vec::new();
    for m in messages.iter().skip(from).take(to.saturating_sub(from) + 1) {
        if m.injected {
            continue;
        }
        let mut parts = Vec::new();
        for b in &m.blocks {
            use crate::session_manager::model::SessionBlock::*;
            match b {
                Text { text: t, .. } => parts.push(text::strip_wrappers(t)),
                ToolCall { raw_name, title, input_preview, .. } if !index::is_memory_tool(raw_name) => match detail {
                    ToolDetail::None => {}
                    ToolDetail::Summary => parts.push(format!("[调用 {raw_name}] {title}")),
                    ToolDetail::Full => parts.push(format!("[调用 {raw_name}] {title}\n{input_preview}")),
                },
                ToolResult { preview, .. } if detail == ToolDetail::Full => parts.push(format!("[结果] {preview}")),
                _ => {}
            }
        }
        if parts.is_empty() {
            // 只有工具调用 / 结果的消息：不要工具细节时整条跳过
            use crate::session_manager::model::SessionBlock;
            let tool_only = m.blocks.iter().any(|b| matches!(b, SessionBlock::ToolCall { .. } | SessionBlock::ToolResult { .. }));
            if tool_only || m.content.is_empty() {
                continue;
            }
            parts.push(m.content.clone());
        }
        let body = text::redact(&parts.join("\n"));
        let body = text::truncate_chars(&body, budget.min(6000));
        budget = budget.saturating_sub(body.chars().count());
        out.push(json!({ "role": m.role, "ts": m.ts, "text": body }));
        if budget == 0 {
            break;
        }
    }
    Ok(Value::Array(out))
}
