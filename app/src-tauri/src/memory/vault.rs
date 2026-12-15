//! Vault：`~/.mnemo/vault/`（可在设置里改）存 Markdown 真身，SQLite 存账本与索引。
//!
//! ```text
//! vault/
//! ├─ MEMORY.md                     全局常驻快照（Dreaming 维护，<= 200 行）
//! ├─ identity/USER.md IDENTITY.md SOUL.md
//! ├─ rules/AGENTS.md  rules/spaces/<space>.md
//! ├─ daily/YYYY-MM-DD.md           每日笔记
//! └─ spaces/<space>/MEMORY.md  wiki/<slug>.md
//! ```
//!
//! - 智忆写文件前先在 `vault_file` 记下内容哈希，文件监听看到哈希一样就知道是自己写的，跳过（防死循环）；
//! - 用户在外部编辑器（含 Obsidian）改了文件：按路径分发 —— 每日笔记重新解析并同步人工内容，
//!   身份 / 规则重新编译下发受控块，Wiki 更新索引与双链并标记人工修订；
//! - 启动时全量比对一次哈希，补上智忆没运行时的外部修改。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::store;
use crate::retrieval::{journal, text};
use crate::sync_utils::MutexExt;

pub fn default_root() -> PathBuf {
    crate::config::get_app_config_dir().join("vault")
}

/// 当前 Vault 目录
pub fn root() -> PathBuf {
    match crate::settings::load().memory.vault_dir {
        Some(d) => crate::settings::expand_home(&d),
        None => default_root(),
    }
}

pub fn hash(content: &str) -> String {
    text::sha16(content)
}

/// 相对 Vault 的路径（统一用 `/`）
pub fn rel_of(path: &Path) -> Option<String> {
    let root = root();
    // FSEvents 报的是真实路径（/tmp → /private/tmp），两种都试
    let rel = match path.strip_prefix(&root) {
        Ok(r) => r.to_path_buf(),
        Err(_) => {
            let canon = std::fs::canonicalize(&root).ok()?;
            path.strip_prefix(&canon).ok()?.to_path_buf()
        }
    };
    let s = rel.to_string_lossy().replace('\\', "/");
    (!s.is_empty()).then_some(s)
}

/// 校验相对路径是否安全地留在 Vault 内（不允许绝对路径、盘符、父目录 `..` 或反斜杠穿越）
pub fn is_safe_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\\') {
        return false;
    }
    let mut has_normal = false;
    for c in Path::new(rel).components() {
        match c {
            std::path::Component::Normal(_) => has_normal = true,
            std::path::Component::CurDir => {}
            _ => return false,
        }
    }
    has_normal
}

/// 单测里要真写文件的：只在 Vault 落在临时目录里时才跑（`MNEMO_DATA_DIR=$(mktemp -d) cargo test`），绝不碰真实的 ~/.mnemo
#[cfg(test)]
pub fn sandboxed() -> bool {
    let root = root();
    let tmp = std::env::temp_dir();
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    root.starts_with(&tmp) || root.starts_with("/tmp") || root.starts_with("/private") || canon(&root).starts_with(canon(&tmp))
}

pub fn abs(rel: &str) -> PathBuf {
    root().join(rel)
}

pub fn read(rel: &str) -> Option<String> {
    if !is_safe_rel(rel) {
        return None;
    }
    let path = abs(rel);
    if let (Ok(root_canon), Ok(path_canon)) = (std::fs::canonicalize(root()), std::fs::canonicalize(&path)) {
        if !path_canon.starts_with(&root_canon) {
            return None;
        }
    }
    std::fs::read_to_string(path).ok()
}

fn record(conn: &Connection, rel: &str, h: &str, by: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO vault_file (rel_path, file_hash, written_by, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(rel_path) DO UPDATE SET file_hash = excluded.file_hash, written_by = excluded.written_by, updated_at = excluded.updated_at",
        params![rel, h, by, journal::now_ms()],
    )?;
    Ok(())
}

pub fn known_hash(conn: &Connection, rel: &str) -> Option<(String, String)> {
    conn.query_row("SELECT file_hash, written_by FROM vault_file WHERE rel_path = ?1", [rel], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
}

/// 智忆写文件：先登记哈希再落盘（原子替换）。`by`：mnemo / human / dream:<id> / agent:<name>
pub fn write(conn: &Connection, rel: &str, content: &str, by: &str) -> Result<PathBuf, String> {
    if !is_safe_rel(rel) {
        return Err(format!("Vault 路径不合法：{rel}"));
    }
    let path = abs(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建目录失败：{e}"))?;
    }
    record(conn, rel, &hash(content), by).map_err(|e| e.to_string())?;
    crate::config::atomic_write(&path, content.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    Ok(path)
}

/// 删除 Vault 里的文件（回滚、删 Wiki 页）
pub fn remove(conn: &Connection, rel: &str) -> Result<(), String> {
    if !is_safe_rel(rel) {
        return Err(format!("Vault 路径不合法：{rel}"));
    }
    let path = abs(rel);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除 {} 失败：{e}", path.display()))?;
    }
    conn.execute("DELETE FROM vault_file WHERE rel_path = ?1", [rel]).map_err(|e| e.to_string())?;
    Ok(())
}

/// 建好目录骨架，缺的身份 / 规则文件放模板，缺的全局 MEMORY.md 放空模板
pub fn init() -> Result<PathBuf, String> {
    let root = root();
    for d in ["identity", "rules/spaces", "daily", "spaces"] {
        std::fs::create_dir_all(root.join(d)).map_err(|e| format!("初始化 Vault 失败（{}）：{e}", root.display()))?;
    }
    let conn = store::open()?;
    for (rel, content) in super::profile::templates() {
        if !abs(rel).exists() {
            write(&conn, rel, content, "mnemo")?;
        }
    }
    if !abs("MEMORY.md").exists() {
        write(&conn, "MEMORY.md", MEMORY_TEMPLATE, "mnemo")?;
    }
    if !abs("README.md").exists() {
        write(&conn, "README.md", README, "mnemo")?;
    }
    Ok(root)
}

pub const MEMORY_TEMPLATE: &str = "# MEMORY\n\n> 全局常驻快照：只留最新、最干净、已核验的结论（<= 200 行）。由离线 Dreaming 维护，也可以手改。\n";

const README: &str = "# 智忆 Vault\n\n这是智忆（Mnemo）的 Markdown 真身目录，可以直接用 Obsidian 打开。\n\n\
- `identity/`：USER（主角）、IDENTITY（身份）、SOUL（人设与准则）\n\
- `rules/`：AGENTS（全局规则）、`spaces/<空间>.md`（空间规则）\n\
- `daily/`：每日笔记（按主题分段；机器只在末尾追加，人可以自由改）\n\
- `spaces/<空间>/`：空间的 MEMORY.md、`wiki/` 问题页（可以分一层文件夹）\n\
- `MEMORY.md`：全局常驻快照\n\n改了文件智忆会自动同步进数据库。\n";

// ─── 外部修改 ────────────────────────────────────────────────────────────────

/// 一个文件变了（不是智忆自己写的）：按路径分发处理。返回处理结果说明
pub fn on_changed(rel: &str) -> Result<Option<String>, String> {
    let path = abs(rel);
    let conn = store::open()?;
    if !path.exists() {
        // 删除：Wiki 页去掉索引；每日笔记整天删掉按「删除了所有人工内容 / 提取」处理
        let known = known_hash(&conn, rel);
        if known.is_none() {
            return Ok(None);
        }
        conn.execute("DELETE FROM vault_file WHERE rel_path = ?1", [rel]).map_err(|e| e.to_string())?;
        if rel.starts_with("spaces/") && rel.contains("/wiki/") {
            super::wiki::record_dream_removals(&conn, rel, "");
            super::wiki::forget_file(&conn, rel)?;
            return Ok(Some(format!("Wiki 页已删除：{rel}")));
        }
        if let Some(date) = daily_date(rel) {
            super::notes::reindex(&conn, &date, "")?;
            return Ok(Some(format!("每日笔记已删除：{date}")));
        }
        return Ok(None);
    }
    if !rel.ends_with(".md") {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let h = hash(&content);
    if known_hash(&conn, rel).is_some_and(|(k, _)| k == h) {
        return Ok(None);
    }
    record(&conn, rel, &h, "external").map_err(|e| e.to_string())?;
    if let Some(date) = daily_date(rel) {
        let st = super::notes::reindex(&conn, &date, &content)?;
        return Ok(Some(format!("每日笔记 {date}：{st}")));
    }
    if rel.starts_with("identity/") || rel.starts_with("rules/") {
        let n = super::profile::resync_enabled();
        return Ok(Some(format!("身份与规则已更新，重新下发 {n} 个 Agent")));
    }
    if rel.starts_with("spaces/") && rel.contains("/wiki/") {
        let removed = super::wiki::record_dream_removals(&conn, rel, &content);
        super::wiki::reindex_file(&conn, rel, &content, true)?;
        super::wiki::record_external(&conn, rel, &content);
        return Ok(Some(if removed > 0 { format!("Wiki 已更新：{rel}（删掉了 {removed} 行 Dreaming 写的内容，已记录）") } else { format!("Wiki 已更新：{rel}") }));
    }
    Ok(None)
}

pub fn daily_date(rel: &str) -> Option<String> {
    let name = rel.strip_prefix("daily/")?.strip_suffix(".md")?;
    chrono::NaiveDate::parse_from_str(name, "%Y-%m-%d").ok().map(|d| d.format("%Y-%m-%d").to_string())
}

fn md_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() && depth < 6 {
            md_files(&p, out, depth + 1);
        } else if name.ends_with(".md") {
            out.push(p);
        }
    }
}

/// 全量比对（启动、换了 Vault 目录后）：外部改过的文件逐个处理
pub fn rescan() -> Result<Value, String> {
    let root = root();
    let mut files = Vec::new();
    md_files(&root, &mut files, 0);
    let mut changed = Vec::new();
    for f in files {
        let Some(rel) = rel_of(&f) else { continue };
        match on_changed(&rel) {
            Ok(Some(msg)) => changed.push(msg),
            Ok(None) => {}
            Err(e) => log::warn!("Vault 同步 {rel} 失败：{e}"),
        }
    }
    // 数据库里记着、文件已经没了的
    let conn = store::open()?;
    let known: Vec<String> = {
        let mut stmt = conn.prepare("SELECT rel_path FROM vault_file").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for rel in known.into_iter().filter(|r| !abs(r).exists()) {
        if let Ok(Some(msg)) = on_changed(&rel) {
            changed.push(msg);
        }
    }
    super::wiki::reindex_all(&conn)?;
    match super::notes_index::backfill(&conn) {
        Ok(n) if n > 0 => log::info!("笔记索引补齐 {n} 个文件"),
        Ok(_) => {}
        Err(e) => log::warn!("笔记索引补齐失败：{e}"),
    }
    Ok(json!({ "root": root, "changed": changed }))
}

// ─── 文件监听 ────────────────────────────────────────────────────────────────

/// 监听代号：换目录时加一，旧的监听线程自己退出
static WATCH_GEN: AtomicU64 = AtomicU64::new(0);
static WATCH_STATE: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({ "watching": false })));
static RECENT: LazyLock<Mutex<Vec<Value>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn watch_status() -> Value {
    let mut v = WATCH_STATE.lock_recover().clone();
    v["recent"] = json!(RECENT.lock_recover().clone());
    v["root"] = json!(root());
    v
}

fn note_recent(path: &str, msg: String) {
    let mut r = RECENT.lock_recover();
    r.insert(0, json!({ "at": journal::now_ms(), "path": path, "message": msg }));
    r.truncate(20);
}

/// 启动（或重启）文件监听：变化攒 1.5 秒再处理（编辑器保存常常连写几次）
pub fn start_watcher() {
    use notify::{RecursiveMode, Watcher};
    let gen = WATCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let root = match init() {
            Ok(r) => r,
            Err(e) => {
                *WATCH_STATE.lock_recover() = json!({ "watching": false, "error": e });
                return;
            }
        };
        if let Err(e) = rescan() {
            log::warn!("Vault 启动比对失败：{e}");
        }
        let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = match notify::recommended_watcher(tx) {
            Ok(w) => w,
            Err(e) => {
                *WATCH_STATE.lock_recover() = json!({ "watching": false, "error": e.to_string() });
                return;
            }
        };
        if let Err(e) = watcher.watch(&root, RecursiveMode::Recursive) {
            *WATCH_STATE.lock_recover() = json!({ "watching": false, "error": e.to_string() });
            return;
        }
        *WATCH_STATE.lock_recover() = json!({ "watching": true, "since": journal::now_ms() });
        let mut pending: std::collections::BTreeSet<String> = Default::default();
        loop {
            if WATCH_GEN.load(Ordering::SeqCst) != gen {
                return;
            }
            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(Ok(ev)) => {
                    for p in ev.paths {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if name.ends_with(".md") && !name.starts_with('.') {
                            if let Some(rel) = rel_of(&p) {
                                pending.insert(rel);
                            }
                        }
                    }
                }
                Ok(Err(e)) => log::warn!("Vault 监听出错：{e}"),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    for rel in std::mem::take(&mut pending) {
                        match on_changed(&rel) {
                            Ok(Some(msg)) => note_recent(&rel, msg),
                            Ok(None) => {}
                            Err(e) => note_recent(&rel, format!("同步失败：{e}")),
                        }
                    }
                }
                Err(_) => return,
            }
        }
    });
}

fn copy_missing(from: &Path, to: &Path) -> std::io::Result<usize> {
    let mut n = 0;
    if !from.is_dir() {
        return Ok(0);
    }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let src = e.path();
        let dst = to.join(e.file_name());
        if src.is_dir() {
            n += copy_missing(&src, &dst)?;
        } else if !dst.exists() {
            std::fs::copy(&src, &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

/// 设置里换了 Vault 目录：旧目录的文件复制过去（新目录里已有同名文件的以新目录为准），旧目录保留不删
pub fn relocate(dir: Option<String>) -> Result<Value, String> {
    let old = root();
    let mut s = crate::settings::load();
    let new = match &dir {
        Some(d) => crate::settings::expand_home(d),
        None => default_root(),
    };
    std::fs::create_dir_all(&new).map_err(|e| format!("目录不可用：{e}"))?;
    let copied = if old != new { copy_missing(&old, &new).map_err(|e| format!("复制旧 Vault 失败：{e}"))? } else { 0 };
    s.memory.vault_dir = dir;
    crate::settings::save(s)?;
    let conn = store::open()?;
    // 哈希记录对应旧目录：清掉，新目录全量比对（复制过来的文件哈希和记录一致的不会重复处理，因为记录已清空会全部重新解析，结果幂等）
    conn.execute("DELETE FROM vault_file", []).map_err(|e| e.to_string())?;
    start_watcher();
    Ok(json!({ "root": new, "copied": copied, "previous": old }))
}
