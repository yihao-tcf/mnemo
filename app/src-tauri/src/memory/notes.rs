//! 每日笔记：`vault/daily/YYYY-MM-DD.md`。三条原则：
//!
//! 1. **按主题分段**：`## 主题`，不按时间流水；
//! 2. **人机双层混排**：普通 bullet 给人读；`## Verified extraction - HH:MM (run ext_x)` 块里每条
//!    `- [kind|salience] 标题` 带 `claim: <memory_id>` / `quote` / `sources`，与 `memory_item` 一一对应；
//! 3. **Append-Only**：机器（日间增量提取、日终补齐、`daily_append`）只在文件末尾追加 `##` 段，
//!    推翻旧结论时追加 `## 更新 — <主题>` 并写明 supersede 对象；不回改前文。
//!
//! 人可以自由改全文（智忆编辑器或 Obsidian）：
//! - 新写的 bullet → 人工记忆（可靠度 1.0）；改了它 → 同一条记忆留版本；删了它 → 记忆标已作废；
//! - 删掉某条 Verified extraction → 对应记忆标已作废；改了它的标题文字 → 按人工编辑留版本。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use super::vault;
use crate::retrieval::{index, journal, text};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Extraction {
    pub kind: String,
    pub salience: String,
    pub text: String,
    pub claim: Option<String>,
    pub quote: Option<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// 原标题
    pub title: String,
    /// topic / update / extraction / meta
    pub kind: String,
    /// 主题名（去掉日期前缀；更新段是它更新的主题）
    pub topic: String,
    /// 段落锚点（详情页跳转用）
    pub anchor: String,
    pub time: Option<String>,
    pub run_id: Option<String>,
    pub bullets: Vec<String>,
    pub extractions: Vec<Extraction>,
    /// 这一段 supersede 的记忆 ID
    pub supersedes: Vec<String>,
    /// 标题所在行（从 0 开始）
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Parsed {
    pub date: Option<String>,
    pub spaces: Vec<String>,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Topic {
    pub title: String,
    pub is_update: bool,
    /// 同一主题的「更新 —」段数（日历上的 ↻ 角标）
    pub updates: usize,
    pub anchor: String,
}

static EXTRACTION_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^verified\s+extraction\b(?:\s*[-–—:]\s*(\d{1,2}:\d{2}))?(?:\s*\(run\s+([\w.-]+)\))?").unwrap());
static UPDATE_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:更新|update)\s*[-–—:：]+\s*(.+)$").unwrap());
static DATE_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\d{4}[-/.年]\d{1,2}[-/.月]\d{1,2}日?|\d{1,2}[-/.月]\d{1,2}日?)\s*[-–—:：·]?\s*").unwrap());
static TRAIL_PAREN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[（(][^（）()]*[）)]\s*$").unwrap());
static EXTRACT_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[([A-Za-z_]+)\s*\|\s*([A-Za-z]+)\]\s*(.+)$").unwrap());
static MEMORY_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bm_[0-9a-zA-Z]{4,}\b").unwrap());
static AGENT_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[(Human|人工)\]\s*").unwrap());

const META_TITLES: [&str; 5] = ["其他状态", "other status", "元数据", "metadata", "状态"];

pub fn rel_of(date: &str) -> String {
    format!("daily/{date}.md")
}

fn clean_topic(title: &str) -> String {
    let t = DATE_PREFIX.replace(title.trim(), "").trim().to_string();
    if t.is_empty() {
        title.trim().to_string()
    } else {
        t
    }
}

fn base_topic(title: &str) -> String {
    TRAIL_PAREN.replace(&clean_topic(title), "").trim().to_string()
}

fn anchor_of(title: &str, n: usize) -> String {
    format!("s{n}-{}", text::sha16(title).chars().take(6).collect::<String>())
}

/// bullet 规范化：去掉 `- ` 前缀、合并空白（算哈希用）
pub fn normalize_line(s: &str) -> String {
    let t = s.trim().trim_start_matches(['-', '*', '+']).trim();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn line_hash(s: &str) -> String {
    text::sha16(&normalize_line(s))
}

/// 解析一天的笔记
pub fn parse(content: &str) -> Parsed {
    let mut out = Parsed::default();
    let mut lines: Vec<&str> = content.lines().collect();
    let mut offset = 0;
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---") {
            let fm = lines[1..=end].join("\n");
            if let Ok(v) = serde_yaml::from_str::<serde_yaml::Value>(&fm) {
                out.date = v.get("date").and_then(|d| d.as_str().map(str::to_string).or_else(|| serde_yaml::to_string(d).ok().map(|s| s.trim().to_string())));
                out.spaces = v.get("spaces").and_then(|s| s.as_sequence()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            }
            offset = end + 2;
        }
    }
    lines = lines.split_off(offset.min(lines.len()));
    let mut current: Option<Section> = None;
    let mut n = 0;
    let push_bullet = |sec: &mut Section, line: &str, cont: bool| {
        if cont {
            if let Some(last) = sec.bullets.last_mut() {
                last.push('\n');
                last.push_str(line);
                return;
            }
        }
        sec.bullets.push(line.to_string());
    };
    let finish = |sec: Section, out: &mut Parsed| {
        let mut sec = sec;
        if sec.kind == "extraction" {
            sec.extractions = parse_extractions(&sec.bullets);
        }
        for b in &sec.bullets {
            if b.to_lowercase().contains("supersede") {
                for m in MEMORY_ID.find_iter(b) {
                    sec.supersedes.push(m.as_str().to_string());
                }
            }
        }
        if !(sec.kind == "topic" && sec.title.is_empty() && sec.bullets.is_empty()) {
            out.sections.push(sec);
        }
    };
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim_end();
        if let Some(h) = line.strip_prefix("## ") {
            if let Some(sec) = current.take() {
                finish(sec, &mut out);
            }
            n += 1;
            let title = h.trim().to_string();
            let mut sec = Section { title: title.clone(), anchor: anchor_of(&title, n), line: i + offset, ..Default::default() };
            if let Some(c) = EXTRACTION_HEAD.captures(&title) {
                sec.kind = "extraction".into();
                sec.topic = "Verified extraction".into();
                sec.time = c.get(1).map(|m| m.as_str().to_string());
                sec.run_id = c.get(2).map(|m| m.as_str().to_string());
            } else if let Some(c) = UPDATE_HEAD.captures(&title) {
                sec.kind = "update".into();
                sec.topic = base_topic(&c[1]);
            } else if META_TITLES.iter().any(|m| title.trim().eq_ignore_ascii_case(m)) {
                sec.kind = "meta".into();
                sec.topic = title.clone();
            } else {
                sec.kind = "topic".into();
                sec.topic = clean_topic(&title);
            }
            current = Some(sec);
            continue;
        }
        if line.trim().is_empty() || line.starts_with("# ") {
            continue;
        }
        let sec = current.get_or_insert_with(|| Section { kind: "topic".into(), topic: "随手记".into(), title: String::new(), anchor: anchor_of("随手记", 0), ..Default::default() });
        let is_bullet = line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ");
        let indented = line.starts_with(' ') || line.starts_with('\t');
        push_bullet(sec, line, !is_bullet && indented);
    }
    if let Some(sec) = current.take() {
        finish(sec, &mut out);
    }
    // 只有前言没有标题的「随手记」也给个标题
    for s in &mut out.sections {
        if s.title.is_empty() {
            s.title = s.topic.clone();
        }
    }
    out
}

fn parse_extractions(bullets: &[String]) -> Vec<Extraction> {
    let mut out = Vec::new();
    for b in bullets {
        let mut lines = b.lines();
        let head = normalize_line(lines.next().unwrap_or_default());
        let Some(c) = EXTRACT_ITEM.captures(&head) else { continue };
        let mut e = Extraction { kind: c[1].to_lowercase(), salience: c[2].to_lowercase(), text: c[3].trim().to_string(), ..Default::default() };
        for l in lines {
            let l = normalize_line(l);
            if let Some(v) = l.strip_prefix("claim:").or_else(|| l.strip_prefix("claim：")) {
                e.claim = MEMORY_ID.find(v).map(|m| m.as_str().to_string()).or_else(|| Some(v.trim().to_string()).filter(|s| !s.is_empty()));
            } else if let Some(v) = l.strip_prefix("quote:").or_else(|| l.strip_prefix("quote：")) {
                e.quote = Some(v.trim().trim_matches('"').trim_matches('“').trim_matches('”').to_string()).filter(|s| !s.is_empty());
            } else if let Some(v) = l.strip_prefix("sources:").or_else(|| l.strip_prefix("sources：")) {
                e.sources = v.split([',', '，', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
            }
        }
        out.push(e);
    }
    out
}

/// 日历用的主题列表：去掉机器块和元标题；「更新 —」并进同名主题记 ↻ 次数
pub fn topics(p: &Parsed) -> Vec<Topic> {
    let mut out: Vec<Topic> = Vec::new();
    for s in &p.sections {
        match s.kind.as_str() {
            "topic" => {
                if !out.iter().any(|t| base_topic(&t.title) == base_topic(&s.topic)) {
                    out.push(Topic { title: s.topic.clone(), is_update: false, updates: 0, anchor: s.anchor.clone() });
                }
            }
            "update" => match out.iter_mut().find(|t| base_topic(&t.title) == s.topic) {
                Some(t) => t.updates += 1,
                None => out.push(Topic { title: s.topic.clone(), is_update: true, updates: 1, anchor: s.anchor.clone() }),
            },
            _ => {}
        }
    }
    out
}

// ─── 解析后同步进账本 ───────────────────────────────────────────────────────

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStats {
    pub human_added: usize,
    pub human_edited: usize,
    pub human_removed: usize,
    pub claims_voided: usize,
    pub claims_edited: usize,
    pub claims_restored: usize,
}

impl std::fmt::Display for SyncStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "人工新增 {}、修改 {}、删除 {}；提取作废 {}、改写 {}、恢复 {}",
            self.human_added, self.human_edited, self.human_removed, self.claims_voided, self.claims_edited, self.claims_restored
        )
    }
}

fn machine_lines(conn: &Connection, date: &str) -> HashSet<String> {
    let mut stmt = match conn.prepare("SELECT line_hash FROM daily_machine_line WHERE date = ?1") {
        Ok(s) => s,
        Err(_) => return HashSet::new(),
    };
    stmt.query_map([date], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

pub fn mark_machine(conn: &Connection, date: &str, lines: &[String]) -> Result<(), String> {
    for l in lines {
        conn.execute("INSERT OR IGNORE INTO daily_machine_line (date, line_hash) VALUES (?1, ?2)", params![date, line_hash(l)]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn human_text(bullet: &str) -> String {
    let t = normalize_line(bullet);
    AGENT_TAG.replace(&t, "").replace('\n', " ").trim().to_string()
}

fn new_human_item(date: &str, topic: &str, bullet: &str, spaces: &[String]) -> MemoryItem {
    let t = human_text(bullet);
    let lower = topic.to_lowercase();
    let kind = if lower.contains("偏好") || lower.contains("习惯") || lower.contains("preference") {
        "user"
    } else if lower.contains("坑") || lower.contains("pitfall") {
        "pitfall"
    } else {
        "project"
    };
    MemoryItem {
        owner: "human".into(),
        writer: "human".into(),
        kind: kind.into(),
        title: text::truncate_chars(&t, 60),
        description: text::truncate_chars(&t, 200),
        body: format!("{t}\n\n——每日笔记 {date} ·「{topic}」"),
        occurred_on: date.into(),
        trust: store::TRUST_HUMAN,
        review: Some("confirmed".into()),
        last_confirmed_at: Some(journal::now_ms()),
        day_id: Some(format!("daily:{date}")),
        salience: "medium".into(),
        space_id: spaces.first().cloned(),
        ..Default::default()
    }
}

/// 文件内容（外部改过或智忆刚写过）→ 账本：daily_note 索引、人工 bullet、Verified extraction 对账。
/// `content` 为空 = 文件被删了：只去掉索引，不动记忆（避免误删整天）
pub fn reindex(conn: &Connection, date: &str, content: &str) -> Result<SyncStats, String> {
    let mut st = SyncStats::default();
    if content.trim().is_empty() {
        conn.execute("DELETE FROM daily_note WHERE date = ?1", [date]).map_err(|e| e.to_string())?;
        if let Err(e) = super::notes_index::index_file(conn, &rel_of(date), "") {
            log::warn!("笔记索引 {date} 失败：{e}");
        }
        return Ok(st);
    }
    let parsed = parse(content);
    let machine = machine_lines(conn, date);

    // ── 人工 bullet ──
    let known: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare("SELECT line_hash, topic, memory_id FROM daily_human_line WHERE date = ?1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([date], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let known_hashes: HashSet<&str> = known.iter().map(|(h, _, _)| h.as_str()).collect();
    // 按主题：现在的人工行
    let mut current: Vec<(String, String, String)> = Vec::new(); // (hash, topic, bullet)
    for s in parsed.sections.iter().filter(|s| s.kind == "topic" || s.kind == "update") {
        for b in &s.bullets {
            let h = line_hash(b);
            if machine.contains(&h) || human_text(b).chars().count() < 2 {
                continue;
            }
            current.push((h, s.topic.clone(), b.clone()));
        }
    }
    let current_hashes: HashSet<&str> = current.iter().map(|(h, _, _)| h.as_str()).collect();
    let mut removed: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new(); // topic → [(hash, memory_id)]
    for (h, topic, mid) in &known {
        if !current_hashes.contains(h.as_str()) {
            removed.entry(topic.clone()).or_default().push((h.clone(), mid.clone()));
        }
    }
    let mut added: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new(); // topic → [(hash, bullet)]
    for (h, topic, b) in &current {
        if !known_hashes.contains(h.as_str()) {
            added.entry(topic.clone()).or_default().push((h.clone(), b.clone()));
        }
    }
    let now = journal::now_ms();
    for (topic, news) in &added {
        let olds = removed.remove(topic).unwrap_or_default();
        for (i, (h, b)) in news.iter().enumerate() {
            // 同一主题里删了几行又加了同样多行：当成改写，同一条记忆留版本
            if olds.len() == news.len() {
                let (oh, mid) = &olds[i];
                if let Some(mut m) = store::get(conn, mid)? {
                    let t = human_text(b);
                    m.title = text::truncate_chars(&t, 60);
                    m.description = text::truncate_chars(&t, 200);
                    m.body = format!("{t}\n\n——每日笔记 {date} ·「{topic}」");
                    if m.status != "active" {
                        m.status = "active".into();
                        m.valid_to = None;
                    }
                    store::save(conn, m, "edit", "human", Some(&format!("在每日笔记 {date} 里改写")))?;
                    conn.execute("DELETE FROM daily_human_line WHERE date = ?1 AND line_hash = ?2", params![date, oh]).map_err(|e| e.to_string())?;
                    conn.execute("INSERT OR REPLACE INTO daily_human_line (date, line_hash, topic, memory_id) VALUES (?1, ?2, ?3, ?4)", params![date, h, topic, mid]).map_err(|e| e.to_string())?;
                    st.human_edited += 1;
                    continue;
                }
            } else if i == 0 {
                removed.insert(topic.clone(), olds.clone());
            }
            let m = store::insert(conn, new_human_item(date, topic, b, &parsed.spaces), "human")?;
            conn.execute("INSERT OR REPLACE INTO daily_human_line (date, line_hash, topic, memory_id) VALUES (?1, ?2, ?3, ?4)", params![date, h, topic, m.memory_id]).map_err(|e| e.to_string())?;
            st.human_added += 1;
        }
    }
    for (_, olds) in removed {
        for (h, mid) in olds {
            if let Some(mut m) = store::get(conn, &mid)? {
                if m.status == "active" {
                    m.status = "invalid".into();
                    m.valid_to = Some(now);
                    store::save(conn, m, "remove", "human", Some(&format!("已从每日笔记 {date} 删除")))?;
                    st.human_removed += 1;
                }
            }
            conn.execute("DELETE FROM daily_human_line WHERE date = ?1 AND line_hash = ?2", params![date, h]).map_err(|e| e.to_string())?;
        }
    }

    // ── Verified extraction ──
    let prev: HashMap<String, String> = {
        let mut stmt = conn.prepare("SELECT memory_id, text FROM daily_claim WHERE date = ?1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([date], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut now_claims: HashMap<String, String> = HashMap::new();
    for e in parsed.sections.iter().flat_map(|s| s.extractions.iter()) {
        if let Some(c) = e.claim.as_ref().filter(|c| c.starts_with("m_")) {
            now_claims.insert(c.clone(), e.text.clone());
        }
    }
    for (mid, old_text) in &prev {
        let Some(mut m) = store::get(conn, mid)? else { continue };
        match now_claims.get(mid) {
            None => {
                if m.status == "active" {
                    m.status = "rejected".into();
                    m.valid_to = Some(now);
                    m.review = Some("confirmed".into());
                    store::save(conn, m, "void", "human", Some(&format!("已从每日笔记 {date} 删除这条 Verified extraction")))?;
                    st.claims_voided += 1;
                }
            }
            Some(t) if t != old_text => {
                m.title = text::truncate_chars(t, 120);
                m.trust = m.trust.max(0.95);
                m.review = Some("confirmed".into());
                m.last_confirmed_at = Some(now);
                if m.status == "rejected" {
                    m.status = "active".into();
                    m.valid_to = None;
                }
                store::save(conn, m, "edit", "human", Some(&format!("在每日笔记 {date} 里改写了 Verified extraction")))?;
                st.claims_edited += 1;
            }
            Some(_) => {}
        }
    }
    // 删掉又加回来（撤销）：恢复
    for mid in now_claims.keys().filter(|k| !prev.contains_key(*k)) {
        if let Some(mut m) = store::get(conn, mid)? {
            let voided_here = m.status == "rejected" && store::versions(conn, mid)?.first().is_some_and(|v| v["op"] == "void");
            if voided_here {
                m.status = "active".into();
                m.valid_to = None;
                store::save(conn, m, "restore", "human", Some(&format!("Verified extraction 已加回每日笔记 {date}")))?;
                st.claims_restored += 1;
            }
        }
    }
    conn.execute("DELETE FROM daily_claim WHERE date = ?1", [date]).map_err(|e| e.to_string())?;
    for (mid, t) in &now_claims {
        conn.execute("INSERT OR REPLACE INTO daily_claim (date, memory_id, text) VALUES (?1, ?2, ?3)", params![date, mid, t]).map_err(|e| e.to_string())?;
    }

    // ── 索引 ──
    let has_human: i64 = conn.query_row("SELECT COUNT(*) FROM daily_human_line WHERE date = ?1", [date], |r| r.get(0)).unwrap_or(0);
    let extractions = parsed.sections.iter().filter(|s| s.kind == "extraction").count();
    conn.execute(
        "INSERT INTO daily_note (date, file_path, file_hash, topics_json, has_human_entry, extraction_count, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(date) DO UPDATE SET file_path = excluded.file_path, file_hash = excluded.file_hash, topics_json = excluded.topics_json,
             has_human_entry = excluded.has_human_entry, extraction_count = excluded.extraction_count, updated_at = excluded.updated_at",
        params![date, vault::abs(&rel_of(date)).to_string_lossy(), vault::hash(content), serde_json::to_string(&topics(&parsed)).unwrap_or_default(), (has_human > 0) as i64, extractions as i64, now],
    )
    .map_err(|e| e.to_string())?;
    if st.human_added + st.human_edited + st.claims_edited + st.claims_restored > 0 {
        std::thread::spawn(super::recall::embed_pending);
    }
    // 人工行的记忆已对齐，再建笔记索引（已成记忆的人工行不重复进索引）
    if let Err(e) = super::notes_index::index_file(conn, &rel_of(date), content) {
        log::warn!("笔记索引 {date} 失败：{e}");
    }
    Ok(st)
}

// ─── 机器追加 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TopicBlock {
    pub title: String,
    pub is_update: bool,
    pub bullets: Vec<String>,
    /// supersede 的旧记忆 ID 或旧结论说明
    pub supersedes: Vec<String>,
    /// 连带更新的目标文件（`USER.md`、`MEMORY.md` …）
    pub updated_files: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExtractionEntry {
    pub kind: String,
    pub salience: String,
    pub title: String,
    pub claim: String,
    pub quote: Option<String>,
    pub sources: Vec<String>,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 只在文件末尾追加主题段和 Verified extraction 块（Append-Only）
pub fn append(conn: &Connection, date: &str, blocks: &[TopicBlock], extraction: Option<(&str, &[ExtractionEntry])>, spaces: &[String], by: &str) -> Result<SyncStats, String> {
    let date = store::normalize_date(date)?;
    let rel = rel_of(&date);
    let mut content = vault::read(&rel).unwrap_or_default();
    if content.trim().is_empty() {
        let sp = spaces.iter().map(|s| format!("\"{}\"", s.replace('"', ""))).collect::<Vec<_>>().join(", ");
        content = format!("---\ndate: {date}\nspaces: [{sp}]\n---\n");
    }
    if !content.ends_with('\n') {
        content.push('\n');
    }
    let mut lines: Vec<String> = Vec::new();
    let mut add = String::new();
    for b in blocks.iter().filter(|b| !b.title.trim().is_empty() && (!b.bullets.is_empty() || !b.supersedes.is_empty())) {
        let title = one_line(&b.title);
        add.push_str(&if b.is_update { format!("\n## 更新 — {title}\n\n") } else { format!("\n## {title}\n\n") });
        for x in &b.bullets {
            let l = format!("- {}", one_line(x).trim_start_matches("- "));
            add.push_str(&l);
            add.push('\n');
            lines.push(l);
        }
        if !b.supersedes.is_empty() {
            let l = format!("- 此信息 supersede {}。", b.supersedes.iter().map(|s| one_line(s)).collect::<Vec<_>>().join("、"));
            add.push_str(&l);
            add.push('\n');
            lines.push(l);
        }
        if !b.updated_files.is_empty() {
            let l = format!("- 已据此更新：{}。", b.updated_files.iter().map(|f| format!("`{}`", one_line(f))).collect::<Vec<_>>().join("、"));
            add.push_str(&l);
            add.push('\n');
            lines.push(l);
        }
    }
    if let Some((run, entries)) = extraction.filter(|(_, e)| !e.is_empty()) {
        let hm = chrono::Local::now().format("%H:%M");
        add.push_str(&format!("\n## Verified extraction - {hm} (run {run})\n\n"));
        for e in entries {
            add.push_str(&format!("- [{}|{}] {}\n", e.kind, e.salience, one_line(&e.title)));
            add.push_str(&format!("  - claim: {}\n", e.claim));
            if let Some(q) = e.quote.as_ref().filter(|q| !q.trim().is_empty()) {
                add.push_str(&format!("  - quote: \"{}\"\n", text::truncate_chars(&one_line(q), 160).replace('"', "'")));
            }
            if !e.sources.is_empty() {
                add.push_str(&format!("  - sources: {}\n", e.sources.join(", ")));
            }
        }
    }
    if add.is_empty() {
        return Ok(SyncStats::default());
    }
    mark_machine(conn, &date, &lines)?;
    content.push_str(&add);
    vault::write(conn, &rel, &content, by)?;
    reindex(conn, &date, &content)
}

/// 人工保存整篇（智忆编辑器）。`base_hash`：打开时的文件哈希，期间被别处改过就拒绝，避免覆盖
pub fn save(conn: &Connection, date: &str, content: &str, base_hash: Option<&str>) -> Result<Value, String> {
    let date = store::normalize_date(date)?;
    let rel = rel_of(&date);
    let cur = vault::read(&rel).unwrap_or_default();
    if let Some(b) = base_hash.filter(|b| !b.is_empty()) {
        if !cur.is_empty() && vault::hash(&cur) != b {
            return Err("这篇笔记在你编辑期间被修改了（可能是后台追加了新内容或在 Obsidian 里改过），请先复制你的修改，刷新后再保存".into());
        }
    }
    vault::write(conn, &rel, content, "human")?;
    let st = reindex(conn, &date, content)?;
    Ok(json!({ "hash": vault::hash(content), "stats": st, "message": st.to_string() }))
}

// ─── 日历与详情 ──────────────────────────────────────────────────────────────

fn day_bounds(date: &str) -> Option<(i64, i64)> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let start = d.and_hms_opt(0, 0, 0)?.and_local_timezone(chrono::Local).earliest()?.timestamp_millis();
    let end = (d + chrono::Days::new(1)).and_hms_opt(0, 0, 0)?.and_local_timezone(chrono::Local).earliest()?.timestamp_millis();
    Some((start, end))
}

/// 大月历：日期 → { 主题、是否有手写、提取块数、各 Agent 会话数、没有笔记时的会话预览、是否已离线整理 }
pub fn calendar(since: &str, until: &str) -> Result<Value, String> {
    let (start, _) = day_bounds(since).ok_or("日期不对")?;
    let (_, end) = day_bounds(until).ok_or("日期不对")?;
    let conn = store::open()?;
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    let blank = || json!({ "topics": [], "hasHuman": false, "extractions": 0, "sessions": 0, "agents": {}, "preview": [], "dreamed": false, "note": false });
    // 会话
    if let Ok(iconn) = index::open() {
        let mut stmt = iconn
            .prepare(
                "SELECT COALESCE(g.ended_at, g.started_at) AS t, g.provider, g.session_id, COALESCE(s.title, s.first_ask, '')
                 FROM segment g LEFT JOIN session s ON s.session_id = g.session_id WHERE t >= ?1 AND t < ?2",
            )
            .map_err(|e| e.to_string())?;
        let mut per: BTreeMap<String, HashMap<String, (String, String, usize)>> = BTreeMap::new();
        for (t, agent, sid, title) in stmt
            .query_map(params![start, end], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let e = per.entry(store::date_of_ms(t)).or_default().entry(sid).or_insert((agent, title, 0));
            e.2 += 1;
        }
        for (date, sessions) in per {
            let e = map.entry(date).or_insert_with(blank);
            e["sessions"] = json!(sessions.len());
            let mut agents: BTreeMap<String, usize> = BTreeMap::new();
            for (agent, _, _) in sessions.values() {
                *agents.entry(agent.clone()).or_default() += 1;
            }
            e["agents"] = json!(agents);
            let mut top: Vec<&(String, String, usize)> = sessions.values().filter(|(_, t, _)| !t.trim().is_empty()).collect();
            top.sort_by(|a, b| b.2.cmp(&a.2));
            e["preview"] = json!(top.iter().take(4).map(|(_, t, _)| text::truncate_chars(&one_line(t), 40)).collect::<Vec<_>>());
        }
    }
    let last_dream: i64 = conn.query_row("SELECT COALESCE(MAX(ended_at), 0) FROM dream_run WHERE status = 'completed'", [], |r| r.get(0)).unwrap_or(0);
    let mut stmt = conn
        .prepare("SELECT date, topics_json, has_human_entry, extraction_count, updated_at FROM daily_note WHERE date >= ?1 AND date <= ?2")
        .map_err(|e| e.to_string())?;
    for (date, topics, human, ext, updated) in stmt
        .query_map(params![since, until], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let e = map.entry(date).or_insert_with(blank);
        e["topics"] = serde_json::from_str(&topics).unwrap_or(json!([]));
        e["hasHuman"] = json!(human > 0);
        e["extractions"] = json!(ext);
        e["dreamed"] = json!(last_dream >= updated);
        e["note"] = json!(true);
    }
    Ok(json!(map))
}

/// 当天详情：笔记原文与解析结果、当天新增 / 更新的记忆、当天各 Agent 的会话
pub fn day(date: &str) -> Result<Value, String> {
    let date = store::normalize_date(date)?;
    let conn = store::open()?;
    let rel = rel_of(&date);
    let content = vault::read(&rel).unwrap_or_default();
    let parsed = parse(&content);
    // 当天写进来或更新过的记忆
    let (start, end) = day_bounds(&date).ok_or("日期不对")?;
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT memory_id FROM memory_version WHERE created_at >= ?1 AND created_at < ?2
                 UNION SELECT memory_id FROM memory_item WHERE day_id = ?3 OR occurred_on = ?4",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![start, end, format!("daily:{date}"), date], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut items = store::get_many(&conn, &ids)?;
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    items.truncate(200);
    let sessions = sessions_of(&date)?;
    let done: i64 = conn.query_row("SELECT COUNT(*) FROM daily_extracted WHERE date = ?1", [&date], |r| r.get(0)).unwrap_or(0);
    let total: i64 = sessions.iter().map(|s| s["segments"].as_i64().unwrap_or(0)).sum();
    Ok(json!({
        "date": date,
        "exists": !content.is_empty(),
        "content": content,
        "hash": if content.is_empty() { String::new() } else { vault::hash(&content) },
        "path": vault::abs(&rel),
        "sections": parsed.sections,
        "topics": topics(&parsed),
        "items": items.iter().map(|m| { let mut v = json!(m); v["source"] = json!(super::recall::source_label(m)); v }).collect::<Vec<_>>(),
        "sessions": sessions,
        "segments": { "total": total, "extracted": done },
    }))
}

/// 当天各 Agent 的会话（按最后活动倒序）
pub fn sessions_of(date: &str) -> Result<Vec<Value>, String> {
    let (start, end) = day_bounds(date).ok_or("日期不对")?;
    let Ok(iconn) = index::open() else { return Ok(Vec::new()) };
    let mut stmt = iconn
        .prepare(
            "SELECT g.session_id, g.provider, COALESCE(s.title, s.first_ask, ''), COALESCE(g.project_dir, s.project_dir), s.session_key,
                    COUNT(*), MIN(COALESCE(g.started_at, g.ended_at)), MAX(COALESCE(g.ended_at, g.started_at)), MIN(g.first_msg_index)
             FROM segment g LEFT JOIN session s ON s.session_id = g.session_id
             WHERE COALESCE(g.ended_at, g.started_at) >= ?1 AND COALESCE(g.ended_at, g.started_at) < ?2
             GROUP BY g.session_id ORDER BY MAX(COALESCE(g.ended_at, g.started_at)) DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![start, end], |r| {
            Ok(json!({
                "sessionId": r.get::<_, String>(0)?, "agent": r.get::<_, String>(1)?, "title": text::truncate_chars(&one_line(&r.get::<_, String>(2)?), 80),
                "projectDir": r.get::<_, Option<String>>(3)?, "sessionKey": r.get::<_, Option<String>>(4)?, "segments": r.get::<_, i64>(5)?,
                "firstAt": r.get::<_, Option<i64>>(6)?, "lastAt": r.get::<_, Option<i64>>(7)?, "firstMessage": r.get::<_, Option<i64>>(8)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// `sources` 里的 `agent:session#seg` → 能打开的会话（详情页「打开原始会话」）
pub fn resolve_source(source: &str) -> Option<Value> {
    let (sid, seg) = match source.split_once('#') {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (source.to_string(), None),
    };
    let iconn = index::open().ok()?;
    let key: Option<String> = iconn.query_row("SELECT session_key FROM session WHERE session_id = ?1", [&sid], |r| r.get(0)).optional().ok().flatten();
    let msg: Option<i64> = seg.as_ref().and_then(|s| iconn.query_row("SELECT first_msg_index FROM segment WHERE segment_id = ?1", [s], |r| r.get(0)).optional().ok().flatten());
    Some(json!({ "sessionId": sid, "sessionKey": key, "messageIndex": msg }))
}

/// 一段时间里的笔记原文（周报、Dreaming 用）
pub fn contents_between(since: &str, until: &str) -> Vec<(String, String)> {
    let Ok(conn) = store::open() else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare("SELECT date FROM daily_note WHERE date >= ?1 AND date <= ?2 ORDER BY date") else { return Vec::new() };
    let dates: Vec<String> = stmt.query_map(params![since, until], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default();
    dates.into_iter().filter_map(|d| vault::read(&rel_of(&d)).map(|c| (d, c))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\ndate: 2026-12-03\nspaces: [\"mnemo\"]\n---\n\n## AI 资讯与 Agent 模型排行榜调研\n\n- 用户关注 Agent 场景下的模型真实表现。\n- 已将偏好同步至 `USER.md`。\n\n## Verified extraction - 15:35 (run ext_7c12)\n\n- [preference|high] 重点关注大模型在多步 Agent 场景下的排名\n  - claim: m_9f82a10b\n  - quote: \"Agent 智能体的排名\"\n  - sources: muse:session_01#msg_4\n\n## 12-03 智忆 Mnemo 超级记忆大脑架构定稿\n\n- [Human] 决定升级为超级大脑。\n\n## 更新 — 每日笔记写入规则（更正此前原地覆盖设想）\n\n- 明确每日笔记采用 Append-Only。\n- 此信息 supersede m_abcdef12。\n\n## 更新 — 智忆 Mnemo 超级记忆大脑架构定稿\n\n- 补充：三层连接器。\n";

    #[test]
    fn parses_muse_format() {
        let p = parse(SAMPLE);
        assert_eq!(p.date.as_deref(), Some("2026-12-03"));
        assert_eq!(p.spaces, vec!["mnemo"]);
        let kinds: Vec<&str> = p.sections.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, vec!["topic", "extraction", "topic", "update", "update"]);
        let ext = &p.sections[1];
        assert_eq!(ext.time.as_deref(), Some("15:35"));
        assert_eq!(ext.run_id.as_deref(), Some("ext_7c12"));
        assert_eq!(ext.extractions[0], Extraction { kind: "preference".into(), salience: "high".into(), text: "重点关注大模型在多步 Agent 场景下的排名".into(), claim: Some("m_9f82a10b".into()), quote: Some("Agent 智能体的排名".into()), sources: vec!["muse:session_01#msg_4".into()] });
        assert_eq!(p.sections[3].supersedes, vec!["m_abcdef12"]);
        let t = topics(&p);
        let titles: Vec<&str> = t.iter().map(|x| x.title.as_str()).collect();
        assert_eq!(titles, vec!["AI 资讯与 Agent 模型排行榜调研", "智忆 Mnemo 超级记忆大脑架构定稿", "每日笔记写入规则"], "去掉机器块、日期前缀，更新段并进同名主题");
        assert_eq!(t[1].updates, 1);
        assert!(t[2].is_update);
    }

    #[test]
    fn human_edits_sync_to_ledger() {
        let conn = store::test_conn();
        let date = "2026-11-30";
        let c1 = "## 主题甲\n\n- [Human] 决定用 Rust 重写解析器\n- 第二条想法\n";
        let st = reindex(&conn, date, c1).unwrap();
        assert_eq!(st.human_added, 2);
        let (rows, _) = store::list(&conn, &store::ListFilter { owners: vec!["human".into()], ..Default::default() }).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|m| m.trust == 1.0 && m.day_id.as_deref() == Some("daily:2026-11-30")));
        // 改一行：同一条记忆留版本
        let c2 = "## 主题甲\n\n- [Human] 决定用 Rust 重写解析器（含增量）\n- 第二条想法\n";
        let st = reindex(&conn, date, c2).unwrap();
        assert_eq!((st.human_added, st.human_edited), (0, 1), "{st:?}");
        // 删一行：作废
        let st = reindex(&conn, date, "## 主题甲\n\n- 第二条想法\n").unwrap();
        assert_eq!(st.human_removed, 1);
        let (active, _) = store::list(&conn, &store::ListFilter { owners: vec!["human".into()], ..Default::default() }).unwrap();
        assert_eq!(active.len(), 1);
        // 机器追加的行不算人工
        mark_machine(&conn, date, &["- [Claude @ mnemo] 机器写的".to_string()]).unwrap();
        let st = reindex(&conn, date, "## 主题甲\n\n- 第二条想法\n\n## 机器段\n\n- [Claude @ mnemo] 机器写的\n").unwrap();
        assert_eq!(st.human_added, 0);
    }

    #[test]
    fn deleting_extraction_voids_memory() {
        let conn = store::test_conn();
        let m = store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "model:x".into(), kind: "project".into(), title: "旧结论".into(), description: "d".into(), trust: 0.6, ..Default::default() }, "t").unwrap();
        let with = format!("## Verified extraction - 10:00 (run ext_1)\n\n- [project|high] 旧结论\n  - claim: {}\n", m.memory_id);
        reindex(&conn, "2026-11-29", &with).unwrap();
        let edited = with.replace("旧结论", "新的人工改写结论");
        let st = reindex(&conn, "2026-11-29", &edited).unwrap();
        assert_eq!(st.claims_edited, 1);
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().title, "新的人工改写结论");
        let st = reindex(&conn, "2026-11-29", "## 别的\n\n- x\n").unwrap();
        assert_eq!(st.claims_voided, 1);
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().status, "rejected");
        let st = reindex(&conn, "2026-11-29", &edited).unwrap();
        assert_eq!(st.claims_restored, 1, "撤销删除后恢复");
    }
}
