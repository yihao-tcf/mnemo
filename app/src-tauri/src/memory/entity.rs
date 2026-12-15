//! 规则抽实体（08 第七节第 2 项）：写入时从标题、描述、正文里抽，存 `memory_entity`；检索时抽查询里的实体，
//! 找共享实体的记忆作为一路加入 RRF。不用模型。
//!
//! 种类：`path`（多段路径）、`file`（文件名）、`symbol`（`mod::fn`、CamelCase、snake_case、反引号里的标识）、
//! `config`（点分配置键、全大写常量 / 环境变量）、`error`（报错码）、`domain`（域名）、`agent`（Agent 名）、`project`（项目 / 空间名）。
//! 统一转小写比较。

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{params, Connection};

use super::store::MemoryItem;

/// 一条记忆最多存多少个实体
const MAX_PER_ITEM: usize = 40;

/// 文件扩展名（判断「像文件名」）
const FILE_EXTS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "md", "mdx", "json", "jsonl", "toml", "yaml", "yml", "sh", "zsh", "sql", "css", "scss",
    "less", "html", "vue", "svelte", "c", "h", "cc", "cpp", "hpp", "m", "mm", "rb", "php", "lock", "txt", "env", "plist", "xml", "gradle", "ini", "conf", "cfg", "db", "log",
    "csv", "proto", "graphql", "dart", "lua", "ps1", "bat", "dockerfile", "tf", "wasm", "pen",
    "doc", "docx", "pdf", "xls", "xlsx", "ppt", "pptx", "rtf", "drawio", "fig",
];
/// 域名后缀
const TLDS: &[&str] = &["com", "io", "dev", "org", "net", "cn", "ai", "app", "sh", "co", "me", "so", "xyz", "cloud", "tech"];

/// Agent 名：(写法, 统一 ID)。按小写整词匹配
const AGENTS: &[(&str, &str)] = &[
    ("claude code", "claude"),
    ("claude", "claude"),
    ("codex", "codex"),
    ("cursor", "cursor"),
    ("copilot", "copilot"),
    ("gemini", "gemini"),
    ("antigravity", "agy"),
    ("qwen code", "qwen"),
    ("qwen", "qwen"),
    ("kimi", "kimi"),
    ("kiro", "kiro"),
    ("cline", "cline"),
    ("opencode", "opencode"),
    ("codebuddy", "codebuddy"),
    ("workbuddy", "workbuddy"),
    ("trae", "trae"),
    ("qoder", "qoder"),
    ("droid", "droid"),
    ("iflow", "iflow"),
    ("hermes", "hermes"),
    ("octop", "octop"),
    ("muse", "muse"),
    ("windsurf", "windsurf"),
    ("openclaw", "openclaw"),
    ("minimax", "mcode"),
    ("deepseek", "deepseek"),
    ("grok", "grok"),
    ("zcode", "zcode"),
];

/// 多段路径：目录段只认 ASCII（中文句子里的「在docs/…」不会把「在」带进来），文件名段可以有中文但必须以扩展名结尾
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:~|\.{1,2})?/?(?:[A-Za-z0-9_\-.@]+/)+[\p{L}\p{N}_\-.@]*?\.[A-Za-z][A-Za-z0-9]{0,9}|(?:~|\.{1,2})?/?(?:[A-Za-z0-9_\-.@]+/){2,}[A-Za-z0-9_\-.@]+").unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://([A-Za-z0-9.\-]+)[^\s)>\]]*").unwrap());
static BACKTICK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]{2,80})`").unwrap());
/// ASCII 片段：中文字符天然是分隔（「改了INDEX_VERSION导致」能抽出 INDEX_VERSION）
static RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_][A-Za-z0-9_:.\-]*").unwrap());
static UPPER_SNAKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+$").unwrap());
static CAMEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]*)+$").unwrap());
static LOWER_CAMEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(?:[A-Z][a-z0-9]*)+$").unwrap());
static SNAKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(?:_[a-z0-9]+)+$").unwrap());
static PATHSYM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)+$").unwrap());
static DOTTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)+$").unwrap());
static ERR_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:E[A-Z]{3,}|E\d{4}|ERR_[A-Z0-9_]+)$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entity {
    pub entity: String,
    pub kind: &'static str,
}

fn ext_of(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_lowercase())
}

fn is_file_name(name: &str) -> bool {
    let Some(ext) = ext_of(name) else { return false };
    let stem = &name[..name.len() - ext.len() - 1];
    !stem.is_empty() && FILE_EXTS.contains(&ext.as_str())
}

fn is_domain(s: &str) -> bool {
    let lower = s.to_lowercase();
    let parts: Vec<&str> = lower.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && TLDS.contains(parts.last().unwrap_or(&""))
}

/// 一个 ASCII 片段是什么实体（不是就 None）
fn classify(run: &str, in_backtick: bool) -> Option<Entity> {
    let t = run.trim_matches(|c: char| matches!(c, '.' | ':' | '-' | '_'));
    if t.chars().count() < 2 || t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') {
        return None;
    }
    let lower = t.to_lowercase();
    let e = |kind: &'static str| Some(Entity { entity: lower.clone(), kind });
    if PATHSYM.is_match(t) {
        return e("symbol");
    }
    if ERR_CODE.is_match(t) {
        return e("error");
    }
    if UPPER_SNAKE.is_match(t) {
        return e("config");
    }
    if is_file_name(t) {
        return e("file");
    }
    if is_domain(t) {
        return e("domain");
    }
    if DOTTED.is_match(t) {
        let segs: Vec<&str> = t.split('.').collect();
        let rich = t.contains('_') || segs.iter().any(|s| LOWER_CAMEL.is_match(s)) || segs.len() >= 3;
        if rich && segs.iter().all(|s| s.len() >= 2) {
            return e("config");
        }
        return None;
    }
    if CAMEL.is_match(t) || (SNAKE.is_match(t) && t.len() >= 5) {
        return e("symbol");
    }
    if LOWER_CAMEL.is_match(t) {
        return e("config");
    }
    // 反引号里的单个标识（`layer`、`trust`）：代码里的名字
    if in_backtick && t.len() >= 3 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return e("symbol");
    }
    None
}

/// 路径规范化：去掉开头的 `./`、`~/`、`/`，转小写
pub fn norm_path(p: &str) -> String {
    let p = p.trim().trim_end_matches(['.', ',', ';', ':', ')', '）', '。', '，']);
    let p = p.strip_prefix("~/").or_else(|| p.strip_prefix("./")).unwrap_or(p);
    p.trim_start_matches('/').to_lowercase()
}

fn word_match(hay: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(i) = hay[start..].find(word) {
        let a = start + i;
        let b = a + word.len();
        let before = hay[..a].chars().next_back();
        let after = hay[b..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
        if edge(before) && edge(after) {
            return true;
        }
        start = b;
    }
    false
}

/// 从一段文字里抽实体（去重、稳定排序）
pub fn extract(text: &str) -> Vec<Entity> {
    let mut out: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut add = |entity: String, kind: &'static str| {
        if entity.chars().count() >= 2 && entity.len() <= 160 {
            out.entry(entity).or_insert(kind);
        }
    };
    // URL：取域名，URL 本身从文字里抹掉（不再当路径抽）
    let mut rest = text.to_string();
    for c in URL.captures_iter(text) {
        if let Some(h) = c.get(1) {
            let host = h.as_str().trim_start_matches("www.").to_lowercase();
            if is_domain(&host) || host.contains('.') {
                add(host, "domain");
            }
        }
    }
    rest = URL.replace_all(&rest, " ").into_owned();
    for m in PATH.find_iter(&rest) {
        let raw = m.as_str();
        // 「12/03」「and/or」这种：最后一段要像文件名，或者至少三段
        let last = raw.rsplit('/').next().unwrap_or("");
        let segs = raw.trim_start_matches(['~', '.', '/']).split('/').filter(|s| !s.is_empty()).count();
        if !(is_file_name(last) || segs >= 3 || raw.starts_with("~/")) {
            continue;
        }
        if raw.split('/').all(|s| s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')) {
            continue;
        }
        let p = norm_path(raw);
        if p.is_empty() {
            continue;
        }
        if is_file_name(last) {
            add(last.to_lowercase(), "file");
        }
        add(p, "path");
    }
    for c in BACKTICK.captures_iter(&rest) {
        let inner = c[1].trim();
        if inner.starts_with('-') || inner.contains(' ') {
            continue;
        }
        let inner = inner.trim_end_matches("()");
        if let Some(e) = classify(inner, true) {
            add(e.entity, e.kind);
        }
    }
    for m in RUN.find_iter(&rest) {
        // 路径里的片段已经抽过（`src/memory/store.rs` 里的 `store.rs`），这里只看独立出现的
        let s = m.start();
        let prev = rest[..s].chars().next_back();
        let next = rest[m.end()..].chars().next();
        if prev == Some('/') || next == Some('/') || (prev == Some('-') && rest[..s].ends_with("--")) {
            continue;
        }
        if let Some(e) = classify(m.as_str(), false) {
            add(e.entity, e.kind);
        }
    }
    let lower = text.to_lowercase();
    for (w, id) in AGENTS {
        if word_match(&lower, w) {
            add((*id).to_string(), "agent");
        }
    }
    let mut v: Vec<Entity> = out.into_iter().map(|(entity, kind)| Entity { entity, kind }).collect();
    v.truncate(MAX_PER_ITEM);
    v
}

/// 一条记忆的实体：标题 + 描述 + 正文，加上项目名、空间名
pub fn of_item(conn: &Connection, m: &MemoryItem) -> Vec<Entity> {
    let mut v = extract(&format!("{}\n{}\n{}", m.title, m.description, m.body));
    let mut have: HashSet<String> = v.iter().map(|e| e.entity.clone()).collect();
    if let Some(dir) = m.project_dir.as_deref() {
        if let Some(name) = dir.trim_end_matches('/').rsplit('/').next().filter(|n| n.len() >= 2) {
            let n = name.to_lowercase();
            if have.insert(n.clone()) {
                v.push(Entity { entity: n, kind: "project" });
            }
        }
    }
    if let Some(sp) = m.space_id.as_deref() {
        let name: Option<String> = conn.query_row("SELECT name FROM memory_space WHERE space_id = ?1", [sp], |r| r.get(0)).ok();
        if let Some(n) = name.map(|n| n.trim().to_lowercase()).filter(|n| n.chars().count() >= 2) {
            if have.insert(n.clone()) {
                v.push(Entity { entity: n, kind: "project" });
            }
        }
    }
    v
}

/// 写入 / 保存后同步实体表
pub fn sync(conn: &Connection, m: &MemoryItem) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM memory_entity WHERE memory_id = ?1", [&m.memory_id])?;
    let mut stmt = conn.prepare_cached("INSERT OR IGNORE INTO memory_entity (memory_id, entity, kind) VALUES (?1, ?2, ?3)")?;
    for e in of_item(conn, m) {
        stmt.execute(params![m.memory_id, e.entity, e.kind])?;
    }
    Ok(())
}

/// 已有数据补抽实体（升级后后台跑一次）
pub fn backfill(conn: &Connection) -> Result<usize, String> {
    const KEY: &str = "entity_backfill_v1";
    if super::usage::meta_get(conn, KEY).is_some() {
        return Ok(0);
    }
    let ids: Vec<String> = conn
        .prepare("SELECT memory_id FROM memory_item WHERE memory_id NOT IN (SELECT DISTINCT memory_id FROM memory_entity)")
        .and_then(|mut s| s.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()))
        .map_err(|e| e.to_string())?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut n = 0;
    for id in &ids {
        if let Some(m) = super::store::get(&tx, id)? {
            sync(&tx, &m).map_err(|e| e.to_string())?;
            n += 1;
        }
    }
    super::usage::meta_set(&tx, KEY, &crate::retrieval::journal::now_ms().to_string());
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// 已知的项目 / 空间名（查询里出现就算实体）
fn known_projects(conn: &Connection) -> Vec<String> {
    let mut out: Vec<String> = conn
        .prepare("SELECT DISTINCT entity FROM memory_entity WHERE kind = 'project'")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    out.retain(|n| n.chars().count() >= 3);
    out
}

/// 查询里的实体（检索用）：同样的规则，再加上已知的项目 / 空间名
pub fn of_query(conn: &Connection, query: &str) -> Vec<String> {
    let mut v: Vec<String> = extract(query).into_iter().map(|e| e.entity).collect();
    let lower = query.to_lowercase();
    for p in known_projects(conn) {
        let hit = if p.is_ascii() { word_match(&lower, &p) } else { lower.contains(&p) };
        if hit && !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

/// 一组记忆各自的实体（集合）
pub fn sets_of(conn: &Connection, ids: &[String]) -> std::collections::HashMap<String, HashSet<String>> {
    let mut out: std::collections::HashMap<String, HashSet<String>> = std::collections::HashMap::new();
    if ids.is_empty() {
        return out;
    }
    let Ok(mut stmt) = conn.prepare_cached("SELECT entity FROM memory_entity WHERE memory_id = ?1") else { return out };
    for id in ids {
        let set: HashSet<String> = stmt.query_map([id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default();
        out.insert(id.clone(), set);
    }
    out
}

/// 共享这些实体的记忆：(记忆 ID, 共享个数)，按个数降序
pub fn sharing(conn: &Connection, entities: &[String], limit: usize) -> Vec<(String, usize)> {
    if entities.is_empty() {
        return Vec::new();
    }
    let marks = vec!["?"; entities.len()].join(",");
    let sql = format!("SELECT memory_id, COUNT(*) AS n FROM memory_entity WHERE entity IN ({marks}) GROUP BY memory_id ORDER BY n DESC, memory_id LIMIT {limit}");
    let args: Vec<&dyn rusqlite::ToSql> = entities.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    conn.prepare(&sql)
        .and_then(|mut s| s.query_map(args.as_slice(), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default()
}

/// 检索的实体路线：共享这些实体的记忆，按共享实体的稀有度（idf）之和排序。
/// 出现在太多记忆里的实体（项目名之类，超过 5% 且多于 30 条）不算，免得一路候选全是同分的
pub fn sharing_live(conn: &Connection, entities: &[String], limit: usize, include_inactive: bool, include_archived: bool) -> Vec<String> {
    if entities.is_empty() || limit == 0 {
        return Vec::new();
    }
    let total: f64 = conn.query_row("SELECT COUNT(*) FROM memory_item", [], |r| r.get::<_, i64>(0)).unwrap_or(0).max(1) as f64;
    let cap = (total * 0.05).max(30.0);
    let marks = vec!["?"; entities.len()].join(",");
    let args: Vec<&dyn rusqlite::ToSql> = entities.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    let df: Vec<(String, f64)> = conn
        .prepare(&format!("SELECT entity, COUNT(DISTINCT memory_id) FROM memory_entity WHERE entity IN ({marks}) GROUP BY entity"))
        .and_then(|mut s| s.query_map(args.as_slice(), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as f64))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    let idf: std::collections::HashMap<String, f64> = df.into_iter().filter(|(_, n)| *n <= cap).map(|(e, n)| (e, (total / n).ln().max(0.1))).collect();
    if idf.is_empty() {
        return Vec::new();
    }
    let kept: Vec<&String> = idf.keys().collect();
    let marks = vec!["?"; kept.len()].join(",");
    let sql = format!(
        "SELECT e.memory_id, e.entity FROM memory_entity e JOIN memory_item i ON i.memory_id = e.memory_id
         WHERE e.entity IN ({marks}) AND (i.status IN ('active', 'superseded') OR ?{a}) AND (i.archived_at IS NULL OR ?{b})",
        a = kept.len() + 1,
        b = kept.len() + 2
    );
    let mut args: Vec<&dyn rusqlite::ToSql> = kept.iter().map(|s| *s as &dyn rusqlite::ToSql).collect();
    args.push(&include_inactive);
    args.push(&include_archived);
    let rows: Vec<(String, String)> = conn
        .prepare(&sql)
        .and_then(|mut s| s.query_map(args.as_slice(), |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    let mut score: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for (id, e) in rows {
        *score.entry(id).or_default() += idf.get(&e).copied().unwrap_or(0.0);
    }
    let mut v: Vec<(String, f64)> = score.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.into_iter().take(limit).map(|x| x.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<(String, &'static str)> {
        extract(text).into_iter().map(|e| (e.entity, e.kind)).collect()
    }

    fn has(text: &str, entity: &str, kind: &str) -> bool {
        names(text).iter().any(|(e, k)| e == entity && *k == kind)
    }

    #[test]
    fn paths_files_and_chinese_neighbors() {
        let t = "改了app/src-tauri/src/memory/store.rs第 300 行，另见 docs/plans/08-记忆引擎对标补强.md里第七节";
        assert!(has(t, "app/src-tauri/src/memory/store.rs", "path"), "{:?}", names(t));
        assert!(has(t, "store.rs", "file"));
        assert!(has(t, "docs/plans/08-记忆引擎对标补强.md", "path"), "{:?}", names(t));
        assert!(has("配置在 ~/.codex/config.toml", ".codex/config.toml", "path"));
        assert!(has("看 package.json 和 Cargo.toml", "package.json", "file"));
        // 日期、and/or、钩子/MCP 不是路径
        let n = names("12/03 定稿，and/or 都行，钩子/MCP 都要");
        assert!(n.iter().all(|(_, k)| *k != "path"), "{n:?}");
    }

    #[test]
    fn symbols_configs_errors_and_domains() {
        let t = "改了INDEX_VERSION导致重建；gate::corroborate 只看 writer；MemoryItem 加 valid_until，设置 verifyRecentDays 和 retrieval.half_life_days";
        assert!(has(t, "index_version", "config"), "{:?}", names(t));
        assert!(has(t, "gate::corroborate", "symbol"));
        assert!(has(t, "memoryitem", "symbol"));
        assert!(has(t, "valid_until", "symbol"));
        assert!(has(t, "verifyrecentdays", "config"));
        assert!(has(t, "retrieval.half_life_days", "config"));
        assert!(has("构建报错 ERR_OSSL_EVP_UNSUPPORTED，还有 ENOENT 和 E0308", "err_ossl_evp_unsupported", "error"));
        assert!(has("还有 ENOENT 和 E0308", "enoent", "error"));
        assert!(has("还有 ENOENT 和 E0308", "e0308", "error"));
        assert!(has("文档在 https://help.getzep.com/v4/facts 里", "help.getzep.com", "domain"));
        assert!(has("用 `layer` 区分", "layer", "symbol"));
        // CLI 参数、普通英文词、版本号不算
        let n = names("用 `--resume` 恢复，version 1.2.3，the quick fox");
        assert!(n.is_empty(), "{n:?}");
    }

    #[test]
    fn agents_and_query() {
        assert!(has("Claude Code 和 Codex 都接了", "claude", "agent"));
        assert!(has("Claude Code 和 Codex 都接了", "codex", "agent"));
        // 子串不算（「precursor」里的 cursor）
        assert!(!has("a precursor step", "cursor", "agent"));
        let conn = super::super::store::test_conn();
        let m = super::super::store::insert(
            &conn,
            MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: "store.rs 的 COLS".into(), description: "d".into(), project_dir: Some("/w/acme-shop".into()), trust: 0.7, ..Default::default() },
            "t",
        )
        .unwrap();
        let q = of_query(&conn, "acme-shop 里 store.rs 怎么改");
        assert!(q.contains(&"store.rs".to_string()) && q.contains(&"acme-shop".to_string()), "{q:?}");
        let s = sharing(&conn, &q, 10);
        assert_eq!(s.first().map(|x| (x.0.as_str(), x.1)), Some((m.memory_id.as_str(), 2)));
    }
}
