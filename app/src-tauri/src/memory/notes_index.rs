//! 笔记索引：每日笔记的记录行、双链 Wiki 的段落，按「文件 + 行号」进全文索引，给 memory_search 的「笔记」一区用，
//! 结果带 `文件#L行号`。
//!
//! - 每日笔记：每条顶层 bullet（连同缩进的子项）一块；普通段落一块；`## 标题` 是这块的主题。
//!   跳过 frontmatter、Verified extraction 块（那些已经是记忆条目）、已记成人工记忆的行（`daily_human_line`）。
//! - Wiki：段落 / 列表项各一块，标题是「页名 › 小节」；跳过 frontmatter 和 `<!-- -->` 标记行。
//!   问题页的问题（frontmatter 的 `question`）也单独成一块，按问题搜页时能命中（08 第六节第 4 小节）；
//!   子文件夹（`wiki/<文件夹>/<页>.md`，只认一层）里的页一样索引。
//! - 文件一变（智忆写入、外部编辑、启动扫描）就整文件重建；`note_source` 记哈希，启动时只补变了的。
//!
//! 这些是流水记录和整理出的知识，不是核实过的结论：检索时单独一区返回，排在记忆之后。

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::{notes, vault};
use crate::retrieval::text;

const MAX_CHUNK: usize = 1200;

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS note_chunk (
             rid INTEGER PRIMARY KEY AUTOINCREMENT,
             rel TEXT NOT NULL,            -- Vault 里的相对路径：daily/2026-12-03.md / spaces/<空间>/wiki/<页>.md
             kind TEXT NOT NULL,           -- daily / wiki
             line INTEGER NOT NULL,        -- 这块第一行的行号（从 1 开始）
             heading TEXT,                 -- 每日笔记的主题 / Wiki 的「页名 › 小节」
             text TEXT NOT NULL,
             date TEXT,                    -- 每日笔记的日期 / Wiki 的更新日期
             space TEXT                    -- 空间（Wiki 所在空间、每日笔记 frontmatter 的 spaces）
         );
         CREATE INDEX IF NOT EXISTS note_chunk_rel ON note_chunk(rel);
         CREATE TABLE IF NOT EXISTS note_source (rel TEXT PRIMARY KEY, hash TEXT NOT NULL);
         CREATE VIRTUAL TABLE IF NOT EXISTS fts_note USING fts5(head_tok, text_tok, tokenize = 'unicode61');",
    )
}

#[derive(Debug, Clone, PartialEq)]
struct Chunk {
    line: usize,
    heading: String,
    text: String,
}

fn strip_frontmatter(lines: &[&str]) -> (usize, Vec<(String, String)>) {
    let mut meta = Vec::new();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return (0, meta);
    }
    for (i, l) in lines.iter().enumerate().skip(1) {
        if l.trim() == "---" {
            return (i + 1, meta);
        }
        if let Some((k, v)) = l.split_once(':') {
            meta.push((k.trim().to_string(), v.trim().trim_matches('"').to_string()));
        }
    }
    (0, Vec::new())
}

fn is_bullet(l: &str) -> bool {
    let t = l.trim_start();
    l.len() == t.len() && (t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") || t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains(". "))
}

/// 通用切块：标题行定小节，空行分段，段内每条顶层列表项单独一块（缩进的子项、续行跟着上一块）
fn chunks(content: &str, page_title: Option<&str>, skip_heading: impl Fn(&str) -> bool, skip_line: impl Fn(&str) -> bool) -> Vec<Chunk> {
    let lines: Vec<&str> = content.lines().collect();
    let (start, _) = strip_frontmatter(&lines);
    let mut out: Vec<Chunk> = Vec::new();
    let mut heading = String::new();
    let mut skipping = false;
    let mut cur: Option<Chunk> = None;
    let flush = |cur: &mut Option<Chunk>, out: &mut Vec<Chunk>| {
        if let Some(c) = cur.take() {
            let t = c.text.trim();
            if t.chars().filter(|ch| !ch.is_whitespace()).count() >= 4 {
                out.push(Chunk { text: text::truncate_chars(t, MAX_CHUNK), ..c });
            }
        }
    };
    for (i, raw) in lines.iter().enumerate().skip(start) {
        let l = raw.trim_end();
        let t = l.trim();
        if t.starts_with("<!--") {
            continue;
        }
        if let Some(h) = t.strip_prefix('#') {
            flush(&mut cur, &mut out);
            let level = 1 + h.chars().take_while(|c| *c == '#').count();
            let h = h.trim_start_matches('#').trim();
            if level == 1 && page_title.is_some() {
                heading.clear();
            } else {
                heading = h.to_string();
            }
            skipping = skip_heading(h);
            continue;
        }
        if skipping {
            continue;
        }
        if t.is_empty() {
            flush(&mut cur, &mut out);
            continue;
        }
        let head = match (page_title, heading.is_empty()) {
            (Some(p), true) => p.to_string(),
            (Some(p), false) => format!("{p} › {heading}"),
            (None, _) => heading.clone(),
        };
        if is_bullet(l) {
            flush(&mut cur, &mut out);
            if skip_line(t) {
                // 跳过这一条和它的子项
                cur = Some(Chunk { line: 0, heading: String::new(), text: String::new() });
                continue;
            }
            cur = Some(Chunk { line: i + 1, heading: head, text: t.to_string() });
        } else {
            match &mut cur {
                Some(c) if c.line == 0 => {} // 被跳过的那条的子项
                Some(c) => {
                    c.text.push('\n');
                    c.text.push_str(t);
                }
                None => cur = Some(Chunk { line: i + 1, heading: head, text: t.to_string() }),
            }
        }
    }
    flush(&mut cur, &mut out);
    out.retain(|c| c.line > 0);
    out
}

fn daily_chunks(conn: &Connection, date: &str, content: &str) -> Vec<Chunk> {
    let human: HashSet<String> = conn
        .prepare("SELECT line_hash FROM daily_human_line WHERE date = ?1")
        .and_then(|mut s| s.query_map([date], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    chunks(content, None, |h| h.to_lowercase().starts_with("verified extraction"), |l| human.contains(&notes::line_hash(l)))
        .into_iter()
        .map(|mut c| {
            // 「## 2026-12-03 — 主题」只留主题
            let h = c.heading.trim();
            let h = h.strip_prefix(date).map(|x| x.trim_start_matches([' ', '—', '-', '–', ':', '：']).trim()).unwrap_or(h);
            c.heading = h.to_string();
            c
        })
        .collect()
}

fn wiki_chunks(content: &str, fallback_title: &str) -> (Vec<Chunk>, Option<String>) {
    let lines: Vec<&str> = content.lines().collect();
    let (_, meta) = strip_frontmatter(&lines);
    let title = meta.iter().find(|(k, _)| k == "title").map(|(_, v)| v.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| fallback_title.to_string());
    let updated = meta.iter().find(|(k, _)| k == "updated_at").map(|(_, v)| v.chars().take(10).collect::<String>()).filter(|d| d.len() == 10);
    let mut out = chunks(content, Some(&title), |_| false, |_| false);
    // 问题单独成一块（行号指向 frontmatter 里的 question 行）
    let in_front = lines.first().is_some_and(|l| l.trim() == "---");
    let front = lines.iter().enumerate().skip(1).take_while(|(_, l)| in_front && l.trim() != "---");
    if let Some((i, q)) = front.into_iter().find_map(|(i, l)| l.trim().strip_prefix("question:").map(|q| (i, q.trim().trim_matches('"').to_string()))) {
        if q.chars().count() >= 2 {
            out.insert(0, Chunk { line: i + 1, heading: format!("{title} › 问题"), text: q });
        }
    }
    (out, updated)
}

fn clear(conn: &Connection, rel: &str) -> Result<(), String> {
    conn.execute("DELETE FROM fts_note WHERE rowid IN (SELECT rid FROM note_chunk WHERE rel = ?1)", [rel]).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM note_chunk WHERE rel = ?1", [rel]).map_err(|e| e.to_string())?;
    Ok(())
}

/// 一个文件变了：整文件重建（`content` 为空 = 删了）。不是每日笔记 / Wiki 的忽略
pub fn index_file(conn: &Connection, rel: &str, content: &str) -> Result<usize, String> {
    let daily = vault::daily_date(rel);
    let wiki_space = super::wiki::parse_rel(rel).map(|(sp, _, slug)| (sp, slug));
    if daily.is_none() && wiki_space.is_none() {
        return Ok(0);
    }
    clear(conn, rel)?;
    if content.trim().is_empty() {
        conn.execute("DELETE FROM note_source WHERE rel = ?1", [rel]).map_err(|e| e.to_string())?;
        return Ok(0);
    }
    let (kind, list, date, space) = if let Some(date) = daily {
        let lines: Vec<&str> = content.lines().collect();
        let (_, meta) = strip_frontmatter(&lines);
        let spaces = meta.iter().find(|(k, _)| k == "spaces").map(|(_, v)| v.trim_matches(['[', ']']).split(',').map(|s| s.trim().trim_matches('"')).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(","));
        ("daily", daily_chunks(conn, &date, content), Some(date), spaces)
    } else {
        let (space, slug) = wiki_space.unwrap();
        let (list, updated) = wiki_chunks(content, &slug);
        ("wiki", list, updated, Some(space))
    };
    for c in &list {
        conn.execute(
            "INSERT INTO note_chunk (rel, kind, line, heading, text, date, space) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![rel, kind, c.line as i64, c.heading, c.text, date, space],
        )
        .map_err(|e| e.to_string())?;
        let rid = conn.last_insert_rowid();
        conn.execute("INSERT INTO fts_note (rowid, head_tok, text_tok) VALUES (?1, ?2, ?3)", params![rid, text::tokenize(&c.heading), text::tokenize(&c.text)]).map_err(|e| e.to_string())?;
    }
    conn.execute("INSERT OR REPLACE INTO note_source (rel, hash) VALUES (?1, ?2)", params![rel, vault::hash(content)]).map_err(|e| e.to_string())?;
    Ok(list.len())
}

/// 全部重建（设置 → 索引 → 笔记 / Wiki「重建」）：清空后按 Vault 里的文件重新切块
pub fn rebuild(conn: &Connection) -> Result<usize, String> {
    conn.execute_batch("DELETE FROM fts_note; DELETE FROM note_chunk; DELETE FROM note_source;").map_err(|e| e.to_string())?;
    backfill(conn)
}

/// 启动 / 扫描 Vault 后补齐：文件变了的重建，文件没了的去掉
pub fn backfill(conn: &Connection) -> Result<usize, String> {
    let root = vault::root();
    let mut files: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root.join("daily")) {
        files.extend(rd.flatten().filter_map(|e| vault::rel_of(&e.path())).filter(|r| r.ends_with(".md")));
    }
    files.extend(super::wiki::all_files());
    let mut n = 0;
    for rel in &files {
        let Some(content) = vault::read(rel) else { continue };
        let known: Option<String> = conn.query_row("SELECT hash FROM note_source WHERE rel = ?1", [rel], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        if known.as_deref() != Some(vault::hash(&content).as_str()) {
            index_file(conn, rel, &content)?;
            n += 1;
        }
    }
    let gone: Vec<String> = {
        let mut stmt = conn.prepare("SELECT rel FROM note_source").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.flatten().filter(|r| !files.contains(r)).collect()
    };
    for rel in gone {
        index_file(conn, &rel, "")?;
        n += 1;
    }
    Ok(n)
}

#[derive(Debug, Clone, Serialize)]
pub struct NoteHit {
    /// `daily/2026-12-03.md#L12`
    pub reference: String,
    pub rel: String,
    pub line: i64,
    pub kind: String,
    pub heading: String,
    pub text: String,
    pub date: Option<String>,
    pub space: Option<String>,
    pub score: f64,
}

pub struct NoteQuery<'a> {
    pub query: &'a str,
    pub since: Option<&'a str>,
    pub until: Option<&'a str>,
    /// 调用方所在空间、项目目录名：同项目的加权
    pub space: Option<&'a str>,
    pub project: Option<&'a str>,
    pub top_k: usize,
}

/// 关键词检索笔记块：BM25（主题 2 : 正文 1）+ 代码符号子串，按名次融合，再乘新旧、同项目、覆盖率
pub fn search(conn: &Connection, q: &NoteQuery) -> Result<Vec<NoteHit>, String> {
    let query = q.query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let settings = crate::settings::load();
    let terms = text::query_tokens(query, true, true);
    let mut ranks: Vec<Vec<i64>> = Vec::new();
    if let Some(m) = text::terms_match(&terms) {
        let mut stmt = conn.prepare("SELECT rowid FROM fts_note WHERE fts_note MATCH ?1 ORDER BY bm25(fts_note, 2.0, 1.0) LIMIT 200").map_err(|e| e.to_string())?;
        ranks.push(stmt.query_map([m], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect());
    }
    let code: Vec<String> = text::trigram_terms(query).into_iter().filter(|t| text::is_code_like(t)).map(|t| t.to_lowercase()).collect();
    if !code.is_empty() {
        let mut stmt = conn.prepare("SELECT rid, lower(text) FROM note_chunk").map_err(|e| e.to_string())?;
        let mut hits: Vec<(i64, usize)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|(id, t)| {
                let n = code.iter().filter(|c| t.contains(c.as_str())).count();
                (n > 0).then_some((id, n))
            })
            .collect();
        hits.sort_by(|a, b| b.1.cmp(&a.1));
        ranks.push(hits.into_iter().take(100).map(|h| h.0).collect());
    }
    let mut fused: Vec<(i64, f64)> = Vec::new();
    for list in &ranks {
        for (i, id) in list.iter().enumerate() {
            let add = 1.0 / (10.0 + i as f64 + 1.0);
            match fused.iter_mut().find(|(x, _)| x == id) {
                Some(e) => e.1 += add,
                None => fused.push((*id, add)),
            }
        }
    }
    let term_set: HashSet<String> = terms.iter().cloned().collect();
    let today = chrono::Local::now().date_naive();
    let half_life = settings.retrieval.half_life_days.max(1.0);
    let boost = settings.retrieval.same_project_boost;
    let mut out = Vec::new();
    for (rid, rrf) in fused {
        let Some((rel, line, kind, heading, body, date, space)) = conn
            .query_row("SELECT rel, line, kind, COALESCE(heading, ''), text, date, space FROM note_chunk WHERE rid = ?1", [rid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?))
            })
            .optional()
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        if q.since.is_some_and(|s| date.as_deref().is_some_and(|d| d < s)) || q.until.is_some_and(|u| date.as_deref().is_some_and(|d| d > u)) {
            continue;
        }
        let all = format!("{heading}\n{body}").to_lowercase();
        let toks = text::token_set(&all);
        let coverage = if term_set.is_empty() { 0.0 } else { term_set.iter().filter(|t| toks.contains(*t) || all.contains(t.as_str())).count() as f64 / term_set.len() as f64 };
        let age = date.as_deref().and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|d| (today - d).num_days().max(0) as f64).unwrap_or(half_life);
        let recency = 0.5 + 0.5 * 0.5f64.powf(age / half_life);
        let same = q.space.is_some_and(|s| space.as_deref().is_some_and(|sp| sp.split(',').any(|x| x == s))) || q.project.is_some_and(|p| !p.is_empty() && body.contains(&format!("@ {p}]")));
        let score = rrf * recency * (if same { boost } else { 1.0 }) * (0.6 + 0.4 * coverage);
        out.push(NoteHit { reference: format!("{rel}#L{line}"), rel, line, kind, heading, text: body, date, space, score });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(q.top_k.max(1));
    Ok(out)
}

/// 某个文件某一行所在的那一段（行号落在两段之间时取前一段）
pub fn passage(conn: &Connection, rel: &str, line: i64) -> Option<NoteHit> {
    conn.query_row(
        "SELECT line, kind, COALESCE(heading, ''), text, date, space FROM note_chunk WHERE rel = ?1 AND line <= ?2 ORDER BY line DESC LIMIT 1",
        params![rel, line],
        |r| {
            let l: i64 = r.get(0)?;
            Ok(NoteHit { reference: format!("{rel}#L{l}"), rel: rel.to_string(), line: l, kind: r.get(1)?, heading: r.get(2)?, text: r.get(3)?, date: r.get(4)?, space: r.get(5)?, score: 0.0 })
        },
    )
    .optional()
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_daily_bullets_and_skips_extraction() {
        let conn = Connection::open_in_memory().unwrap();
        crate::memory::store::ensure_schema(&conn).unwrap();
        let note = "---\ndate: 2026-12-03\nspaces: [\"acme-shop\"]\n---\n\n## 2026-12-03 — 订单退款状态设计\n\n- [Claude Code @ acme-shop] orders.status 新增 refunded\n  - 只允许 done → refunded\n- [Claude Code @ acme-shop] schema.sql 的 CHECK 同步\n\n## Verified extraction - 21:11 (run ext_1)\n\n- [project|high] 购物车上限是 100 件\n  - claim: m_1\n\n## 其他\n\n一段普通的说明文字，不是列表。\n";
        let c = daily_chunks(&conn, "2026-12-03", note);
        assert_eq!(c.len(), 3, "{c:?}");
        assert_eq!(c[0].heading, "订单退款状态设计");
        assert_eq!(c[0].line, 8);
        assert!(c[0].text.contains("只允许 done → refunded"));
        assert_eq!(c[2].text, "一段普通的说明文字，不是列表。");
        assert!(!c.iter().any(|x| x.text.contains("claim:") || x.text.contains("购物车上限")));
    }

    #[test]
    fn rebuild_clears_stale_chunks() {
        let conn = Connection::open_in_memory().unwrap();
        crate::memory::store::ensure_schema(&conn).unwrap();
        // 文件已不在 Vault 里的旧块：重建后应该没了
        index_file(&conn, "daily/1999-01-01.md", "- 很久以前的一条记录\n").unwrap();
        rebuild(&conn).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM note_chunk WHERE rel = 'daily/1999-01-01.md'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn chunks_wiki_by_section() {
        let page = "---\ntitle: \"订单状态机\"\nupdated_at: 2026-12-03T22:33:38+08:00\n---\n\n# 订单状态机\n\n## 状态\n\npending → paid → shipped → done。\n\n<!-- mnemo:dream:start -->\n## 退款（refunded）\n\n唯一合法流转是 done → refunded [来源: m_33]。\n";
        let (c, updated) = wiki_chunks(page, "slug");
        assert_eq!(updated.as_deref(), Some("2026-12-03"));
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].heading, "订单状态机 › 状态");
        assert_eq!(c[1].heading, "订单状态机 › 退款（refunded）");
        assert_eq!(c[1].line, 15);
    }

    #[test]
    fn indexes_and_searches_with_line_refs() {
        let conn = Connection::open_in_memory().unwrap();
        crate::memory::store::ensure_schema(&conn).unwrap();
        let note = "## 订单退款状态设计\n\n- [Claude Code @ acme-shop] orders.status 新增 refunded，仅允许 done → refunded\n- [CLI @ other] 登录重试改用指数退避\n";
        assert_eq!(index_file(&conn, "daily/2026-12-03.md", note).unwrap(), 2);
        assert_eq!(index_file(&conn, "spaces/acme-shop/wiki/订单状态机.md", "# 订单状态机\n\n退款只能 done → refunded。\n").unwrap(), 1);
        assert_eq!(index_file(&conn, "identity/USER.md", "随便").unwrap(), 0);
        let hits = search(&conn, &NoteQuery { query: "退款 refunded", since: None, until: None, space: None, project: Some("acme-shop"), top_k: 5 }).unwrap();
        // 第二条只靠主题标题里的「退款」命中，排在两处正文都命中的后面
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].reference, "daily/2026-12-03.md#L3");
        assert_eq!(hits[2].reference, "daily/2026-12-03.md#L4");
        assert!(hits.iter().any(|h| h.kind == "wiki" && h.heading == "订单状态机"));
        // 重建：改了文件只留新内容；删了就清空
        index_file(&conn, "daily/2026-12-03.md", "## x\n\n- 只剩这一条了\n").unwrap();
        assert!(search(&conn, &NoteQuery { query: "refunded", since: None, until: None, space: None, project: None, top_k: 5 }).unwrap().iter().all(|h| h.kind == "wiki"));
        index_file(&conn, "spaces/acme-shop/wiki/订单状态机.md", "").unwrap();
        assert!(search(&conn, &NoteQuery { query: "refunded", since: None, until: None, space: None, project: None, top_k: 5 }).unwrap().is_empty());
    }
}
