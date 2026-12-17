//! 双链 Wiki（Layer 2；08 起是「问题页」）：`vault/spaces/<space>/wiki/[<文件夹>/]<slug>.md`。
//!
//! - 本体是 Markdown，带 YAML 头（title / question / folder / space / updated_at / refreshed_at / dream_run_id / sources / tags），
//!   页内用 `[[页面标题]]` 互链（只导航，不算依据），直接用 Obsidian 打开即可看图谱；
//! - 08 第六节：一页 = 一个问题 + 它的答案。有 `question` 的叫问题页；文件夹只是归类（只认一层），slug 在空间内唯一，
//!   `page_id` 仍按「空间 + slug」算，所以在文件夹之间挪页（包括在 Obsidian 里拖）链接和 ID 都不断；
//! - 增量刷新：`refreshed_at` 之后新增 / 改动、被这页引用过或和问题 BM25 命中且实体重合的记忆是「变化集合」，
//!   为空不调模型；按小节改（`edit_section` / `add_section` / `remove_claim`），没变的小节一个字不动；
//! - `wiki_page` / `wiki_link` 是索引：解析标题、问题、摘要、链接、证据；`wiki_page_version` 每页留最近 20 版；
//! - 人在外部改过的页标 `human_edited`：之后 Dreaming 只改 `<!-- mnemo:dream:start/end -->` 块，块外的改动生成提议。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use super::store::MemoryItem;
use super::{entity, space, store, vault};
use crate::retrieval::{journal, text};

pub const DREAM_START: &str = "<!-- mnemo:dream:start -->";
pub const DREAM_END: &str = "<!-- mnemo:dream:end -->";

/// 种子问题页（08 第六节第 2 小节）：(标题, 问题, 文件夹, 只给有项目目录的空间)。
/// 不做「进行中的事」：那就是 12-04 去掉的接力板
pub const SEEDS: [(&str, &str, &str, bool); 5] = [
    ("架构与模块", "这个项目由哪些模块组成？各自负责什么、怎么协作？", "架构", true),
    ("约定与规范", "在这个项目里写代码要遵守哪些约定和规范？", "约定", true),
    ("决策记录", "这个项目做过哪些关键决定？为什么这么定？", "决策", true),
    ("踩坑与排障", "这个项目踩过哪些坑？遇到问题怎么排查？", "排障", true),
    ("近期决定与变化", "最近有哪些决定和变化？", "决策", false),
];
/// 默认文件夹
pub const DEFAULT_FOLDERS: [&str; 4] = ["架构", "约定", "决策", "排障"];
/// 种子页的门槛：空间第一次有这么多条有效记忆时建
pub const SEED_MIN_MEMORIES: usize = 10;
/// Dreaming 新建问题页的门槛：某主题累计这么多条观察
pub const NEW_PAGE_MIN_OBSERVATIONS: usize = 3;
/// 变化集合超过这么多条就整页重写
pub const CHANGE_MAX: usize = 200;
/// 每页保留的历史版本数
pub const KEEP_VERSIONS: i64 = 20;
/// 会话开始注入的页面目录最多几行
pub const ROSTER_MAX: usize = 12;

static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]\|\n]{1,120})(?:\|[^\]\n]*)?\]\]").unwrap());
/// 记忆 ID 固定是 `m_` + 10 位十六进制；前后要有词边界（`item_count` 里的 `m_count` 不算）
static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bm_[0-9a-f]{10}\b").unwrap());
static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)(^|\n)\s*(```|~~~).*?(\n\s*(```|~~~)[^\n]*|$)").unwrap());
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`\n]*`").unwrap());

/// 正文去掉代码块和行内代码（引用、断链检查都不看代码里的内容）
pub fn strip_code(body: &str) -> String {
    let no_fence = FENCE.replace_all(body, "$1");
    INLINE_CODE.replace_all(&no_fence, "").into_owned()
}

/// 正文里引用的记忆 ID（去重，按出现顺序；跳过代码块）
pub fn memory_ids_in(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in SOURCE.find_iter(&strip_code(body)) {
        if !out.iter().any(|x| x == m.as_str()) {
            out.push(m.as_str().to_string());
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub page_id: String,
    pub space_id: String,
    pub slug: String,
    pub title: String,
    pub summary: Option<String>,
    pub file_path: String,
    pub sources: Vec<String>,
    pub tags: Vec<String>,
    pub human_edited: bool,
    pub last_dream_id: Option<String>,
    pub updated_at: i64,
    /// 这页回答的问题（有的叫问题页）
    pub question: Option<String>,
    /// 所在文件夹（只是归类）
    pub folder: Option<String>,
    /// Dreaming 最近一次把变化并进这页的时间
    pub refreshed_at: Option<i64>,
}

/// 根目录下的页（旧页、没指定文件夹的）
pub fn rel_of(space_id: &str, slug: &str) -> String {
    format!("spaces/{space_id}/wiki/{slug}.md")
}

/// 指定文件夹的页
pub fn rel_in(space_id: &str, folder: Option<&str>, slug: &str) -> String {
    match folder.and_then(folder_name) {
        Some(f) => format!("spaces/{space_id}/wiki/{f}/{slug}.md"),
        None => rel_of(space_id, slug),
    }
}

/// 文件夹名：和文件名同样的规则，只认一层
pub fn folder_name(raw: &str) -> Option<String> {
    let f = slug_of(raw.trim().trim_matches('/'));
    (f != "untitled" && !f.starts_with('.')).then_some(f)
}

/// `spaces/<空间>/wiki/<slug>.md` 或 `spaces/<空间>/wiki/<文件夹>/<slug>.md` → (空间, 文件夹, slug)。更深的不认
pub fn parse_rel(rel: &str) -> Option<(String, Option<String>, String)> {
    let p: Vec<&str> = rel.split('/').collect();
    if p.len() < 4 || p[0] != "spaces" || p[2] != "wiki" || p[1].is_empty() {
        return None;
    }
    let file = p.last()?.strip_suffix(".md")?;
    if file.is_empty() || file.starts_with('.') {
        return None;
    }
    match p.len() {
        4 => Some((p[1].to_string(), None, file.to_string())),
        5 if !p[3].is_empty() && !p[3].starts_with('.') => Some((p[1].to_string(), Some(p[3].to_string()), file.to_string())),
        _ => None,
    }
}

/// 一个空间的全部页面文件（相对路径，两层：根目录和一层文件夹），按创建时间从早到晚
pub fn space_files(space_id: &str) -> Vec<String> {
    let dir = vault::root().join("spaces").join(space_id).join("wiki");
    let mut out: Vec<(std::time::SystemTime, String)> = Vec::new();
    let mut add = |p: &std::path::Path| {
        if p.extension().is_some_and(|e| e == "md") {
            if let Some(rel) = vault::rel_of(p).filter(|r| parse_rel(r).is_some()) {
                let t = std::fs::metadata(p).ok().and_then(|m| m.created().or_else(|_| m.modified()).ok()).unwrap_or(std::time::UNIX_EPOCH);
                out.push((t, rel));
            }
        }
    };
    let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if let Ok(sub) = std::fs::read_dir(&p) {
                for f in sub.flatten().filter(|f| f.path().is_file()) {
                    add(&f.path());
                }
            }
        } else {
            add(&p);
        }
    }
    out.sort();
    out.into_iter().map(|(_, r)| r).collect()
}

fn all_space_dirs() -> Vec<String> {
    std::fs::read_dir(vault::root().join("spaces"))
        .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// 全部空间的页面文件
pub fn all_files() -> Vec<String> {
    all_space_dirs().iter().flat_map(|sp| space_files(sp)).collect()
}

fn page_id(space_id: &str, slug: &str) -> String {
    format!("w_{}", text::sha16(&format!("{space_id}/{slug}")).chars().take(12).collect::<String>())
}

/// 文件名：标题去掉文件系统不允许的字符（中文保留，Obsidian 按文件名链接）
pub fn slug_of(title: &str) -> String {
    let s: String = title.trim().chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']') { '-' } else { c }).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "untitled".into()
    } else {
        s.chars().take(80).collect()
    }
}

struct Doc {
    title: Option<String>,
    question: Option<String>,
    folder: Option<String>,
    space: Option<String>,
    updated_at_raw: Option<String>,
    refreshed_at: Option<i64>,
    sources: Vec<String>,
    tags: Vec<String>,
    dream: Option<String>,
    body: String,
}

/// 去掉 YAML frontmatter 里随每次运行变动的非核心元数据行（updated_at / refreshed_at / dream_run_id）
pub fn strip_volatile_frontmatter(content: &str) -> String {
    let Some(rest) = content.strip_prefix("---\n") else {
        return content.to_string();
    };
    let Some(end) = rest.find("\n---") else {
        return content.to_string();
    };
    let fm = &rest[..end];
    let tail = &rest[end..];
    let kept: Vec<&str> = fm
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.starts_with("updated_at:") && !t.starts_with("refreshed_at:") && !t.starts_with("dream_run_id:")
        })
        .collect();
    format!("---\n{}{tail}", kept.join("\n"))
}

/// 判断两次页面内容之间是否存在核心内容改动（仅 updated_at / refreshed_at / dream_run_id / 无正文变化的 sources 变更不算）
pub fn has_substantive_change(before: &str, after: &str) -> bool {
    let a = split(before);
    let b = split(after);
    tidy(&a.body) != tidy(&b.body) || a.title != b.title || a.question != b.question || a.tags != b.tags
}

/// 页面全文里 frontmatter 的 question
pub fn question_in(content: &str) -> Option<String> {
    split(content).question
}

fn split(content: &str) -> Doc {
    let mut doc = Doc { title: None, question: None, folder: None, space: None, updated_at_raw: None, refreshed_at: None, sources: Vec::new(), tags: Vec::new(), dream: None, body: content.to_string() };
    if let Some(rest) = content.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let fm = &rest[..end];
            doc.body = rest[end + 4..].trim_start_matches('\n').to_string();
            doc.updated_at_raw = fm.lines().find_map(|l| l.trim().strip_prefix("updated_at:").map(|v| v.trim().to_string())).filter(|v| !v.is_empty());
            if let Ok(v) = serde_yaml::from_str::<serde_yaml::Value>(fm) {
                let list = |k: &str| v.get(k).and_then(|x| x.as_sequence()).map(|a| a.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
                doc.title = s("title");
                doc.question = s("question");
                doc.folder = s("folder");
                doc.space = s("space");
                doc.refreshed_at = s("refreshed_at").and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map(|d| d.timestamp_millis());
                doc.sources = list("sources");
                doc.tags = list("tags");
                doc.dream = s("dream_run_id");
            }
        }
    }
    doc
}

fn summary_of(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("<!--"))
        .map(|l| text::truncate_chars(l.trim_start_matches(['-', '*', ' ']), 160))
}

/// 一个文件 → 索引（`human`：外部改的，内容变了就标人工修订；只是挪了位置、内容没变的不算）。
/// 同一空间里 slug 唯一：别的文件夹里已经有同名的页（文件还在）时以先建的为准，这个不索引，Wiki 检查报「slug 重复」
pub fn reindex_file(conn: &Connection, rel: &str, content: &str, human: bool) -> Result<Page, String> {
    let (space_id, folder, slug) = parse_rel(rel).ok_or_else(|| format!("不是 Wiki 页：{rel}"))?;
    let doc = split(content);
    let title = doc.title.clone().or_else(|| doc.body.lines().find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))).unwrap_or_else(|| slug.clone());
    let mut sources = doc.sources.clone();
    for m in memory_ids_in(&doc.body) {
        if !sources.contains(&m) {
            sources.push(m);
        }
    }
    let id = page_id(&space_id, &slug);
    let prev: Option<(bool, Option<String>, i64, String, Option<i64>)> = conn
        .query_row("SELECT human_edited, file_hash, updated_at, file_path, refreshed_at FROM wiki_page WHERE page_id = ?1", [&id], |r| {
            Ok((r.get::<_, i64>(0)? != 0, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((_, _, _, path, _)) = &prev {
        if path != rel && vault::abs(path).exists() {
            return Err(format!("slug 重复：{rel} 和 {path} 同名，以先建的为准"));
        }
    }
    let prev_human = prev.as_ref().is_some_and(|p| p.0);
    // updated_at 是「页面内容跟上证据」的时间：内容没变（重扫、启动重建、挪文件夹）时沿用原来的；
    // 内容改了就刷新——人工改正文本身就是一次确认
    let new_hash = vault::hash(content);
    let same = prev.as_ref().is_some_and(|p| p.1.as_deref() == Some(new_hash.as_str()));
    let now = match &prev {
        Some((_, _, t, _, _)) if same => *t,
        _ => journal::now_ms(),
    };
    let refreshed = match (doc.refreshed_at, prev.as_ref().and_then(|p| p.4)) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let human_now = human && !same;
    conn.execute(
        "INSERT INTO wiki_page (page_id, space_id, slug, title, summary, file_path, file_hash, sources_json, human_edited, last_dream_id, updated_at, question, folder, refreshed_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
         ON CONFLICT(page_id) DO UPDATE SET title=excluded.title, summary=excluded.summary, file_path=excluded.file_path, file_hash=excluded.file_hash,
             sources_json=excluded.sources_json, human_edited=excluded.human_edited, last_dream_id=COALESCE(excluded.last_dream_id, wiki_page.last_dream_id),
             updated_at=excluded.updated_at, question=excluded.question, folder=excluded.folder, refreshed_at=excluded.refreshed_at",
        params![id, space_id, slug, title, summary_of(&doc.body), rel, new_hash, serde_json::to_string(&sources).ok(), (human_now || prev_human) as i64, doc.dream, now, doc.question, folder, refreshed],
    )
    .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM wiki_link WHERE from_page_id = ?1", [&id]).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    // 代码块里的 [[...]] 不是链接
    for c in LINK.captures_iter(&strip_code(&doc.body)) {
        let to = c[1].trim().to_string();
        if seen.insert(to.to_lowercase()) {
            conn.execute("INSERT OR IGNORE INTO wiki_link (from_page_id, to_title, to_page_id) VALUES (?1, ?2, NULL)", params![id, to]).map_err(|e| e.to_string())?;
        }
    }
    resolve_links(conn)?;
    if let Err(e) = super::notes_index::index_file(conn, rel, content) {
        log::warn!("笔记索引 {rel} 失败：{e}");
    }
    get(conn, &id)?.ok_or_else(|| "索引失败".into())
}

/// 链接目标解析到页面：先找同空间同标题 / 文件名，再找任意空间
fn resolve_links(conn: &Connection) -> Result<(), String> {
    let pages: Vec<(String, String, String, String)> = {
        let mut stmt = conn.prepare("SELECT page_id, space_id, lower(title), lower(slug) FROM wiki_page").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let space_of: HashMap<&str, &str> = pages.iter().map(|(id, sp, _, _)| (id.as_str(), sp.as_str())).collect();
    let links: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT from_page_id, to_title FROM wiki_link").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for (from, to) in links {
        let key = to.to_lowercase();
        let sp = space_of.get(from.as_str()).copied().unwrap_or_default();
        let hit = pages.iter().find(|(_, s, t, g)| s == sp && (*t == key || *g == key)).or_else(|| pages.iter().find(|(_, _, t, g)| *t == key || *g == key)).map(|p| p.0.clone());
        conn.execute("UPDATE wiki_link SET to_page_id = ?3 WHERE from_page_id = ?1 AND to_title = ?2", params![from, to, hit]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 文件没了：去掉索引。同空间别的文件夹里还有同名的页（之前因为 slug 重复没索引，或者是挪过去的）就接着索引它
pub fn forget_file(conn: &Connection, rel: &str) -> Result<(), String> {
    let _ = super::notes_index::index_file(conn, rel, "");
    let rows: Vec<(String, bool)> = {
        let mut stmt = conn.prepare("SELECT page_id, human_edited FROM wiki_page WHERE file_path = ?1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([rel], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let was_human = rows.iter().any(|r| r.1);
    for (id, _) in &rows {
        conn.execute("DELETE FROM wiki_page WHERE page_id = ?1", [id]).map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM wiki_link WHERE from_page_id = ?1", [id]).map_err(|e| e.to_string())?;
    }
    if let Some((sp, _, slug)) = parse_rel(rel) {
        if !rows.is_empty() {
            if let Some(other) = space_files(&sp).into_iter().find(|o| o != rel && parse_rel(o).is_some_and(|(_, _, s)| s == slug)) {
                if let Some(c) = vault::read(&other) {
                    if let Ok(p) = reindex_file(conn, &other, &c, false) {
                        // 挪文件夹：人工修订的标记跟着页走
                        if was_human && !p.human_edited {
                            conn.execute("UPDATE wiki_page SET human_edited = 1 WHERE page_id = ?1", [&p.page_id]).map_err(|e| e.to_string())?;
                        }
                    }
                }
            }
        }
    }
    resolve_links(conn)
}

/// 全量重建索引（启动、换目录后）：根目录和一层文件夹都扫；文件没了的去掉。slug 重复的以先建的为准，后一个跳过
pub fn reindex_all(conn: &Connection) -> Result<usize, String> {
    let mut n = 0;
    let mut alive = HashSet::new();
    for rel in all_files() {
        let Some(content) = vault::read(&rel) else { continue };
        let known = conn.query_row("SELECT file_hash FROM wiki_page WHERE file_path = ?1", [&rel], |r| r.get::<_, String>(0)).optional().ok().flatten();
        if known.as_deref() != Some(vault::hash(&content).as_str()) {
            let external = vault::known_hash(conn, &rel).is_none_or(|(h, _)| h != vault::hash(&content));
            match reindex_file(conn, &rel, &content, external && known.is_some()) {
                Ok(_) => n += 1,
                Err(e) => {
                    log::info!("Wiki 索引跳过 {rel}：{e}");
                    continue;
                }
            }
        }
        alive.insert(rel);
    }
    let rows: Vec<String> = {
        let mut stmt = conn.prepare("SELECT file_path FROM wiki_page").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for rel in rows.into_iter().filter(|r| !alive.contains(r)) {
        forget_file(conn, &rel)?;
    }
    Ok(n)
}

fn page_row(r: &rusqlite::Row) -> rusqlite::Result<Page> {
    Ok(Page {
        page_id: r.get(0)?,
        space_id: r.get(1)?,
        slug: r.get(2)?,
        title: r.get(3)?,
        summary: r.get(4)?,
        file_path: r.get(5)?,
        sources: r.get::<_, Option<String>>(6)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        tags: Vec::new(),
        human_edited: r.get::<_, i64>(7)? != 0,
        last_dream_id: r.get(8)?,
        updated_at: r.get(9)?,
        question: r.get(10)?,
        folder: r.get(11)?,
        refreshed_at: r.get(12)?,
    })
}

const PAGE_COLS: &str = "page_id, space_id, slug, title, summary, file_path, sources_json, human_edited, last_dream_id, updated_at, question, folder, refreshed_at";

pub fn get(conn: &Connection, id: &str) -> Result<Option<Page>, String> {
    conn.query_row(&format!("SELECT {PAGE_COLS} FROM wiki_page WHERE page_id = ?1"), [id], page_row).optional().map_err(|e| e.to_string())
}

pub fn get_by_rel(conn: &Connection, rel: &str) -> Result<Option<Page>, String> {
    conn.query_row(&format!("SELECT {PAGE_COLS} FROM wiki_page WHERE file_path = ?1"), [rel], page_row).optional().map_err(|e| e.to_string())
}

pub fn list(conn: &Connection, space_id: Option<&str>) -> Result<Vec<Page>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {PAGE_COLS} FROM wiki_page WHERE (?1 IS NULL OR space_id = ?1) ORDER BY space_id, title COLLATE NOCASE"))
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([space_id], page_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// 页面列表带新鲜度（界面用）：每页「有 N 条新知识还没并入」
pub fn list_with_freshness(conn: &Connection, space_id: Option<&str>) -> Result<Vec<Value>, String> {
    Ok(list(conn, space_id)?
        .into_iter()
        .map(|p| {
            let pending = pending_count(conn, &p);
            let mut v = json!(p);
            v["pending"] = json!(pending);
            v["stale"] = json!(pending > 0);
            v
        })
        .collect())
}

/// 按标题 / 文件名找页：精确优先，其次包含
pub fn find(conn: &Connection, space_id: Option<&str>, topic: &str) -> Result<Option<Page>, String> {
    Ok(match_topic(&list(conn, space_id)?, topic))
}

/// 在给定的页里按主题找：标题 / slug 完全相同的优先，其次标题互相包含
fn match_topic(pages: &[Page], topic: &str) -> Option<Page> {
    let key = topic.trim().to_lowercase();
    pages
        .iter()
        .find(|p| p.title.to_lowercase() == key || p.slug.to_lowercase() == key)
        .or_else(|| pages.iter().find(|p| p.title.to_lowercase().contains(&key) || key.contains(&p.title.to_lowercase())))
        .cloned()
}

pub fn backlinks(conn: &Connection, id: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT p.page_id, p.title, p.space_id FROM wiki_link l JOIN wiki_page p ON p.page_id = l.from_page_id WHERE l.to_page_id = ?1 ORDER BY p.title")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([id], |r| Ok(json!({ "pageId": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "spaceId": r.get::<_, String>(2)? }))).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn outlinks(conn: &Connection, id: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn.prepare("SELECT to_title, to_page_id FROM wiki_link WHERE from_page_id = ?1 ORDER BY to_title").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([id], |r| Ok(json!({ "title": r.get::<_, String>(0)?, "pageId": r.get::<_, Option<String>>(1)? }))).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// 一页的全部内容：正文、反向链接、出链、证据记忆、新鲜度
pub fn read(conn: &Connection, id: &str) -> Result<Value, String> {
    let p = get(conn, id)?.ok_or("没有这个 Wiki 页")?;
    let (content, source) = match vault::read(&p.file_path) {
        Some(local) => super::viking_sync::wiki_content(conn, id, local),
        None => (String::new(), "missing"),
    };
    let doc = split(&content);
    let evidence = store::get_many(conn, &p.sources)?;
    let pending = pending_count(conn, &p);
    Ok(json!({
        "page": Page { tags: doc.tags.clone(), ..p.clone() },
        "contentSource": source,
        "content": content,
        "body": doc.body,
        "hash": vault::hash(&content),
        "path": vault::abs(&p.file_path),
        "issues": check(conn, Some(&p.space_id))?.remove(id).unwrap_or_default(),
        "backlinks": backlinks(conn, id)?,
        "outlinks": outlinks(conn, id)?,
        "evidence": evidence.iter().map(|m| { let mut v = json!(m); v["source"] = json!(super::recall::source_label(m)); v }).collect::<Vec<_>>(),
        "pending": pending,
        "stale": pending > 0,
        "versions": versions(conn, id).len(),
    }))
}

// ─── 变化集合与新鲜度（08 第六节第 3、4 小节） ─────────────────────────────

/// 算「改动」的版本操作：内容变了，或者状态变了（被取代、归档、判错的要从页面上去掉）
const CHANGE_OPS: &str = "'create', 'edit', 'update', 'consolidate', 'native_update', 'rollback', 'observe', 'supersede', 'archive', 'expire', 'fact_mismatch', 'void', 'restore', 'unarchive'";
/// 只算内容的
const CONTENT_OPS: &str = "'edit', 'update', 'consolidate', 'native_update', 'rollback', 'observe'";

/// 页面的「变化集合」：`refreshed_at`（没有就用 `updated_at`）之后新增或改动的观察和事实，满足其一——
/// 被这页引用过（状态变了的也算）；或和问题、标题 BM25 命中，并且和这页的实体重合 ≥ 1。最多取 `limit` 条，观察在前
pub fn change_set(conn: &Connection, p: &Page, limit: usize) -> Vec<MemoryItem> {
    let since = p.refreshed_at.unwrap_or(p.updated_at);
    let mut ids: Vec<String> = Vec::new();
    // 引用过的：任何改动
    if let Ok(mut stmt) = conn.prepare_cached(&format!("SELECT 1 FROM memory_version WHERE memory_id = ?1 AND created_at > ?2 AND op IN ({CHANGE_OPS}) LIMIT 1")) {
        for id in &p.sources {
            if stmt.exists(params![id, since]).unwrap_or(false) {
                ids.push(id.clone());
            }
        }
    }
    // 没引用过的：问题 / 标题的 BM25 命中 + 实体重合
    let q = format!("{} {}", p.question.clone().unwrap_or_default(), p.title);
    if let Some(m) = text::terms_match(&text::query_tokens(&q, true, true)) {
        let sql = format!(
            "SELECT m.memory_id FROM fts_memory f JOIN memory_item m ON m.rowid = f.rowid
             WHERE fts_memory MATCH ?1 AND COALESCE(m.space_id, 'global') = ?2 AND m.status = 'active' AND m.archived_at IS NULL
               AND (m.created_at > ?3 OR EXISTS (SELECT 1 FROM memory_version v WHERE v.memory_id = m.memory_id AND v.created_at > ?3 AND v.op IN ({CONTENT_OPS})))
             ORDER BY bm25(fts_memory) LIMIT 600"
        );
        let hits: Vec<String> = conn
            .prepare(&sql)
            .and_then(|mut s| s.query_map(params![m, p.space_id, since], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        if !hits.is_empty() {
            let page_entities = page_entities(conn, p);
            let sets = entity::sets_of(conn, &hits);
            for id in hits {
                if !ids.contains(&id) && sets.get(&id).is_some_and(|s| s.iter().any(|e| page_entities.contains(e))) {
                    ids.push(id);
                }
            }
        }
    }
    let mut items = store::get_many(conn, &ids).unwrap_or_default();
    items.sort_by(|a, b| (b.layer == "observation").cmp(&(a.layer == "observation")).then(b.updated_at.cmp(&a.updated_at)));
    items.truncate(limit);
    items
}

/// 这页的实体：问题、标题、正文里抽的，加上引用的记忆的实体
fn page_entities(conn: &Connection, p: &Page) -> HashSet<String> {
    let body = vault::read(&p.file_path).map(|c| split(&c).body).unwrap_or_default();
    let mut out: HashSet<String> = entity::of_query(conn, &format!("{} {} {}", p.question.clone().unwrap_or_default(), p.title, body)).into_iter().collect();
    for set in entity::sets_of(conn, &p.sources).into_values() {
        out.extend(set);
    }
    out
}

/// 整批回滚恢复了页面文件：刷新时间以恢复后的文件为准（索引里取较新值的规则这里不适用）
pub fn reset_refreshed(conn: &Connection, rel: &str, content: &str) -> Result<(), String> {
    conn.execute("UPDATE wiki_page SET refreshed_at = ?2 WHERE file_path = ?1", params![rel, split(content).refreshed_at]).map_err(|e| e.to_string())?;
    Ok(())
}

/// 还没并入的条数（列表上亮点、页头「有 N 条新知识还没并入」）
pub fn pending_count(conn: &Connection, p: &Page) -> usize {
    change_set(conn, p, CHANGE_MAX + 1).len()
}

/// 新页（从没被 Dreaming 生成过、也没引用任何记忆）：整页生成
pub fn is_new(p: &Page) -> bool {
    p.refreshed_at.is_none() && p.sources.is_empty()
}

/// Dreaming 处理过这页的变化集合（可能没改字）：记下刷新时间
pub fn mark_refreshed(conn: &Connection, page_id: &str, at: i64) -> Result<(), String> {
    conn.execute("UPDATE wiki_page SET refreshed_at = ?2 WHERE page_id = ?1", params![page_id, at]).map_err(|e| e.to_string())?;
    Ok(())
}

// ─── Wiki 检查（05 第十节，规则，不用模型，不改正文） ───────────────────────

/// 同空间两页标题相似度达到这个值算疑似重复
const DUP_TITLE: f64 = 0.8;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// broken_link / orphan / invalid_evidence / all_evidence_invalid / stale / duplicate / duplicate_slug
    pub kind: &'static str,
    pub detail: String,
    /// 相关的记忆 ID / 页面 ID / 链接标题 / 文件路径
    pub refs: Vec<String>,
}

/// 证据失效的原因（还有效时 None）
fn evidence_problem(m: Option<&MemoryItem>) -> Option<&'static str> {
    let Some(m) = m else { return Some("已删除") };
    if m.archived_at.is_some() {
        return Some("已归档");
    }
    if m.verify_status == "fact_mismatch" {
        return Some("与事实不符");
    }
    match m.status.as_str() {
        "active" => None,
        "superseded" => Some("已被取代"),
        "rejected" => Some("被判错"),
        _ => Some("已失效"),
    }
}

/// 检查一个空间（None = 全部）的 Wiki：page_id → 问题（没问题的页不在里面）
pub fn check(conn: &Connection, space_id: Option<&str>) -> Result<BTreeMap<String, Vec<Issue>>, String> {
    let pages = list(conn, space_id)?;
    let mut out: BTreeMap<String, Vec<Issue>> = BTreeMap::new();
    let links: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn.prepare("SELECT from_page_id, to_title, to_page_id FROM wiki_link").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut per_space: HashMap<&str, usize> = HashMap::new();
    for p in &pages {
        *per_space.entry(p.space_id.as_str()).or_default() += 1;
    }
    // slug 重复：同空间不同文件夹里的同名文件（没索引的那个）
    let mut dup_files: HashMap<String, Vec<String>> = HashMap::new();
    for sp in per_space.keys() {
        for rel in space_files(sp) {
            if let Some((s, _, slug)) = parse_rel(&rel) {
                dup_files.entry(page_id(&s, &slug)).or_default().push(rel);
            }
        }
    }
    let all_ids: Vec<String> = pages.iter().flat_map(|p| p.sources.iter().cloned()).collect::<HashSet<_>>().into_iter().collect();
    let mems: HashMap<String, MemoryItem> = store::get_many(conn, &all_ids)?.into_iter().map(|m| (m.memory_id.clone(), m)).collect();
    let titles: Vec<(String, String, HashSet<String>)> = pages.iter().map(|p| (p.page_id.clone(), p.space_id.clone(), text::token_set(&p.title.to_lowercase()))).collect();
    for p in &pages {
        let mut issues = Vec::new();
        // 断链
        let broken: Vec<String> = links.iter().filter(|(f, _, to)| *f == p.page_id && to.is_none()).map(|(_, t, _)| t.clone()).collect();
        if !broken.is_empty() {
            issues.push(Issue { kind: "broken_link", detail: format!("{} 个链接指向不存在的页：{}", broken.len(), broken.iter().take(5).map(|t| format!("[[{t}]]")).collect::<Vec<_>>().join("、")), refs: broken });
        }
        // 孤立页（同空间只有这一页时不算）：断链、自链不算连着
        let linked = links.iter().any(|(f, _, to)| match to.as_deref() {
            Some(to) if to != f.as_str() => *f == p.page_id || to == p.page_id,
            _ => false,
        });
        if !linked && per_space.get(p.space_id.as_str()).copied().unwrap_or(0) > 1 {
            issues.push(Issue { kind: "orphan", detail: "没有别的页链到它，它也没链到别的页".into(), refs: Vec::new() });
        }
        // 证据失效 / 全失效
        let bad: Vec<(String, &'static str)> = p.sources.iter().filter_map(|id| evidence_problem(mems.get(id)).map(|why| (id.clone(), why))).collect();
        if !bad.is_empty() {
            let all = bad.len() == p.sources.len();
            let list = bad.iter().take(5).map(|(id, why)| format!("{id}（{why}）")).collect::<Vec<_>>().join("、");
            issues.push(Issue {
                kind: if all { "all_evidence_invalid" } else { "invalid_evidence" },
                detail: if all { format!("引用的 {} 条证据全部失效：{list}", bad.len()) } else { format!("{} / {} 条证据失效：{list}", bad.len(), p.sources.len()) },
                refs: bad.into_iter().map(|(id, _)| id).collect(),
            });
        }
        // 页面落后：有还没并入的变化（08 第六节第 4 小节的口径）
        let changes = change_set(conn, p, CHANGE_MAX + 1);
        if !changes.is_empty() {
            let n = if changes.len() > CHANGE_MAX { format!("{CHANGE_MAX}+") } else { changes.len().to_string() };
            issues.push(Issue {
                kind: "stale",
                detail: format!("有 {n} 条新知识还没并入：{}", changes.iter().take(5).map(|m| m.memory_id.clone()).collect::<Vec<_>>().join("、")),
                refs: changes.into_iter().map(|m| m.memory_id).collect(),
            });
        }
        // slug 重复
        let others: Vec<String> = dup_files.get(&p.page_id).into_iter().flatten().filter(|r| **r != p.file_path).cloned().collect();
        if !others.is_empty() {
            issues.push(Issue { kind: "duplicate_slug", detail: format!("别的文件夹里有同名文件，没有索引（以先建的这页为准）：{}", others.join("、")), refs: others });
        }
        // 疑似重复页
        let me = text::token_set(&p.title.to_lowercase());
        let dups: Vec<String> = titles
            .iter()
            .filter(|(id, sp, t)| *id != p.page_id && *sp == p.space_id && !me.is_empty() && text::jaccard(&me, t) >= DUP_TITLE)
            .map(|(id, _, _)| id.clone())
            .collect();
        if !dups.is_empty() {
            let names: Vec<String> = dups.iter().filter_map(|id| pages.iter().find(|x| x.page_id == *id)).map(|x| format!("「{}」", x.title)).collect();
            issues.push(Issue { kind: "duplicate", detail: format!("和 {} 标题很像，可能重复", names.join("、")), refs: dups });
        }
        if !issues.is_empty() {
            out.insert(p.page_id.clone(), issues);
        }
    }
    Ok(out)
}

/// 给 Dreaming wiki 阶段看的问题清单（只列证据失效和页面落后优先修的，其余简要）
pub fn check_text(conn: &Connection, space_id: &str) -> String {
    let Ok(all) = check(conn, Some(space_id)) else { return "（无）".into() };
    if all.is_empty() {
        return "（无）".into();
    }
    let order = |k: &str| match k {
        "all_evidence_invalid" => 0,
        "invalid_evidence" => 1,
        "stale" => 2,
        "broken_link" => 3,
        "duplicate" => 4,
        _ => 5,
    };
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (id, issues) in &all {
        let title = get(conn, id).ok().flatten().map(|p| p.title).unwrap_or_else(|| id.clone());
        for i in issues {
            lines.push((order(i.kind), format!("- 「{title}」{}", i.detail)));
        }
    }
    lines.sort_by_key(|(o, _)| *o);
    lines.into_iter().take(40).map(|(_, l)| l).collect::<Vec<_>>().join("\n")
}

// ─── 写页面 ──────────────────────────────────────────────────────────────────

struct Meta<'a> {
    title: &'a str,
    question: Option<&'a str>,
    folder: Option<&'a str>,
    space_id: &'a str,
    refreshed_at: Option<i64>,
    dream: Option<&'a str>,
    sources: &'a [String],
    tags: &'a [String],
}

fn yaml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "'").replace('\n', " "))
}

fn frontmatter(m: &Meta) -> String {
    frontmatter_with(m, None)
}

fn frontmatter_with(m: &Meta, keep_updated_at: Option<&str>) -> String {
    let time = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).to_rfc3339_opts(chrono::SecondsFormat::Secs, false)).unwrap_or_default();
    let updated = keep_updated_at.map(str::to_string).unwrap_or_else(|| chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    format!(
        "---\ntitle: {}\n{}{}space: {}\nupdated_at: {}\n{}{}sources: [{}]\ntags: [{}]\n---\n",
        yaml_str(m.title),
        m.question.map(|q| format!("question: {}\n", yaml_str(q))).unwrap_or_default(),
        m.folder.map(|f| format!("folder: {}\n", yaml_str(f))).unwrap_or_default(),
        yaml_str(m.space_id),
        updated,
        m.refreshed_at.map(|t| format!("refreshed_at: {}\n", time(t))).unwrap_or_default(),
        m.dream.map(|d| format!("dream_run_id: {}\n", yaml_str(d))).unwrap_or_default(),
        m.sources.iter().map(|s| yaml_str(s)).collect::<Vec<_>>().join(", "),
        m.tags.iter().map(|s| yaml_str(s)).collect::<Vec<_>>().join(", ")
    )
}

/// 新页的 slug：同空间里已经被别的标题占了（比如「a/b」和「a-b」）就加后缀
fn free_slug(conn: &Connection, space_id: &str, title: &str) -> Result<String, String> {
    let base = slug_of(title);
    let taken: HashSet<String> = list(conn, Some(space_id))?.into_iter().map(|p| p.slug.to_lowercase()).chain(space_files(space_id).into_iter().filter_map(|r| parse_rel(&r).map(|x| x.2.to_lowercase()))).collect();
    if !taken.contains(&base.to_lowercase()) {
        return Ok(base);
    }
    (2..100).map(|i| format!("{base}-{i}")).find(|s| !taken.contains(&s.to_lowercase())).ok_or_else(|| "同名页面太多了".to_string())
}

/// 写一页（Dreaming 整页生成或人工新建）。人工修订过的页：只替换第一个 Dreaming 块，人工段落原样保留。
/// 已有的页留在原来的文件夹；`question` / `folder` 不给时沿用原来的。返回 (页面, 相对路径, 写之前的内容)
#[allow(clippy::too_many_arguments)]
pub fn write_page(
    conn: &Connection,
    space_id: &str,
    title: &str,
    body: &str,
    sources: &[String],
    tags: &[String],
    by: &str,
    dream: Option<&str>,
    question: Option<&str>,
    folder: Option<&str>,
) -> Result<(Page, String, Option<String>), String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Wiki 页标题不能为空".into());
    }
    if space::get(conn, space_id)?.is_none() {
        return Err(format!("没有这个空间：{space_id}"));
    }
    let existing = list(conn, Some(space_id))?.into_iter().find(|p| p.title.eq_ignore_ascii_case(title));
    let rel = match &existing {
        Some(p) => p.file_path.clone(),
        None => rel_in(space_id, folder, &free_slug(conn, space_id, title)?),
    };
    if !vault::is_safe_rel(&rel) {
        return Err("页面路径不合法".into());
    }
    let prev = vault::read(&rel);
    let prev_doc = prev.as_deref().map(split);
    let human_edited = existing.as_ref().is_some_and(|p| p.human_edited);
    // 模型常在正文开头再写一遍「# 标题」：页面已经有标题，去掉
    let body = strip_title_h1(body, title);
    // 模型读页后常把旧的 Dreaming 块（连同标记）原样抄回来：去掉，否则会嵌套出重复块
    let body = strip_dream_blocks(body);
    let body = strip_title_h1(&body, title);
    let new_body = match (&prev_doc, human_edited && dream.is_some()) {
        (Some(doc), true) => {
            // 人工段落也可能被整段抄回来：Dreaming 块里不再重复
            let human = doc.body.find(DREAM_START).map_or(doc.body.as_str(), |s| &doc.body[..s]);
            let human = strip_title_h1(human, title);
            let body = if human.len() > 20 { body.replacen(human, "", 1) } else { body.to_string() };
            let block = format!("{DREAM_START}\n{}\n{DREAM_END}", body.trim());
            match (doc.body.find(DREAM_START), doc.body.find(DREAM_END)) {
                (Some(s), Some(e)) if e > s => format!("{}{}{}", &doc.body[..s], block, &doc.body[e + DREAM_END.len()..]),
                _ => format!("{}\n\n{}\n", doc.body.trim_end(), block),
            }
        }
        _ => format!("# {title}\n\n{body}\n"),
    };
    let mut all_sources: Vec<String> = sources.to_vec();
    for m in memory_ids_in(&new_body) {
        if !all_sources.contains(&m) {
            all_sources.push(m);
        }
    }
    let tags: Vec<String> = if tags.is_empty() { prev_doc.as_ref().map(|d| d.tags.clone()).unwrap_or_default() } else { tags.to_vec() };
    let question = question.map(str::trim).filter(|q| !q.is_empty()).map(str::to_string).or_else(|| prev_doc.as_ref().and_then(|d| d.question.clone()));
    let folder_now = parse_rel(&rel).and_then(|x| x.1);
    let refreshed = if dream.is_some() { Some(journal::now_ms()) } else { prev_doc.as_ref().and_then(|d| d.refreshed_at) };
    let meta = Meta { title, question: question.as_deref(), folder: folder_now.as_deref(), space_id, refreshed_at: refreshed, dream, sources: &all_sources, tags: &tags };
    let content = format!("{}\n{}", frontmatter(&meta), new_body.trim_start());
    vault::write(conn, &rel, &content, by)?;
    let page = reindex_file(conn, &rel, &content, by == "human")?;
    if let Some(d) = dream {
        conn.execute("UPDATE wiki_page SET last_dream_id = ?2 WHERE page_id = ?1", params![page.page_id, d]).map_err(|e| e.to_string())?;
    }
    record_version(conn, &page.page_id, prev.as_deref(), &content, by);
    Ok((get(conn, &page.page_id)?.unwrap_or(page), rel, prev))
}

/// 去掉正文里完整的 Dreaming 块和落单的块标记
fn strip_dream_blocks(body: &str) -> String {
    let mut out = body.to_string();
    while let (Some(s), Some(e)) = (out.find(DREAM_START), out.find(DREAM_END)) {
        if e < s {
            break;
        }
        out.replace_range(s..e + DREAM_END.len(), "");
    }
    let out = out.replace(DREAM_START, "").replace(DREAM_END, "");
    // 去块后可能留下多余空行
    let mut lines: Vec<&str> = Vec::new();
    for l in out.trim().lines() {
        if l.trim().is_empty() && lines.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        lines.push(l);
    }
    lines.join("\n")
}

/// 去掉正文开头和页面标题相同的一级标题
fn strip_title_h1<'a>(body: &'a str, title: &str) -> &'a str {
    let b = body.trim();
    let (first, rest) = b.split_once('\n').unwrap_or((b, ""));
    match first.trim().strip_prefix("# ") {
        Some(h) if h.trim().eq_ignore_ascii_case(title.trim()) => rest.trim(),
        _ => b,
    }
}

// ─── 按小节改（08 第六节第 3 小节） ──────────────────────────────────────────

#[derive(Debug, Clone)]
struct Section {
    heading: String,
    /// 标题行开头
    start: usize,
    /// 标题行之后
    body_start: usize,
    /// 下一个同级或更高级标题 / Dreaming 块标记 / 正文结尾
    end: usize,
}

fn heading_of(line: &str) -> Option<(usize, String)> {
    let t = line.trim_start();
    let level = t.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &t[level..];
    (rest.is_empty() || rest.starts_with(' ')).then(|| (level, rest.trim().trim_end_matches('#').trim().to_string()))
}

fn norm_heading(h: &str) -> String {
    h.trim().trim_start_matches('#').trim().to_lowercase()
}

/// Dreaming 块的范围（含标记）
fn dream_ranges(body: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(s) = body[from..].find(DREAM_START).map(|i| i + from) {
        let Some(e) = body[s..].find(DREAM_END).map(|i| i + s) else { break };
        out.push((s, e + DREAM_END.len()));
        from = e + DREAM_END.len();
    }
    out
}

fn inside_dream(ranges: &[(usize, usize)], a: usize, b: usize) -> bool {
    ranges.iter().any(|(s, e)| *s <= a && b <= *e)
}

/// 正文的小节（跳过代码块里的「#」）。小节不跨 Dreaming 块的边界
fn sections(body: &str) -> Vec<Section> {
    let mut heads: Vec<(usize, String, usize, usize)> = Vec::new();
    let mut markers: Vec<usize> = Vec::new();
    let mut fence = false;
    let mut off = 0;
    for line in body.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        } else if !fence {
            if t == DREAM_START || t == DREAM_END {
                markers.push(off);
            } else if let Some((level, h)) = heading_of(line) {
                heads.push((level, h, off, off + line.len()));
            }
        }
        off += line.len();
    }
    heads
        .iter()
        .enumerate()
        .map(|(i, (level, h, start, body_start))| {
            let next = heads[i + 1..].iter().find(|x| x.0 <= *level).map(|x| x.2).unwrap_or(body.len());
            let marker = markers.iter().copied().find(|m| *m > *start).unwrap_or(body.len());
            Section { heading: h.clone(), start: *start, body_start: *body_start, end: next.min(marker) }
        })
        .collect()
}

/// 一次小节改动的结果：`applied = false` 时是人工段落，没写，`before` / `after` 用来生成提议；`unchanged = true` 表示正文无实质变化
pub struct Change {
    pub page: Page,
    pub rel: String,
    pub before: String,
    pub after: String,
    pub applied: bool,
    pub unchanged: bool,
}

/// 用新正文重写页面（frontmatter 跟着更新：去掉不再引用的来源、加上新的，Dreaming 写的记刷新时间）
fn change_body(conn: &Connection, page: &Page, new_body: &str, add_sources: &[String], by: &str, dream: Option<&str>, apply: bool) -> Result<Change, String> {
    let before = vault::read(&page.file_path).ok_or("页面文件不在了")?;
    let doc = split(&before);
    let clean_new = tidy(new_body);
    if tidy(&doc.body) == clean_new {
        return Ok(Change { page: page.clone(), rel: page.file_path.clone(), before: before.clone(), after: before, applied: false, unchanged: true });
    }
    let old_ids: HashSet<String> = memory_ids_in(&doc.body).into_iter().collect();
    let new_ids = memory_ids_in(&clean_new);
    let mut sources: Vec<String> = doc.sources.iter().filter(|s| !old_ids.contains(*s) || new_ids.contains(*s)).cloned().collect();
    for s in add_sources.iter().chain(new_ids.iter()) {
        if !sources.contains(s) {
            sources.push(s.clone());
        }
    }
    let meta = Meta {
        title: &page.title,
        question: doc.question.as_deref(),
        folder: page.folder.as_deref(),
        space_id: &page.space_id,
        refreshed_at: if apply && dream.is_some() { Some(journal::now_ms()) } else { doc.refreshed_at },
        dream: if apply { dream.or(doc.dream.as_deref()) } else { doc.dream.as_deref() },
        sources: &sources,
        tags: &doc.tags,
    };
    let fm = if apply { frontmatter(&meta) } else { frontmatter_with(&meta, doc.updated_at_raw.as_deref()) };
    let after = format!("{fm}\n{clean_new}\n");
    if !apply {
        return Ok(Change { page: page.clone(), rel: page.file_path.clone(), before, after, applied: false, unchanged: false });
    }
    vault::write(conn, &page.file_path, &after, by)?;
    let p = reindex_file(conn, &page.file_path, &after, by == "human")?;
    if let Some(d) = dream {
        conn.execute("UPDATE wiki_page SET last_dream_id = ?2 WHERE page_id = ?1", params![p.page_id, d]).map_err(|e| e.to_string())?;
    }
    record_version(conn, &p.page_id, Some(&before), &after, by);
    Ok(Change { page: p, rel: page.file_path.clone(), before, after, applied: true, unchanged: false })
}

/// 连续空行压成一个
fn tidy(body: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in body.trim().lines() {
        if l.trim().is_empty() && out.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(l);
    }
    out.join("\n")
}

fn clean_text(t: &str) -> String {
    t.replace(DREAM_START, "").replace(DREAM_END, "").trim().to_string()
}

fn page_body(page: &Page) -> Result<String, String> {
    Ok(split(&vault::read(&page.file_path).ok_or("页面文件不在了")?).body)
}

/// 小节级三方合入：当提议生成后页面其他小节或元数据有变动、但目标小节本身未动时，安全把提议的小节修改合入最新页面。
/// 若目标小节本身在提议生成后也被改过，则返回 Err 要求人工核对，绝不覆盖新内容。
pub fn rebase_edit(before: &str, after: &str, current: &str, refresh_time: bool) -> Result<String, String> {
    let doc_b = split(before);
    let doc_a = split(after);
    let doc_c = split(current);
    let secs_b = sections(&doc_b.body);
    let secs_a = sections(&doc_a.body);

    let mut changed: Vec<(usize, String, String, String)> = Vec::new();
    for (idx, sb) in secs_b.iter().enumerate() {
        let key = norm_heading(&sb.heading);
        let Some(sa) = secs_a.iter().find(|x| norm_heading(&x.heading) == key) else { continue };
        let old_text = tidy(&doc_b.body[sb.body_start..sb.end]);
        let new_text = tidy(&doc_a.body[sa.body_start..sa.end]);
        if old_text != new_text {
            changed.push((idx, key, old_text, new_text));
        }
    }
    // 只取最内层（叶子）变更小节，避免被外层一级标题整页包裹
    let leaf: Vec<(String, String, String)> = changed
        .iter()
        .filter(|(idx, _, _, _)| {
            let s = &secs_b[*idx];
            !changed.iter().any(|(idx2, _, _, _)| {
                if idx2 == idx {
                    return false;
                }
                let s2 = &secs_b[*idx2];
                s2.start >= s.body_start && s2.end <= s.end && (s2.start > s.start || s2.end < s.end)
            })
        })
        .map(|(_, k, o, n)| (k.clone(), o.clone(), n.clone()))
        .collect();
    if leaf.is_empty() {
        return Err("无法定位到具体小节改动".into());
    }

    let splice_sections = |mut body: String, edits: &[(String, String, String)], check_old: bool| -> Result<String, String> {
        for (key, old_text, new_text) in edits {
            let secs = sections(&body);
            let Some(sc) = secs.iter().find(|x| norm_heading(&x.heading) == *key) else {
                return Err(format!("页面里已找不到小节「{key}」"));
            };
            let cur_text = tidy(&body[sc.body_start..sc.end]);
            if cur_text == *new_text {
                continue;
            }
            if check_old && cur_text != *old_text {
                return Err(format!("小节「{}」在提议生成后已被修改", sc.heading));
            }
            body = format!("{}\n\n{}\n\n{}", body[..sc.body_start].trim_end(), new_text.trim(), body[sc.end..].trim_start());
        }
        Ok(tidy(&body))
    };

    // 校验提议改动完全落在这些叶子小节内，没有遗漏小节外的修改
    let verify_b = splice_sections(doc_b.body.clone(), &leaf, false)?;
    if verify_b != tidy(&doc_a.body) {
        return Err("提议包含小节之外的改动，需人工核对".into());
    }

    let rebased_body = splice_sections(doc_c.body.clone(), &leaf, true)?;
    let old_sources: HashSet<&str> = doc_b.sources.iter().map(String::as_str).collect();
    let mut sources = doc_c.sources.clone();
    for s in doc_a.sources.iter().filter(|x| !old_sources.contains(x.as_str())).cloned().chain(memory_ids_in(&rebased_body).into_iter()) {
        if !sources.contains(&s) {
            sources.push(s);
        }
    }
    let Some(title) = doc_c.title.as_deref().or(doc_a.title.as_deref()) else {
        return Ok(format!("{rebased_body}\n"));
    };
    let Some(space_id) = doc_c.space.as_deref().or(doc_a.space.as_deref()) else {
        return Ok(format!("{rebased_body}\n"));
    };
    let meta = Meta {
        title,
        question: doc_c.question.as_deref(),
        folder: doc_c.folder.as_deref(),
        space_id,
        refreshed_at: doc_c.refreshed_at,
        dream: doc_c.dream.as_deref(),
        sources: &sources,
        tags: &doc_c.tags,
    };
    let fm = if refresh_time { frontmatter(&meta) } else { frontmatter_with(&meta, doc_c.updated_at_raw.as_deref()) };
    Ok(format!("{fm}\n{rebased_body}\n"))
}

/// 改一个小节的内容（标题行不变）。人工修订过的页上、小节在 Dreaming 块外面的：不改，返回 applied = false（生成提议）
pub fn edit_section(conn: &Connection, page: &Page, heading: &str, text_new: &str, sources: &[String], by: &str, dream: Option<&str>) -> Result<Change, String> {
    let body = page_body(page)?;
    let key = norm_heading(heading);
    let s = sections(&body).into_iter().find(|s| norm_heading(&s.heading) == key).ok_or_else(|| format!("「{}」里没有「{heading}」这一节：新增用 wiki_add_section", page.title))?;
    let t = clean_text(text_new);
    if t.is_empty() {
        return Err("text 不能为空：要删整节的说法用 wiki_remove_claim".into());
    }
    let new_body = format!("{}\n\n{}\n\n{}", body[..s.body_start].trim_end(), t, body[s.end..].trim_start());
    let human_area = page.human_edited && !inside_dream(&dream_ranges(&body), s.start, s.end);
    change_body(conn, page, &new_body, sources, by, dream, !human_area)
}

/// 加一个小节（加在末尾）。人工修订过的页上一律加成新的 Dreaming 块
pub fn add_section(conn: &Connection, page: &Page, heading: &str, text_new: &str, sources: &[String], by: &str, dream: Option<&str>) -> Result<Change, String> {
    let heading = heading.trim().trim_start_matches('#').trim();
    if heading.is_empty() {
        return Err("缺少 heading".into());
    }
    let body = page_body(page)?;
    if sections(&body).iter().any(|s| norm_heading(&s.heading) == norm_heading(heading)) {
        return Err(format!("「{}」已经有「{heading}」这一节：改内容用 wiki_edit_section", page.title));
    }
    let t = clean_text(text_new);
    if t.is_empty() {
        return Err("text 不能为空".into());
    }
    let block = format!("## {heading}\n\n{t}");
    let new_body = if page.human_edited && dream.is_some() { format!("{}\n\n{DREAM_START}\n{block}\n{DREAM_END}", body.trim_end()) } else { format!("{}\n\n{block}", body.trim_end()) };
    change_body(conn, page, &new_body, sources, by, dream, true)
}

/// 删掉含这句说法的行（要和页面原文一致）。人工段落里的不删，返回 applied = false（生成提议）。返回 (结果, 删了几行)
pub fn remove_claim(conn: &Connection, page: &Page, claim: &str, by: &str, dream: Option<&str>) -> Result<(Change, usize), String> {
    let claim = claim.trim();
    if claim.chars().count() < 4 {
        return Err("claim 太短：给出页面里那句话的原文（至少 4 个字）".into());
    }
    let body = page_body(page)?;
    let ranges = dream_ranges(&body);
    let mut out = String::new();
    let mut removed = 0;
    let mut human_area = false;
    let mut off = 0;
    for line in body.split_inclusive('\n') {
        let t = line.trim();
        let is_head = heading_of(line).is_some() || t == DREAM_START || t == DREAM_END;
        if !is_head && t.contains(claim) {
            removed += 1;
            if page.human_edited && !inside_dream(&ranges, off, off + line.len()) {
                human_area = true;
            }
        } else {
            out.push_str(line);
        }
        off += line.len();
    }
    if removed == 0 {
        return Err(format!("「{}」里没找到这句：{claim}（要和页面里的原文一致）", page.title));
    }
    Ok((change_body(conn, page, &out, &[], by, dream, !human_area)?, removed))
}

/// 页面的小节：(标题, Dreaming 能不能直接改)。页面标题（一级标题）不算
pub fn section_list(page: &Page) -> Vec<(String, bool)> {
    let Ok(body) = page_body(page) else { return Vec::new() };
    let ranges = dream_ranges(&body);
    sections(&body)
        .into_iter()
        .filter(|s| !s.heading.eq_ignore_ascii_case(&page.title))
        .map(|s| {
            let ok = !page.human_edited || inside_dream(&ranges, s.start, s.end);
            (s.heading, ok)
        })
        .collect()
}

/// 给没有问题的旧页补上它回答的问题：只改 frontmatter 的 question，正文、来源、刷新时间都不动；直接写入（不用人确认），记一版历史
pub fn add_question(conn: &Connection, page: &Page, question: &str, by: &str, dream: Option<&str>) -> Result<Change, String> {
    let q = text::truncate_chars(&question.trim().replace(['\n', '\r'], " "), 200);
    if q.is_empty() {
        return Err("question 不能为空".into());
    }
    let before = vault::read(&page.file_path).ok_or("页面文件不在了")?;
    let doc = split(&before);
    let meta = Meta {
        title: &page.title,
        question: Some(&q),
        folder: page.folder.as_deref(),
        space_id: &page.space_id,
        refreshed_at: doc.refreshed_at,
        dream: doc.dream.as_deref(),
        sources: &doc.sources,
        tags: &doc.tags,
    };
    let after = format!("{}\n{}", frontmatter(&meta), doc.body.trim_start());
    vault::write(conn, &page.file_path, &after, by)?;
    let p = reindex_file(conn, &page.file_path, &after, by == "human")?;
    if let Some(d) = dream {
        conn.execute("UPDATE wiki_page SET last_dream_id = ?2 WHERE page_id = ?1", params![p.page_id, d]).map_err(|e| e.to_string())?;
    }
    record_version(conn, &p.page_id, Some(&before), &after, by);
    Ok(Change { page: p, rel: page.file_path.clone(), before, after, applied: true, unchanged: false })
}

// ─── 页面历史（08 第六节第 4 小节） ──────────────────────────────────────────

/// 记一版（和最新一版相同就不记）。第一次记的时候，改之前的内容先记成第一版，旧页也能恢复到改之前；只留最近 20 版
pub fn record_version(conn: &Connection, page_id: &str, prev: Option<&str>, content: &str, by: &str) {
    let latest: Option<(i64, String)> = conn
        .query_row("SELECT version, content FROM wiki_page_version WHERE page_id = ?1 ORDER BY version DESC LIMIT 1", [page_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .ok()
        .flatten();
    let now = journal::now_ms();
    let mut next = latest.as_ref().map_or(1, |l| l.0 + 1);
    if latest.is_none() {
        if let Some(p) = prev.filter(|p| *p != content && !p.trim().is_empty()) {
            let _ = conn.execute("INSERT INTO wiki_page_version (page_id, version, content, created_at, by) VALUES (?1, 1, ?2, ?3, 'earlier')", params![page_id, p, now - 1]);
            next = 2;
        }
    }
    if latest.as_ref().is_some_and(|l| l.1 == content) {
        return;
    }
    let _ = conn.execute("INSERT INTO wiki_page_version (page_id, version, content, created_at, by) VALUES (?1, ?2, ?3, ?4, ?5)", params![page_id, next, content, now, by]);
    let _ = conn.execute("DELETE FROM wiki_page_version WHERE page_id = ?1 AND version <= ?2", params![page_id, next - KEEP_VERSIONS]);
}

/// 外部（Obsidian 等）改了文件：记一版
pub fn record_external(conn: &Connection, rel: &str, content: &str) {
    if let Ok(Some(p)) = get_by_rel(conn, rel) {
        record_version(conn, &p.page_id, None, content, "external");
    }
}

/// 版本列表（新的在前）
pub fn versions(conn: &Connection, page_id: &str) -> Vec<Value> {
    conn.prepare("SELECT version, created_at, by, length(content) FROM wiki_page_version WHERE page_id = ?1 ORDER BY version DESC")
        .and_then(|mut s| {
            s.query_map([page_id], |r| Ok(json!({ "version": r.get::<_, i64>(0)?, "createdAt": r.get::<_, i64>(1)?, "by": r.get::<_, String>(2)?, "size": r.get::<_, i64>(3)? })))
                .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default()
}

/// 某一版的全文和与当前内容的差异
pub fn version(conn: &Connection, page_id: &str, version: i64) -> Result<Value, String> {
    let p = get(conn, page_id)?.ok_or("没有这个 Wiki 页")?;
    let (content, created_at, by): (String, i64, String) = conn
        .query_row("SELECT content, created_at, by FROM wiki_page_version WHERE page_id = ?1 AND version = ?2", params![page_id, version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("没有这一版")?;
    let cur = vault::read(&p.file_path).unwrap_or_default();
    Ok(json!({ "version": version, "createdAt": created_at, "by": by, "content": content, "diff": super::profile::line_diff(&cur, &content) }))
}

/// 恢复到某一版（按人工编辑处理）
pub fn restore_version(conn: &Connection, page_id: &str, version: i64) -> Result<Value, String> {
    let content: String = conn
        .query_row("SELECT content FROM wiki_page_version WHERE page_id = ?1 AND version = ?2", params![page_id, version], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("没有这一版")?;
    save_page(conn, page_id, &content, None)
}

/// 人工在 Wiki 里删掉的 Dreaming 段落（05 第六节：本期只记录、不进否决账本）：
/// 拿最近一次 Dreaming 写进这页的 Dreaming 块，和人工改完的内容逐行比，没了的行记下来。返回新记下了几行
pub fn record_dream_removals(conn: &Connection, rel: &str, new_content: &str) -> usize {
    let prev: Option<(String, String)> = conn
        .query_row(
            "SELECT b.dream_id, b.new_content FROM dream_file_backup b JOIN dream_run r ON r.dream_id = b.dream_id
             WHERE b.file_path = ?1 AND b.new_content IS NOT NULL AND r.status != 'rolled_back' ORDER BY r.started_at DESC LIMIT 1",
            [rel],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((dream, old)) = prev else { return 0 };
    let ranges = dream_ranges(&old);
    let block: String = if ranges.is_empty() {
        // 整页都是 Dreaming 写的（没有分块）
        split(&old).body
    } else {
        ranges.iter().map(|(a, b)| old[a + DREAM_START.len()..b - DREAM_END.len()].to_string()).collect::<Vec<_>>().join("\n")
    };
    let now: HashSet<String> = new_content.lines().map(|l| l.trim().to_string()).collect();
    let mut n = 0;
    let at = journal::now_ms();
    for line in block.lines().map(str::trim).filter(|l| l.chars().count() >= 6 && !l.starts_with('#') && !now.contains(*l)) {
        n += conn
            .execute("INSERT OR IGNORE INTO wiki_dream_removal (file_path, dream_id, line, detected_at) VALUES (?1, ?2, ?3, ?4)", params![rel, dream, line, at])
            .unwrap_or(0);
    }
    if n > 0 {
        log::info!("Wiki {rel}：人工删掉了 {n} 行 Dreaming（{dream}）写的内容，已记录");
    }
    n
}

/// 人工在智忆里编辑整页
pub fn save_page(conn: &Connection, id: &str, content: &str, base_hash: Option<&str>) -> Result<Value, String> {
    let p = get(conn, id)?.ok_or("没有这个 Wiki 页")?;
    let cur = vault::read(&p.file_path).unwrap_or_default();
    if base_hash.is_some_and(|b| !b.is_empty() && vault::hash(&cur) != b) {
        return Err("这页在你编辑期间被修改了，请刷新后再保存".into());
    }
    record_dream_removals(conn, &p.file_path, content);
    vault::write(conn, &p.file_path, content, "human")?;
    reindex_file(conn, &p.file_path, content, true)?;
    record_version(conn, id, Some(&cur), content, "human");
    read(conn, id)
}

/// 人工新建问题页：名字、问题、文件夹；正文等 Dreaming 生成（立即生成或排进下次）
pub fn create_question_page(conn: &Connection, space_id: &str, title: &str, question: Option<&str>, folder: Option<&str>, body: Option<&str>) -> Result<Page, String> {
    if space::get(conn, space_id)?.is_none() {
        return Err("指定的空间不存在".into());
    }
    let title = title.trim();
    if title.is_empty() {
        return Err("名字不能为空".into());
    }
    // 先查重再写：同名页面不能被「新建」覆盖
    if list(conn, Some(space_id))?.iter().any(|p| p.title.eq_ignore_ascii_case(title)) {
        return Err("这个空间里已经有同名的页面".into());
    }
    let q = question.map(str::trim).filter(|q| !q.is_empty());
    let placeholder = if q.is_some() { "（等待 Dreaming 生成：可以点「立即生成」，或等下次 Dreaming）" } else { "（待补充）" };
    // 只有占位文字的页不算人工修订：Dreaming 生成时整页替换占位；人自己写了正文的才是人工页
    let own = body.map(str::trim).filter(|b| !b.is_empty());
    let (page, _, _) = write_page(conn, space_id, title, own.unwrap_or(placeholder), &[], &[], if own.is_some() { "human" } else { "mnemo" }, None, q, folder)?;
    Ok(page)
}

pub fn delete_page(conn: &Connection, id: &str) -> Result<(), String> {
    let p = get(conn, id)?.ok_or("没有这个 Wiki 页")?;
    record_dream_removals(conn, &p.file_path, "");
    vault::remove(conn, &p.file_path)?;
    forget_file(conn, &p.file_path)
}

/// 挪到别的文件夹（None = 根目录）：slug 不变，链接和 ID 都不断
pub fn move_page(conn: &Connection, id: &str, folder: Option<&str>) -> Result<Page, String> {
    let p = get(conn, id)?.ok_or("没有这个 Wiki 页")?;
    let rel = rel_in(&p.space_id, folder, &p.slug);
    if rel == p.file_path {
        return Ok(p);
    }
    if vault::abs(&rel).exists() {
        return Err("目标文件夹里已经有同名文件".into());
    }
    let content = vault::read(&p.file_path).ok_or("页面文件不在了")?;
    let doc = split(&content);
    let folder_now = parse_rel(&rel).and_then(|x| x.1);
    let meta = Meta {
        title: &p.title,
        question: doc.question.as_deref(),
        folder: folder_now.as_deref(),
        space_id: &p.space_id,
        refreshed_at: doc.refreshed_at,
        dream: doc.dream.as_deref(),
        sources: &doc.sources,
        tags: &doc.tags,
    };
    let moved = format!("{}\n{}", frontmatter(&meta), doc.body.trim_start());
    vault::remove(conn, &p.file_path)?;
    vault::write(conn, &rel, &moved, "mnemo")?;
    let np = reindex_file(conn, &rel, &moved, false)?;
    // 只是挪了位置：沿用原来的更新时间、人工修订标记
    conn.execute("UPDATE wiki_page SET updated_at = ?2, human_edited = ?3 WHERE page_id = ?1", params![np.page_id, p.updated_at, p.human_edited as i64]).map_err(|e| e.to_string())?;
    let _ = super::notes_index::index_file(conn, &p.file_path, "");
    get(conn, &np.page_id)?.ok_or_else(|| "挪动失败".into())
}

/// 改这页回答的问题（页头填写；空 = 去掉问题）。只改 frontmatter，正文一字不动；按人工编辑处理
pub fn set_question(conn: &Connection, id: &str, question: Option<&str>) -> Result<Value, String> {
    let p = get(conn, id)?.ok_or("没有这个 Wiki 页")?;
    let content = vault::read(&p.file_path).ok_or("页面文件不在了")?;
    let doc = split(&content);
    let q = question.map(str::trim).filter(|q| !q.is_empty()).map(|q| text::truncate_chars(&q.replace(['\n', '\r'], " "), 200));
    if q.as_deref() == doc.question.as_deref() {
        return read(conn, id);
    }
    let folder = parse_rel(&p.file_path).and_then(|x| x.1);
    let meta = Meta {
        title: &p.title,
        question: q.as_deref(),
        folder: folder.as_deref(),
        space_id: &p.space_id,
        refreshed_at: doc.refreshed_at,
        dream: doc.dream.as_deref(),
        sources: &doc.sources,
        tags: &doc.tags,
    };
    let next = format!("{}\n{}", frontmatter(&meta), doc.body.trim_start());
    save_page(conn, id, &next, None)
}

/// 空间合并：把 Wiki 文件挪到新空间目录（文件夹跟着走）
pub fn move_space(conn: &Connection, from: &str, into: &str) -> Result<(), String> {
    for p in list(conn, Some(from))? {
        let content = vault::read(&p.file_path).unwrap_or_default();
        let mut slug = p.slug.clone();
        if vault::abs(&rel_in(into, p.folder.as_deref(), &slug)).exists() || space_files(into).iter().any(|r| parse_rel(r).is_some_and(|x| x.2 == slug)) {
            slug = format!("{slug}（{from}）");
        }
        let rel = rel_in(into, p.folder.as_deref(), &slug);
        vault::write(conn, &rel, &replace_space_in_frontmatter(&content, from, into), "mnemo")?;
        vault::remove(conn, &p.file_path)?;
        forget_file(conn, &p.file_path)?;
        let moved = reindex_file(conn, &rel, &vault::read(&rel).unwrap_or_default(), p.human_edited)?;
        // 只是挪了位置：沿用原来的更新时间（不把「页面落后」抹平）
        conn.execute("UPDATE wiki_page SET updated_at = ?2, refreshed_at = ?3 WHERE page_id = ?1", params![moved.page_id, p.updated_at, p.refreshed_at]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 图谱：节点（页面）+ 边（已解析的链接）；未解析的链接作为虚节点
pub fn graph(conn: &Connection, space_id: Option<&str>) -> Result<Value, String> {
    let pages = list(conn, space_id)?;
    let ids: HashSet<&str> = pages.iter().map(|p| p.page_id.as_str()).collect();
    let mut edges = Vec::new();
    let mut ghosts: HashMap<String, usize> = HashMap::new();
    let mut degree: HashMap<String, usize> = HashMap::new();
    let mut stmt = conn.prepare("SELECT from_page_id, to_title, to_page_id FROM wiki_link").map_err(|e| e.to_string())?;
    for (from, title, to) in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))).map_err(|e| e.to_string())?.flatten() {
        if !ids.contains(from.as_str()) {
            continue;
        }
        let target = match to {
            Some(t) if ids.contains(t.as_str()) => t,
            Some(_) => continue,
            None => {
                let g = format!("ghost:{}", title.to_lowercase());
                *ghosts.entry(g.clone()).or_default() += 1;
                g
            }
        };
        *degree.entry(from.clone()).or_default() += 1;
        *degree.entry(target.clone()).or_default() += 1;
        edges.push(json!({ "from": from, "to": target }));
    }
    let mut nodes: Vec<Value> = pages.iter().map(|p| json!({ "id": p.page_id, "title": p.title, "spaceId": p.space_id, "folder": p.folder, "degree": degree.get(&p.page_id).copied().unwrap_or(0), "ghost": false })).collect();
    nodes.extend(ghosts.keys().map(|g| json!({ "id": g, "title": g.trim_start_matches("ghost:"), "degree": degree.get(g).copied().unwrap_or(0), "ghost": true })));
    Ok(json!({ "nodes": nodes, "edges": edges }))
}

// ─── 给 Agent 用：按问题搜页、页面目录 ──────────────────────────────────────

/// 和这条记忆被同一问题页引用的其他记忆（检索的一跳扩展用）
pub fn co_cited(conn: &Connection, memory_id: &str, limit: usize) -> Vec<String> {
    let lists: Vec<String> = conn
        .prepare_cached("SELECT sources_json FROM wiki_page WHERE sources_json LIKE ?1 ORDER BY updated_at DESC LIMIT 3")
        .and_then(|mut s| s.query_map([format!("%\"{memory_id}\"%")], |r| r.get::<_, Option<String>>(0)).map(|rows| rows.flatten().flatten().collect()))
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for l in lists {
        for id in serde_json::from_str::<Vec<String>>(&l).unwrap_or_default() {
            if id != memory_id && id.starts_with("m_") && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out.truncate(limit);
    out
}

/// 按问题搜页：笔记索引里的 Wiki 段落（问题也是一段）按页聚合，最好的一段为主、其余加一点
pub fn search_pages(conn: &Connection, space_id: Option<&str>, query: &str, top_k: usize) -> Result<Vec<Value>, String> {
    let hits = super::notes_index::search(conn, &super::notes_index::NoteQuery { query, since: None, until: None, space: space_id, project: None, top_k: 80 })?;
    let mut per: Vec<(String, f64, String)> = Vec::new();
    for h in hits.into_iter().filter(|h| h.kind == "wiki") {
        if space_id.is_some_and(|s| h.space.as_deref() != Some(s)) {
            continue;
        }
        match per.iter_mut().find(|p| p.0 == h.rel) {
            Some(p) => p.1 += 0.3 * h.score,
            None => per.push((h.rel.clone(), h.score, h.text.clone())),
        }
    }
    // 问题 / 标题本身和提问的词重合：再加一点（问题段落在索引里，这里补标题）
    for (rank, id) in super::viking_sync::find(conn, "wiki", query).iter().enumerate() {
        let Some(page) = get(conn, id)? else { continue };
        if space_id.is_some_and(|s| s != page.space_id) { continue; }
        let boost = 1.0 / (rank + 1) as f64;
        if let Some(hit) = per.iter_mut().find(|p| p.0 == page.file_path) {
            hit.1 += boost;
        } else if let Some(content) = vault::read(&page.file_path) {
            per.push((page.file_path, boost, split(&content).body.to_owned()));
        }
    }
    let q = text::token_set(&query.to_lowercase());
    let mut out: Vec<(f64, Value)> = Vec::new();
    for (rel, score, snippet) in per {
        let Some(p) = get_by_rel(conn, &rel)? else { continue };
        let t = text::token_set(&format!("{} {}", p.title, p.question.clone().unwrap_or_default()).to_lowercase());
        let cover = if q.is_empty() { 0.0 } else { q.iter().filter(|x| t.contains(*x)).count() as f64 / q.len() as f64 };
        let pending = pending_count(conn, &p);
        out.push((
            score * (1.0 + 0.5 * cover),
            json!({ "pageId": p.page_id, "title": p.title, "question": p.question, "folder": p.folder, "space": p.space_id, "snippet": text::truncate_chars(&snippet, 200), "stale": pending > 0, "pending": pending }),
        ));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(out.into_iter().take(top_k.max(1)).map(|(_, v)| v).collect())
}

/// 会话开始注入的页面目录：问题页（标题 + 问题）优先，最多 12 行；没有页面时 None。不注入正文
pub fn roster(conn: &Connection, space_id: &str) -> Option<String> {
    let mut pages = list(conn, Some(space_id)).ok()?;
    if pages.is_empty() {
        return None;
    }
    pages.sort_by(|a, b| b.question.is_some().cmp(&a.question.is_some()).then(b.refreshed_at.unwrap_or(b.updated_at).cmp(&a.refreshed_at.unwrap_or(a.updated_at))));
    let total = pages.len();
    let lines: Vec<String> = pages
        .iter()
        .take(ROSTER_MAX)
        .map(|p| match &p.question {
            Some(q) => format!("- 《{}》{}", p.title, text::truncate_chars(q, 80)),
            None => format!("- 《{}》", p.title),
        })
        .collect();
    let more = if total > ROSTER_MAX { format!("\n（另有 {} 页，wiki_read list_only=true 看全部）", total - ROSTER_MAX) } else { String::new() };
    Some(format!("[问题页目录] 需要时用 wiki_read（topic=页名，或 query=问题）读整页：\n{}{more}", lines.join("\n")))
}

/// 只改 frontmatter 里的 `space: "…"`：正文（代码块、示例）里同样的文字不动
fn replace_space_in_frontmatter(content: &str, from: &str, into: &str) -> String {
    let old = format!("space: \"{from}\"");
    let new = format!("space: \"{into}\"");
    let Some(rest) = content.strip_prefix("---\n") else { return content.to_string() };
    let Some(end) = rest.find("\n---") else { return content.to_string() };
    let (front, body) = rest.split_at(end);
    let front = front.lines().map(|l| if l.trim() == old { l.replacen(&old, &new, 1) } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    format!("---\n{front}{body}")
}

/// `wiki_read` 工具：按问题搜页（query）、按主题读整页（topic），或列出空间的页面目录
pub fn tool_read(conn: &Connection, space_hint: Option<&str>, topic: Option<&str>, list_only: bool, query: Option<&str>) -> Result<Value, String> {
    tool_read_scoped(conn, space_hint, topic, list_only, query, None)
}

/// 同 [`tool_read`]，按外部调用方的目录范围过滤（08 第九节）：看不到的空间的问题页不列、不搜、不读，
/// 当前空间没命中时回退查全部空间也只在看得到的空间里找
pub fn tool_read_scoped(conn: &Connection, space_hint: Option<&str>, topic: Option<&str>, list_only: bool, query: Option<&str>, scope: Option<&super::connector::Scope>) -> Result<Value, String> {
    let sp = space_hint.and_then(|s| if space::get(conn, s).ok().flatten().is_some() { Some(s.to_string()) } else { space::space_of_existing(conn, s) });
    let visible = |space_id: &str| scope.is_none_or(|s| s.sees_space(conn, Some(space_id)));
    if let Some(s) = scope {
        if s.caller() == super::connector::Access::Denied {
            return Err("当前目录不在智忆的允许范围（设置 → 连接器 → 目录范围），不能读问题页".into());
        }
    }
    if sp.as_deref().is_some_and(|s| !visible(s)) {
        return Err(format!("空间「{}」属于不在智忆允许范围里的项目（设置 → 连接器 → 目录范围），不能读", sp.unwrap_or_default()));
    }
    if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
        let limit = if scope.is_some_and(|s| !s.unrestricted()) { 24 } else { 8 };
        let mut pages = search_pages(conn, sp.as_deref(), q, limit)?;
        pages.retain(|p| p["space"].as_str().is_none_or(|s| visible(s)));
        if pages.is_empty() && sp.is_some() {
            pages = search_pages(conn, None, q, limit)?;
            pages.retain(|p| p["space"].as_str().is_none_or(|s| visible(s)));
        }
        pages.truncate(8);
        return Ok(json!({
            "space": sp,
            "query": q,
            "pages": pages,
            "hint": if pages.is_empty() { "没有相关的问题页；改用 memory_search。" } else { "用 topic=页名 读整页；stale=true 的页有新知识还没并入，用到时再用 memory_search 核对。" },
        }));
    }
    if list_only || topic.is_none_or(|t| t.trim().is_empty()) {
        let mut pages = list(conn, sp.as_deref())?;
        pages.retain(|p| visible(&p.space_id));
        return Ok(json!({
            "space": sp,
            "pages": pages.iter().map(|p| {
                let pending = pending_count(conn, p);
                json!({ "title": p.title, "question": p.question, "folder": p.folder, "summary": p.summary, "space": p.space_id, "stale": pending > 0, "pending": pending,
                    "links": outlinks(conn, &p.page_id).unwrap_or_default().iter().filter_map(|l| l["title"].as_str().map(str::to_string)).collect::<Vec<_>>() })
            }).collect::<Vec<_>>(),
            "hint": "用 topic 读整页，或用 query 按问题搜页。",
        }));
    }
    let topic = topic.unwrap_or_default();
    // 先去掉看不到的空间再按主题匹配：没有当前空间时（桌面版、Bot）第一步就是全库，不先过滤会读到排除空间的页；
    // 先匹配再过滤还会让排除空间的同名页挡住看得到的页
    let find_visible = |space_id: Option<&str>| -> Result<Option<Page>, String> {
        let mut pages = list(conn, space_id)?;
        pages.retain(|p| visible(&p.space_id));
        Ok(match_topic(&pages, topic))
    };
    let page = match find_visible(sp.as_deref())? {
        Some(p) => Some(p),
        None if sp.is_some() => find_visible(None)?,
        None => None,
    };
    match page {
        Some(p) => {
            let v = read(conn, &p.page_id)?;
            let pending = v["pending"].as_u64().unwrap_or(0);
            Ok(json!({
                "title": p.title, "question": p.question, "folder": p.folder, "space": p.space_id, "content": v["body"], "links": v["outlinks"], "backlinks": v["backlinks"],
                "sources": p.sources, "refreshedAt": p.refreshed_at, "stale": pending > 0, "pending": pending,
                "note": if pending > 0 {
                    format!("Wiki 由离线 Dreaming 合成并核验，[来源: m_xxx] 是证据锚点，可用 memory_get 取证据原文。这页有 {pending} 条新知识还没并入：用到相关结论时先用 memory_search 核对。")
                } else {
                    "Wiki 由离线 Dreaming 合成并核验，[来源: m_xxx] 是证据锚点，可用 memory_get 取证据原文。".to_string()
                },
            }))
        }
        None => Ok(json!({ "found": false, "hint": "没有这个主题的 Wiki 页；用 query 按问题搜页、list_only=true 看目录，或改用 memory_search。" })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_read_never_returns_pages_of_hidden_spaces() {
        let conn = store::test_conn();
        space::save(&conn, None, "secret", None, &["/w/secret".to_string()]).unwrap();
        space::save(&conn, None, "app", None, &["/w/app".to_string()]).unwrap();
        let page = |id: &str, sp: &str, title: &str| {
            conn.execute(
                "INSERT INTO wiki_page (page_id, space_id, slug, title, file_path, file_hash, updated_at) VALUES (?1, ?2, ?1, ?3, ?4, '', 0)",
                params![id, sp, title, format!("spaces/{sp}/wiki/{id}.md")],
            )
            .unwrap();
        };
        page("w_s1", "secret", "部署");
        page("w_s2", "secret", "客户报价");
        page("w_a1", "app", "部署流程");
        let scope = super::super::connector::Scope::with(
            crate::settings::ConnectSettings { scope: "exclude".into(), dirs: vec!["/w/secret".into()], ..Default::default() },
            None,
        );
        // 没有当前空间（桌面版、Bot）：排除空间里完全同名的页不能读到，也不能挡住看得到的页
        let v = tool_read_scoped(&conn, None, Some("部署"), false, None, Some(&scope)).unwrap();
        assert_eq!(v["title"], "部署流程", "{v}");
        let v = tool_read_scoped(&conn, None, Some("客户报价"), false, None, Some(&scope)).unwrap();
        assert_eq!(v["found"], false, "{v}");
        // 在看得到的空间里：本空间没命中时回退全库，同样不给排除空间的页
        let v = tool_read_scoped(&conn, Some("app"), Some("客户报价"), false, None, Some(&scope)).unwrap();
        assert_eq!(v["found"], false, "{v}");
        // 不限范围（界面）照常读到
        assert_eq!(tool_read(&conn, None, Some("客户报价"), false, None).unwrap()["title"], "客户报价");
    }

    #[test]
    fn space_move_only_touches_frontmatter() {
        let c = "---\ntitle: \"t\"\nspace: \"a\"\n---\n\n示例：\n```\nspace: \"a\"\n```\n";
        let out = replace_space_in_frontmatter(c, "a", "b");
        assert!(out.starts_with("---\ntitle: \"t\"\nspace: \"b\"\n---\n"), "{out}");
        assert!(out.contains("```\nspace: \"a\"\n```"), "正文里的示例不动：{out}");
    }

    #[test]
    fn orphan_ignores_broken_and_self_links_and_code() {
        let conn = store::test_conn();
        let page = |slug: &str, body: &str| reindex_file(&conn, &format!("spaces/sw/wiki/{slug}.md"), &format!("# {slug}\n\n{body}\n"), false).unwrap();
        let a = page("甲", "只链自己 [[甲]] 和不存在的 [[没有这页]]\n```\n[[代码里的链接]]\n```");
        let b = page("乙", "链到 [[丙]]");
        page("丙", "被乙链到");
        let issues = check(&conn, Some("sw")).unwrap();
        let kinds = |id: &str| issues.get(id).map(|v| v.iter().map(|i| i.kind).collect::<Vec<_>>()).unwrap_or_default();
        assert!(kinds(&a.page_id).contains(&"orphan"), "自链、断链不算连着：{:?}", kinds(&a.page_id));
        let broken = issues[&a.page_id].iter().find(|i| i.kind == "broken_link").unwrap();
        assert_eq!(broken.refs, vec!["没有这页".to_string()], "代码块里的不算断链");
        assert!(!kinds(&b.page_id).contains(&"orphan"));
    }

    #[test]
    fn reindex_keeps_updated_at_when_content_unchanged() {
        let conn = store::test_conn();
        let rel = "spaces/su/wiki/页.md";
        let c = "# 页\n\n结论 [来源: m_0123456789]\n";
        let p = reindex_file(&conn, rel, c, false).unwrap();
        conn.execute("UPDATE wiki_page SET updated_at = 5 WHERE page_id = ?1", [&p.page_id]).unwrap();
        assert_eq!(reindex_file(&conn, rel, c, false).unwrap().updated_at, 5, "内容没变");
        // 人工改了正文（比如修好落后的内容）：本身就是一次确认，刷新时间，不再显示落后
        assert!(reindex_file(&conn, rel, &format!("{c}人工补一句\n"), true).unwrap().updated_at > 5, "人工改字也刷新");
        conn.execute("UPDATE wiki_page SET updated_at = 5 WHERE page_id = ?1", [&p.page_id]).unwrap();
        assert!(reindex_file(&conn, rel, "# 页\n\n新结论 [来源: m_abcdefabcd]\n", false).unwrap().updated_at > 5);
    }

    #[test]
    fn records_human_removed_dream_lines() {
        let conn = store::test_conn();
        let rel = "spaces/sd/wiki/页.md";
        let dream = format!("# 页\n\n人工写的开头\n\n{DREAM_START}\n- 结论甲：登录超时用指数退避\n- 结论乙：缓存默认 5 分钟\n{DREAM_END}\n");
        conn.execute("INSERT INTO dream_run (dream_id, trigger_kind, status, phase, started_at) VALUES ('dr_w', 'manual', 'completed', 'done', 1)", []).unwrap();
        conn.execute("INSERT INTO dream_file_backup (dream_id, file_path, existed, prev_content, new_content) VALUES ('dr_w', ?1, 0, NULL, ?2)", params![rel, dream]).unwrap();
        let edited = dream.replace("- 结论乙：缓存默认 5 分钟\n", "");
        assert_eq!(record_dream_removals(&conn, rel, &edited), 1);
        assert_eq!(record_dream_removals(&conn, rel, &edited), 0, "同一行只记一次");
        let line: String = conn.query_row("SELECT line FROM wiki_dream_removal WHERE file_path = ?1", [rel], |r| r.get(0)).unwrap();
        assert_eq!(line, "- 结论乙：缓存默认 5 分钟");
        // 人工开头删了不算
        assert_eq!(record_dream_removals(&conn, rel, &edited.replace("人工写的开头", "")), 0);
    }

    #[test]
    fn source_ids_need_boundaries_and_skip_code() {
        let body = "结论 [来源: m_0123456789]，见 m_abcdefabcd。\n代码里的 item_count、m_count、m_0123456789abcdef 不算\n```rust\nlet x = m_fedcba9876;\n```\n行内 `m_1111111111` 也不算";
        assert_eq!(memory_ids_in(body), vec!["m_0123456789".to_string(), "m_abcdefabcd".to_string()]);
    }

    #[test]
    fn strips_repeated_title() {
        assert_eq!(strip_title_h1("# 订单状态机\n\n## 状态\nx", "订单状态机"), "## 状态\nx");
        assert_eq!(strip_title_h1("  # 订单状态机  \n正文", "订单状态机"), "正文");
        assert_eq!(strip_title_h1("# 别的标题\n正文", "订单状态机"), "# 别的标题\n正文");
        assert_eq!(strip_title_h1("## 订单状态机\n正文", "订单状态机"), "## 订单状态机\n正文");
    }

    #[test]
    fn strips_copied_dream_block() {
        let body = format!("## 新\n新内容\n\n{DREAM_START}\n# 订单状态机\n旧内容\n{DREAM_END}\n\n## 尾\nx");
        assert_eq!(strip_dream_blocks(&body), "## 新\n新内容\n\n## 尾\nx");
        assert_eq!(strip_dream_blocks(&format!("a\n{DREAM_END}\nb\n{DREAM_START}")), "a\n\nb");
        assert_eq!(strip_dream_blocks("纯正文"), "纯正文");
    }

    #[test]
    fn parses_frontmatter_and_links() {
        let c = "---\ntitle: \"记忆检索与打分机制\"\nspace: \"mnemo\"\nsources: [\"m_8a12f0\"]\ntags: [\"retrieval\"]\n---\n\n# 记忆检索与打分机制\n\n四路 RRF，见 [[向量模型]] 与 [[空间|Space]]。[来源: m_3c91d2]\n";
        let d = split(c);
        assert_eq!(d.title.as_deref(), Some("记忆检索与打分机制"));
        assert_eq!(d.tags, vec!["retrieval"]);
        let links: Vec<String> = LINK.captures_iter(&d.body).map(|c| c[1].to_string()).collect();
        assert_eq!(links, vec!["向量模型", "空间"]);
        assert_eq!(summary_of(&d.body).as_deref(), Some("四路 RRF，见 [[向量模型]] 与 [[空间|Space]]。[来源: m_3c91d2]"));
        assert_eq!(slug_of("a/b: c?"), "a-b- c-");
    }

    #[test]
    fn check_finds_rule_problems() {
        let conn = store::test_conn();
        let mk = |t: &str| store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: t.into(), description: "d".into(), trust: 0.7, space_id: Some("sp".into()), ..Default::default() }, "t").unwrap();
        let (a, b, c) = (mk("订单状态机"), mk("退款流程"), mk("库存锁"));
        let page = |slug: &str, body: &str| reindex_file(&conn, &format!("spaces/sp/wiki/{slug}.md"), &format!("# {slug}\n\n{body}\n"), false).unwrap();
        let p1 = page("订单状态机", &format!("状态流转 [来源: {}]，见 [[退款流程]] 和 [[不存在的页]]", a.memory_id));
        let p2 = page("退款流程", &format!("退款 [来源: {}]", b.memory_id));
        let p3 = page("库存锁", &format!("锁库存 [来源: {}]", c.memory_id));
        let p4 = page("库存锁 ", "重复页");
        // b 被判错 → p2 证据全失效；a 之后改过正文 → p1 落后
        store::annotate(&conn, &b.memory_id, "inaccurate", "human", true, Some("错")).unwrap();
        let mut a2 = store::get(&conn, &a.memory_id).unwrap().unwrap();
        a2.description = "新说法".into();
        store::save(&conn, a2, "edit", "human", None).unwrap();
        conn.execute("UPDATE memory_version SET created_at = created_at + 10000 WHERE memory_id = ?1 AND op = 'edit'", [&a.memory_id]).unwrap();
        let r = check(&conn, Some("sp")).unwrap();
        let kinds = |id: &str| r.get(id).map(|v| v.iter().map(|i| i.kind).collect::<Vec<_>>()).unwrap_or_default();
        assert!(kinds(&p1.page_id).contains(&"broken_link"), "{r:?}");
        assert!(kinds(&p1.page_id).contains(&"stale"), "{r:?}");
        assert!(kinds(&p2.page_id).contains(&"all_evidence_invalid"), "{r:?}");
        assert!(!kinds(&p2.page_id).contains(&"orphan"), "有入链不算孤立");
        assert!(kinds(&p3.page_id).contains(&"orphan"));
        assert!(kinds(&p3.page_id).contains(&"duplicate") || kinds(&p4.page_id).contains(&"duplicate"), "{r:?}");
        assert!(check_text(&conn, "sp").contains("证据全部失效"));
    }

    #[test]
    fn parse_rel_accepts_one_folder_level() {
        assert_eq!(parse_rel("spaces/sp/wiki/页.md"), Some(("sp".into(), None, "页".into())));
        assert_eq!(parse_rel("spaces/sp/wiki/架构/页.md"), Some(("sp".into(), Some("架构".into()), "页".into())));
        assert_eq!(parse_rel("spaces/sp/wiki/a/b/页.md"), None, "只认一层文件夹");
        assert_eq!(parse_rel("spaces/sp/wiki/.obsidian/页.md"), None);
        assert_eq!(parse_rel("spaces/sp/MEMORY.md"), None);
        assert_eq!(rel_in("sp", Some("排障"), "页"), "spaces/sp/wiki/排障/页.md");
        assert_eq!(rel_in("sp", Some("  "), "页"), "spaces/sp/wiki/页.md");
        assert_eq!(rel_in("sp", Some("a/b"), "页"), "spaces/sp/wiki/a-b/页.md", "文件夹名里的斜杠不能造出第二层");
        // 子文件夹里的页能索引，folder 从路径取，slug 和根目录同名的是同一个 page_id
        let conn = store::test_conn();
        let p = reindex_file(&conn, "spaces/sp/wiki/架构/检索.md", "---\ntitle: \"检索\"\nquestion: \"检索怎么排序？\"\n---\n# 检索\n\n四路融合\n", false).unwrap();
        assert_eq!((p.folder.as_deref(), p.question.as_deref(), p.slug.as_str()), (Some("架构"), Some("检索怎么排序？"), "检索"));
        assert_eq!(p.page_id, page_id("sp", "检索"));
    }

    #[test]
    fn frontmatter_round_trips_question_and_refresh_time() {
        let meta = Meta { title: "检索 \"排序\"", question: Some("检索怎么排序？"), folder: Some("架构"), space_id: "sp", refreshed_at: Some(1_765_000_000_000), dream: Some("dr_1"), sources: &["m_0123456789".into()], tags: &[] };
        let d = split(&format!("{}\n# t\n正文\n", frontmatter(&meta)));
        assert_eq!(d.title.as_deref(), Some("检索 '排序'"));
        assert_eq!(d.question.as_deref(), Some("检索怎么排序？"));
        assert_eq!(d.refreshed_at, Some(1_765_000_000_000));
        assert_eq!(d.sources, vec!["m_0123456789".to_string()]);
        assert_eq!(d.dream.as_deref(), Some("dr_1"));
    }

    #[test]
    fn sections_stop_at_same_level_and_dream_markers() {
        let body = format!("# 页\n\n开头\n\n## 甲\n甲的内容\n### 甲一\n细节\n```\n## 代码里的不算\n```\n## 乙\n乙的内容\n\n{DREAM_START}\n## 丙\n丙的内容\n{DREAM_END}\n## 丁\n人工\n");
        let secs = sections(&body);
        let names: Vec<&str> = secs.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(names, vec!["页", "甲", "甲一", "乙", "丙", "丁"]);
        let jia = secs.iter().find(|s| s.heading == "甲").unwrap();
        assert!(body[jia.body_start..jia.end].contains("甲一") && body[jia.body_start..jia.end].contains("代码里的不算"), "子小节和代码块算在甲里");
        let yi = secs.iter().find(|s| s.heading == "乙").unwrap();
        assert!(!body[yi.start..yi.end].contains(DREAM_START), "小节不跨进 Dreaming 块");
        let bing = secs.iter().find(|s| s.heading == "丙").unwrap();
        let ranges = dream_ranges(&body);
        assert!(inside_dream(&ranges, bing.start, bing.end));
        assert!(!inside_dream(&ranges, yi.start, yi.end));
        assert_eq!(norm_heading("## 乙 "), norm_heading("乙"));
    }

    #[test]
    fn change_set_is_cited_or_bm25_with_shared_entity() {
        let conn = store::test_conn();
        let mk = |t: &str, d: &str| store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "pitfall".into(), title: t.into(), description: d.into(), trust: 0.7, space_id: Some("sp".into()), ..Default::default() }, "t").unwrap();
        let a = mk("构建失败", "Node 17 要设 openssl-legacy-provider");
        let p = reindex_file(&conn, "spaces/sp/wiki/排障/构建.md", &format!("---\ntitle: \"构建\"\nquestion: \"构建时 NODE_OPTIONS 怎么设置？\"\n---\n# 构建\n\n结论 [来源: {}]\n", a.memory_id), false).unwrap();
        mark_refreshed(&conn, &p.page_id, 1).unwrap();
        let b = mk("构建要设置 NODE_OPTIONS", "构建前设置 NODE_OPTIONS=--max-old-space-size=4096");
        let c = mk("构建很慢", "构建设置并行度没用");
        store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "pitfall".into(), title: "构建设置 NODE_OPTIONS".into(), description: "别的空间也设置 NODE_OPTIONS".into(), space_id: Some("别的空间".into()), ..Default::default() }, "t").unwrap();
        let p = get(&conn, &p.page_id).unwrap().unwrap();
        let ids: Vec<String> = change_set(&conn, &p, 50).into_iter().map(|m| m.memory_id).collect();
        assert!(ids.contains(&a.memory_id), "引用过的改动算：{ids:?}");
        assert!(ids.contains(&b.memory_id), "问题命中且实体（NODE_OPTIONS）重合：{ids:?}");
        assert!(!ids.contains(&c.memory_id), "只有关键词命中、没有共同实体的不算：{ids:?}");
        assert_eq!(ids.len(), 2, "别的空间的不算：{ids:?}");
        assert!(check(&conn, Some("sp")).unwrap()[&p.page_id].iter().any(|i| i.kind == "stale" && i.detail.contains("2 条新知识")));
        mark_refreshed(&conn, &p.page_id, journal::now_ms() + 10_000).unwrap();
        let p = get(&conn, &p.page_id).unwrap().unwrap();
        assert_eq!(pending_count(&conn, &p), 0, "刷新过就不落后");
        assert!(!is_new(&p));
    }

    #[test]
    fn versions_keep_the_earlier_content_and_last_20() {
        let conn = store::test_conn();
        record_version(&conn, "w_x", Some("旧内容"), "v1", "dream:dr_1");
        record_version(&conn, "w_x", Some("v1"), "v1", "human");
        let v = versions(&conn, "w_x");
        assert_eq!(v.len(), 2, "改之前的内容记成第一版，相同内容不重复记：{v:?}");
        assert_eq!(v[1]["by"], "earlier");
        for i in 2..40 {
            record_version(&conn, "w_x", None, &format!("v{i}"), "human");
        }
        let v = versions(&conn, "w_x");
        assert_eq!(v.len() as i64, KEEP_VERSIONS);
        assert_eq!(v[0]["version"], 40);
        // 整批回滚按 by 删掉 Dreaming 写的版本
        conn.execute("DELETE FROM wiki_page_version WHERE by = 'dream:dr_1'", []).unwrap();
    }

    /// 要真写文件：只在 Vault 落在临时目录时跑（`MNEMO_DATA_DIR=$(mktemp -d) cargo test`）
    fn sandbox_space(conn: &Connection, sp: &str) -> bool {
        if !vault::sandboxed() {
            eprintln!("跳过：Vault 不在临时目录（{}），不写文件", vault::root().display());
            return false;
        }
        let _ = std::fs::remove_dir_all(vault::root().join("spaces").join(sp));
        conn.execute("INSERT OR IGNORE INTO memory_space (space_id, name, description, project_dirs_json, created_at, updated_at) VALUES (?1, ?1, '', '[]', 0, 0)", [sp]).unwrap();
        true
    }

    #[test]
    fn folders_scan_two_levels_move_and_report_duplicate_slugs() {
        let conn = store::test_conn();
        if !sandbox_space(&conn, "wf") {
            return;
        }
        let p = create_question_page(&conn, "wf", "检索排序", Some("检索怎么排序？"), Some("架构"), None).unwrap();
        assert_eq!(p.file_path, "spaces/wf/wiki/架构/检索排序.md");
        assert_eq!(p.question.as_deref(), Some("检索怎么排序？"));
        assert!(is_new(&p) && !p.human_edited, "只有占位文字的新页不算人工页");
        // 重启重建：子文件夹里的页还在
        conn.execute("DELETE FROM wiki_page", []).unwrap();
        reindex_all(&conn).unwrap();
        assert!(get(&conn, &p.page_id).unwrap().is_some(), "子文件夹的页不会被当成已删除");
        // 另一个文件夹里出现同名文件：以先建的为准，后一个报 slug 重复
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::create_dir_all(vault::root().join("spaces/wf/wiki/排障")).unwrap();
        std::fs::write(vault::root().join("spaces/wf/wiki/排障/检索排序.md"), "# 检索排序\n\n另一份\n").unwrap();
        assert!(reindex_file(&conn, "spaces/wf/wiki/排障/检索排序.md", "# 检索排序\n\n另一份\n", true).unwrap_err().contains("slug 重复"));
        reindex_all(&conn).unwrap();
        assert_eq!(get(&conn, &p.page_id).unwrap().unwrap().file_path, p.file_path, "先建的为准");
        assert!(check(&conn, Some("wf")).unwrap()[&p.page_id].iter().any(|i| i.kind == "duplicate_slug"));
        // 先建的删了：同名的那个接上，ID 不变
        delete_page(&conn, &p.page_id).unwrap();
        assert_eq!(get(&conn, &p.page_id).unwrap().unwrap().file_path, "spaces/wf/wiki/排障/检索排序.md");
        // 挪文件夹：ID、链接不变
        let moved = move_page(&conn, &p.page_id, None).unwrap();
        assert_eq!((moved.page_id.as_str(), moved.file_path.as_str(), moved.folder.as_deref()), (p.page_id.as_str(), "spaces/wf/wiki/检索排序.md", None));
        assert!(!vault::abs("spaces/wf/wiki/排障/检索排序.md").exists());
        // 页头改问题：只改 frontmatter，正文不动
        let body_before = split(&vault::read(&moved.file_path).unwrap()).body;
        set_question(&conn, &p.page_id, Some("检索结果按什么排？")).unwrap();
        let after = vault::read(&moved.file_path).unwrap();
        assert!(after.contains("question: \"检索结果按什么排？\""), "{after}");
        assert_eq!(split(&after).body.trim(), body_before.trim());
        assert_eq!(get(&conn, &p.page_id).unwrap().unwrap().question.as_deref(), Some("检索结果按什么排？"));
    }

    #[test]
    fn human_pages_take_section_edits_only_inside_dream_blocks() {
        let conn = store::test_conn();
        if !sandbox_space(&conn, "wh") {
            return;
        }
        let (p, _, _) = write_page(&conn, "wh", "订单", "## 状态\n\n- 下单后待支付 [来源: m_0123456789]\n\n## 退款\n\n- 七天内可退", &[], &[], "dream:dr_a", Some("dr_a"), Some("订单怎么流转？"), Some("架构")).unwrap();
        assert!(p.refreshed_at.is_some() && p.sources == vec!["m_0123456789".to_string()]);
        // 没人工改过：直接按小节改，没变的小节一个字不动
        let c = edit_section(&conn, &p, "退款", "- 十五天内可退 [来源: m_abcdefabcd]", &[], "dream:dr_a", Some("dr_a")).unwrap();
        assert!(c.applied);
        let now = vault::read(&p.file_path).unwrap();
        assert!(now.contains("十五天内可退") && now.contains("- 下单后待支付 [来源: m_0123456789]"));
        assert!(now.contains("question: \"订单怎么流转？\""), "问题保留");
        // 人工改过之后：块外的不改（生成提议），新加的小节进新的 Dreaming 块
        let human = format!("{}\n人工补充一句\n", now);
        save_page(&conn, &p.page_id, &human, None).unwrap();
        let p = get(&conn, &p.page_id).unwrap().unwrap();
        assert!(p.human_edited);
        let c = edit_section(&conn, &p, "状态", "- 下单后待支付，30 分钟不付自动取消", &[], "dream:dr_b", Some("dr_b")).unwrap();
        assert!(!c.applied && c.after.contains("30 分钟"), "人工段落只出提议");
        assert_eq!(vault::read(&p.file_path).unwrap(), human, "没写文件");
        let c = add_section(&conn, &p, "发货", "- 付款后 48 小时内发货", &[], "dream:dr_b", Some("dr_b")).unwrap();
        assert!(c.applied && c.after.contains(&format!("{DREAM_START}\n## 发货")));
        let p = get(&conn, &p.page_id).unwrap().unwrap();
        let c = edit_section(&conn, &p, "发货", "- 付款后 24 小时内发货", &[], "dream:dr_b", Some("dr_b")).unwrap();
        assert!(c.applied, "Dreaming 块里的直接改");
        let (c, n) = remove_claim(&conn, &p, "付款后 24 小时内发货", "dream:dr_b", Some("dr_b")).unwrap();
        assert!(c.applied && n == 1);
        let (c, _) = remove_claim(&conn, &p, "人工补充一句", "dream:dr_b", Some("dr_b")).unwrap();
        assert!(!c.applied, "人工写的句子不直接删");
        assert!(remove_claim(&conn, &p, "页面里没有的话", "dream:dr_b", Some("dr_b")).is_err());
        // 历史：每次写都留版本，能恢复
        let vs = versions(&conn, &p.page_id);
        assert!(vs.len() >= 4, "{vs:?}");
        let first = vs.last().unwrap()["version"].as_i64().unwrap();
        restore_version(&conn, &p.page_id, first).unwrap();
        assert!(vault::read(&p.file_path).unwrap().contains("七天内可退"));
    }

    #[test]
    fn metadata_only_diff_is_not_substantive_and_noop_edit_is_unchanged() {
        let before = "---\ntitle: \"测试\"\nspace: \"sp\"\nupdated_at: 2026-12-11T10:02:40+08:00\nrefreshed_at: 2026-12-11T10:02:37+08:00\ndream_run_id: \"dr_old\"\nsources: [\"m_1\"]\ntags: []\n---\n\n## 规则\n\n保持不变\n";
        let only_meta = "---\ntitle: \"测试\"\nspace: \"sp\"\nupdated_at: 2026-12-11T13:22:19+08:00\nrefreshed_at: 2026-12-11T13:22:19+08:00\ndream_run_id: \"dr_new\"\nsources: [\"m_1\"]\ntags: []\n---\n\n## 规则\n\n保持不变\n";
        let real_edit = "---\ntitle: \"测试\"\nspace: \"sp\"\nupdated_at: 2026-12-11T13:22:19+08:00\nrefreshed_at: 2026-12-11T13:22:19+08:00\ndream_run_id: \"dr_new\"\nsources: [\"m_1\"]\ntags: []\n---\n\n## 规则\n\n正文已更新\n";
        assert!(!has_substantive_change(before, only_meta));
        assert!(has_substantive_change(before, real_edit));
        assert_eq!(strip_volatile_frontmatter(before), strip_volatile_frontmatter(only_meta));
        assert!(!strip_volatile_frontmatter(real_edit).contains("updated_at:"));
        assert!(!strip_volatile_frontmatter(real_edit).contains("dream_run_id:"));

        let conn = store::test_conn();
        if !sandbox_space(&conn, "wnoop") {
            return;
        }
        let (p, _, _) = write_page(&conn, "wnoop", "细节", "## 第一节\n\n原样正文", &[], &[], "human", None, Some("细节是什么？"), None).unwrap();
        let noop = edit_section(&conn, &p, "第一节", "原样正文", &[], "dream:dr_1", Some("dr_1")).unwrap();
        assert!(noop.unchanged && !noop.applied, "正文未变应标记 unchanged 且不写盘");
        let real = edit_section(&conn, &p, "第一节", "更新后的正文", &[], "dream:dr_2", Some("dr_2")).unwrap();
        assert!(!real.unchanged && !real.applied, "人工段落有实质变化时生成提议");
        assert!(!real.after.contains("dream_run_id: \"dr_2\""), "提议不应把新 dream_run_id 混进 Diff");
    }

    #[test]
    fn rebase_edit_merges_when_other_sections_changed_and_blocks_same_section_conflict() {
        let before = "---\ntitle: \"会话源接入\"\nspace: \"mnemo\"\nupdated_at: 2026-12-11T10:00:00+08:00\nsources: [\"m_1\"]\ntags: [\"接入\"]\n---\n\n## 目录范围 Scope 统一\n\n旧规则 [来源: m_1]\n";
        let after = "---\ntitle: \"会话源接入\"\nspace: \"mnemo\"\nupdated_at: 2026-12-11T10:00:00+08:00\nsources: [\"m_1\", \"m_2\"]\ntags: [\"接入\"]\n---\n\n## 目录范围 Scope 统一\n\n新规则 [来源: m_1] [来源: m_2]\n";
        // 情况 1：页面后来追加了另一个 Dreaming 小节，目标小节本身没变 -> 安全合入并保留新增小节
        let current_other_added = "---\ntitle: \"会话源接入\"\nspace: \"mnemo\"\nupdated_at: 2026-12-11T13:22:15+08:00\ndream_run_id: \"dr_1\"\nsources: [\"m_1\", \"m_3\"]\ntags: [\"接入\"]\n---\n\n## 目录范围 Scope 统一\n\n旧规则 [来源: m_1]\n\n<!-- mnemo:dream:start -->\n## 新增的另一节\n\n不能被覆盖 [来源: m_3]\n<!-- mnemo:dream:end -->\n";
        let merged = rebase_edit(before, after, current_other_added, false).unwrap();
        assert!(merged.contains("新规则 [来源: m_1] [来源: m_2]"), "{merged}");
        assert!(merged.contains("不能被覆盖 [来源: m_3]"), "其他小节的新增内容必须保留：{merged}");
        assert!(merged.contains("\"m_2\"") && merged.contains("\"m_3\""), "双方 sources 应合并：{merged}");

        // 情况 2：目标小节本身也被人工改过了 -> 拒绝自动合并
        let current_same_edited = "---\ntitle: \"会话源接入\"\nspace: \"mnemo\"\nupdated_at: 2026-12-11T13:25:00+08:00\nsources: [\"m_1\"]\ntags: [\"接入\"]\n---\n\n## 目录范围 Scope 统一\n\n人工刚改过的版本\n";
        assert!(rebase_edit(before, after, current_same_edited, false).is_err());
    }
}
