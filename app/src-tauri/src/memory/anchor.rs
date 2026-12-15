//! V0 规则核验（08 第五节第 2 小节）：零 Token，Dreaming 每次运行在扫描时先跑。
//!
//! 从记忆文字里用正则抽「锚点」，逐个对照本机文件系统：
//!
//! | 锚点 | 找不到时 |
//! | --- | --- |
//! | 项目内带扩展名的文件路径、`文件:行号` 超出行数、`docs/…` 的「第 N 节」标题没了、`daily/日期.md#L行` | 标疑似过期（`verify_status = stale`），note 写明缺了哪个 |
//! | 反引号里像代码标识的符号（`mod::fn`、`Type::method`、CamelCase、带括号的函数名）、提交号、`[[…]]` 既不是 Wiki 页也不是记忆标题 | 只在 note 里提示「没搜到」，不改状态 |
//! | CLI 参数、配置值、外部包名、URL、不在项目目录下的绝对路径、`~/…`、没有扩展名的路径（多半是接口路由或简写）、占位符（`xxx`、`yyyy-mm-dd`、`<…>`） | 不查 |
//!
//! 宁可漏标、不要错标：`[[名字]]` 在原生记忆里常是指向另一条记忆的链接（还没写的也会先挂着）；同名文件在项目别处还在的，当成写的是子目录里的相对路径。
//!
//! - 降级不累加：疑似过期只是排序和召回时按「可靠度 − 0.1」算，`trust` 本身不改；锚点恢复、或 V1 / 人工确认过以后不再降；
//! - 不依赖 Git：文件在不在每次直接查文件系统。Git 只补「删了 / 改名成什么」（`git log -M --name-status`）；
//! - 锚点状态记在 `anchors_json`，写的时候不动 `updated_at`（不然每条都会被当成「核验后又改过」重新送模型）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::dream::{is_secret_file, rg_bin, run_cmd, BUILD_OUTPUT_DIRS};
use super::store::{self, MemoryItem};
use super::{connector, entity, space, usage};
use crate::retrieval::{journal, text};

/// 一个项目目录最多索引多少个文件
const INDEX_MAX_FILES: usize = 80_000;
/// 一次运行最多做多少次符号搜索（rg）
const MAX_SYMBOL_SEARCHES: usize = 400;
/// 超过该字节数的文件只用 mtime + size 做指纹，不整份读盘算哈希
const MAX_FP_HASH_BYTES: u64 = 512 * 1024;
/// 首次建指纹基线时，文件修改时间比记忆确认时间晚超过该毫秒数才视为「写入后文件已变更」
const FP_INITIAL_GRACE_MS: i64 = 60_000;
const SKIP_DIRS: [&str; 6] = [".git", "node_modules", "target", ".venv", "__pycache__", ".idea"];

static LINE_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z0-9_\-./~]+\.[A-Za-z][A-Za-z0-9]{0,9})(?::|#L)(\d{1,6})\b").unwrap());
static SECTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"第\s*([一二三四五六七八九十零〇两]{1,3}|\d{1,3})\s*节").unwrap());
static WIKI_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]\|\n]{1,120})(?:\|[^\]\n]*)?\]\]").unwrap());
static DAILY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"daily/(\d{4}-\d{2}-\d{2})\.md(?:#L(\d{1,6}))?").unwrap());
static COMMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:提交|commit)\s*[:：#]?\s*`?([0-9a-f]{7,40})\b").unwrap());
static BACKTICK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]{2,80})`").unwrap());
static PATHSYM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)+)").unwrap());
static CAMEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][a-z0-9]+(?:[A-Z][a-z0-9]*)+$").unwrap());
static IDENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// 多段路径（相对或绝对）
    Path(String),
    /// `文件:行号`
    Line(String, usize),
    /// `docs/…` 文档的「第 N 节」
    Section(String, String),
    Wiki(String),
    /// daily 笔记日期和行号
    Daily(String, Option<usize>),
    Symbol(String),
    Commit(String),
}

impl Anchor {
    pub fn label(&self) -> String {
        match self {
            Anchor::Path(p) => p.clone(),
            Anchor::Line(p, l) => format!("{p}:{l}"),
            Anchor::Section(p, s) => format!("{p} 第{s}节"),
            Anchor::Wiki(t) => format!("[[{t}]]"),
            Anchor::Daily(d, l) => l.map(|l| format!("daily/{d}.md#L{l}")).unwrap_or_else(|| format!("daily/{d}.md")),
            Anchor::Symbol(s) => format!("`{s}`"),
            Anchor::Commit(c) => format!("提交 {c}"),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Anchor::Path(_) => "path",
            Anchor::Line(..) => "line",
            Anchor::Section(..) => "section",
            Anchor::Wiki(_) => "wiki",
            Anchor::Daily(..) => "daily",
            Anchor::Symbol(_) => "symbol",
            Anchor::Commit(_) => "commit",
        }
    }
}

/// 抽锚点（去重，按出现顺序）
pub fn extract(m: &MemoryItem) -> Vec<Anchor> {
    let text = format!("{}\n{}\n{}", m.title, m.description, m.body);
    let mut out: Vec<Anchor> = Vec::new();
    let push = |a: Anchor, out: &mut Vec<Anchor>| {
        if !out.contains(&a) && out.len() < 30 {
            out.push(a);
        }
    };
    let mut line_paths: HashSet<String> = HashSet::new();
    for c in LINE_REF.captures_iter(&text) {
        let p = c[1].to_string();
        if p.starts_with("daily/") || p.starts_with("http") {
            continue;
        }
        if let Ok(l) = c[2].parse::<usize>() {
            line_paths.insert(entity::norm_path(&p));
            push(Anchor::Line(p, l), &mut out);
        }
    }
    let mut docs: Vec<String> = Vec::new();
    for e in entity::extract(&text) {
        if e.kind == "path" && !e.entity.starts_with("daily/") {
            if line_paths.contains(&e.entity) {
                continue;
            }
            if e.entity.starts_with("docs/") && e.entity.ends_with(".md") {
                docs.push(e.entity.clone());
            }
            // 原文里是 `~/…` 的不查（家目录下的配置，不是项目文件）
            let raw_home = text.contains(&format!("~/{}", e.entity)) || text.to_lowercase().contains(&format!("~/{}", e.entity));
            if !raw_home {
                push(Anchor::Path(e.entity), &mut out);
            }
        }
    }
    docs.dedup();
    if docs.len() == 1 {
        for c in SECTION.captures_iter(&text) {
            push(Anchor::Section(docs[0].clone(), c[1].to_string()), &mut out);
        }
    }
    for c in WIKI_LINK.captures_iter(&text) {
        push(Anchor::Wiki(c[1].trim().to_string()), &mut out);
    }
    for c in DAILY.captures_iter(&text) {
        push(Anchor::Daily(c[1].to_string(), c.get(2).and_then(|l| l.as_str().parse().ok())), &mut out);
    }
    for c in COMMIT.captures_iter(&text) {
        push(Anchor::Commit(c[1].to_lowercase()), &mut out);
    }
    // 反引号里的内容：像文件路径（含全行业文档 / 中文文件名）走路径锚点，像代码标识走符号锚点
    for c in BACKTICK.captures_iter(&text) {
        let inner = c[1].trim();
        if inner.starts_with('-') || inner.contains(' ') {
            continue;
        }
        if !inner.starts_with("http") && !inner.starts_with("~/") && !inner.contains("::") && has_extension(inner) && !is_placeholder(inner) {
            if !line_paths.contains(&entity::norm_path(inner)) && !inner.starts_with("daily/") {
                push(Anchor::Path(inner.to_string()), &mut out);
            }
            continue;
        }
        if inner.contains('/') {
            continue;
        }
        let call = inner.strip_suffix("()");
        let name = call.unwrap_or(inner);
        if name.contains("::") || CAMEL.is_match(name) || (call.is_some() && IDENT.is_match(name)) {
            push(Anchor::Symbol(name.to_string()), &mut out);
        }
    }
    for c in PATHSYM.captures_iter(&text) {
        push(Anchor::Symbol(c[1].to_string()), &mut out);
    }
    out
}

/// 一个空间的项目文件索引（相对路径，小写）
#[derive(Default)]
pub struct ProjectIndex {
    pub dirs: Vec<String>,
    files: HashSet<String>,
    /// 出现过的目录相对路径
    folders: HashSet<String>,
    /// 出现过的目录名（任意层）
    folder_names: HashSet<String>,
    /// 文件相对路径 → 所在项目目录
    owner: HashMap<String, usize>,
    /// 出现过的文件名（小写）
    basenames: HashSet<String>,
}

impl ProjectIndex {
    pub fn build(dirs: &[String]) -> Self {
        let mut idx = ProjectIndex { dirs: dirs.iter().filter(|d| Path::new(d).is_dir()).cloned().collect(), ..Default::default() };
        let mut count = 0usize;
        for (di, d) in idx.dirs.clone().iter().enumerate() {
            let root = PathBuf::from(d);
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Ok(ft) = e.file_type() else { continue };
                    let p = e.path();
                    let Ok(rel) = p.strip_prefix(&root) else { continue };
                    let rel = rel.to_string_lossy().replace('\\', "/").to_lowercase();
                    if ft.is_dir() {
                        if SKIP_DIRS.contains(&name.as_str()) || BUILD_OUTPUT_DIRS.contains(&name.as_str()) {
                            continue;
                        }
                        idx.folder_names.insert(name.to_lowercase());
                        idx.folders.insert(rel);
                        stack.push(p);
                    } else {
                        count += 1;
                        if count > INDEX_MAX_FILES {
                            return idx;
                        }
                        idx.owner.entry(rel.clone()).or_insert(di);
                        idx.basenames.insert(name.to_lowercase());
                        idx.files.insert(rel);
                    }
                }
            }
        }
        idx
    }

    /// 路径能不能拼到项目里：(找到的绝对路径, 是不是这个项目的路径)
    ///
    /// - 绝对路径：在某个项目目录下才算项目路径；
    /// - 相对路径：完整匹配，或某个文件以它结尾（写的是子目录里的相对路径）→ 找到；
    ///   找不到时，第一段是项目里出现过的目录名才算「项目路径缺失」，否则当成别处的路径不查。
    pub fn resolve(&self, path: &str) -> (Option<PathBuf>, bool) {
        let p = path.trim();
        let rel = if p.starts_with('/') {
            let lower = p.to_lowercase();
            match self.dirs.iter().find(|d| lower.starts_with(&format!("{}/", d.trim_end_matches('/').to_lowercase()))) {
                Some(d) => lower[d.trim_end_matches('/').len() + 1..].to_string(),
                None => return (None, false),
            }
        } else {
            entity::norm_path(p)
        };
        if rel.is_empty() {
            return (None, false);
        }
        let rel = rel.trim_end_matches('/').to_string();
        if let Some(&di) = self.owner.get(&rel) {
            return (Some(Path::new(&self.dirs[di]).join(&rel)), true);
        }
        if self.folders.contains(&rel) {
            return (self.dirs.first().map(|d| Path::new(d).join(&rel)), true);
        }
        let suffix = format!("/{rel}");
        if let Some(f) = self.files.iter().find(|f| f.ends_with(&suffix)) {
            let di = self.owner.get(f).copied().unwrap_or(0);
            return (Some(Path::new(&self.dirs[di]).join(f)), true);
        }
        if let Some(f) = self.folders.iter().find(|f| f.ends_with(&suffix)) {
            return (self.dirs.first().map(|d| Path::new(d).join(f)), true);
        }
        let first = rel.split('/').next().unwrap_or("");
        let in_project = p.starts_with('/') || self.folder_names.contains(first) || self.files.contains(first);
        (None, in_project)
    }

    /// 项目里有没有这个文件名（任意目录）
    pub fn has_basename(&self, path: &str) -> bool {
        path.rsplit('/').next().is_some_and(|b| !b.is_empty() && self.basenames.contains(&b.to_lowercase()))
    }
}

/// 最后一段有扩展名（`.vue`、`.sql`、`.md`…）：只有这种才可能是文件；没有的多半是接口路由（`auth/oauth2/token`）或简写（`docs/plans/06`）
fn has_extension(path: &str) -> bool {
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    last.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=10).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic()))
}

/// 示例 / 模板路径，不是真文件
fn is_placeholder(path: &str) -> bool {
    let l = path.to_lowercase();
    ["xxx", "yyyy", "mm-dd", "<", ">", "{", "}", "*", "日期", "...", "…", "example", "your-", "foo/", "/foo"].iter().any(|k| l.contains(k))
}

/// 中文数字 / 阿拉伯数字 → 两种写法
fn section_forms(s: &str) -> Vec<String> {
    const ZH: [&str; 21] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十", "十一", "十二", "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十"];
    let n: Option<usize> = s.parse().ok().or_else(|| ZH.iter().position(|z| *z == s.replace('两', "二").replace('〇', "零")));
    match n {
        Some(n) if n < ZH.len() => vec![ZH[n].to_string(), n.to_string()],
        _ => vec![s.to_string()],
    }
}

/// 文档里有没有这一节的标题（「## 七、…」「## 7. …」「第七节」）
fn has_section(content: &str, sec: &str) -> bool {
    let forms = section_forms(sec);
    content.lines().filter(|l| l.trim_start().starts_with('#')).any(|l| {
        let t = l.trim_start().trim_start_matches('#').trim();
        forms.iter().any(|f| t.starts_with(&format!("{f}、")) || t.starts_with(&format!("{f}.")) || t.starts_with(&format!("{f} ")) || t.contains(&format!("第{f}节")))
    })
}

/// 通用工作区文件指纹（覆盖代码、文档、表格、配置等任意文件）
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFp {
    mtime: i64,
    size: u64,
    sha16: Option<String>,
}

impl FileFp {
    fn to_json(&self) -> Value {
        let mut v = json!({ "mtime": self.mtime, "size": self.size });
        if let Some(h) = &self.sha16 {
            v["sha16"] = json!(h);
        }
        v
    }

    fn from_json(v: &Value) -> Option<Self> {
        let mtime = v["mtime"].as_i64()?;
        let size = v["size"].as_u64()?;
        let sha16 = v["sha16"].as_str().map(str::to_string);
        Some(FileFp { mtime, size, sha16 })
    }

    fn changed_from(&self, prev: &FileFp) -> bool {
        match (&self.sha16, &prev.sha16) {
            (Some(a), Some(b)) => a != b,
            _ => self.mtime != prev.mtime || self.size != prev.size,
        }
    }
}

/// 一次核验的共享缓存
pub struct Env {
    indexes: HashMap<String, ProjectIndex>,
    lines: HashMap<PathBuf, Option<usize>>,
    contents: HashMap<PathBuf, Option<String>>,
    fps: HashMap<PathBuf, Option<FileFp>>,
    symbols: HashMap<(String, String), bool>,
    commits: HashMap<(String, String), bool>,
    pub symbol_searches: usize,
    /// 有 Git 的项目里这段时间删掉 / 改名的路径：旧路径 → 新路径（删除时为 None）
    pub moved: HashMap<String, Option<String>>,
    dir_scope: connector::Scope,
}

impl Default for Env {
    fn default() -> Self {
        Self::with_scope(connector::Scope::with(crate::settings::ConnectSettings::default(), None))
    }
}

impl Env {
    pub fn with_scope(dir_scope: connector::Scope) -> Self {
        Env {
            indexes: HashMap::new(),
            lines: HashMap::new(),
            contents: HashMap::new(),
            fps: HashMap::new(),
            symbols: HashMap::new(),
            commits: HashMap::new(),
            symbol_searches: 0,
            moved: HashMap::new(),
            dir_scope,
        }
    }

    fn index(&mut self, conn: &Connection, space_id: Option<&str>) -> Option<&ProjectIndex> {
        let sp = space_id?;
        if !self.indexes.contains_key(sp) {
            let dirs: Vec<String> = space::get(conn, sp)
                .ok()
                .flatten()
                .map(|s| s.project_dirs)
                .unwrap_or_default()
                .into_iter()
                .filter(|d| self.dir_scope.sees(Some(d.as_str())))
                .collect();
            self.indexes.insert(sp.to_string(), ProjectIndex::build(&dirs));
        }
        self.indexes.get(sp).filter(|i| !i.dirs.is_empty())
    }

    fn file_fp(&mut self, p: &Path) -> Option<FileFp> {
        if let Some(fp) = self.fps.get(p) {
            return fp.clone();
        }
        let fp = (|| -> Option<FileFp> {
            if is_secret_file(p) {
                return None;
            }
            let meta = std::fs::metadata(p).ok()?;
            if !meta.is_file() {
                return None;
            }
            let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
            let size = meta.len();
            let sha16 = if size <= MAX_FP_HASH_BYTES {
                std::fs::read(p).ok().map(|b| text::sha16_bytes(&b))
            } else {
                None
            };
            Some(FileFp { mtime, size, sha16 })
        })();
        self.fps.insert(p.to_path_buf(), fp.clone());
        fp
    }

    fn line_count(&mut self, p: &Path) -> Option<usize> {
        if let Some(n) = self.lines.get(p) {
            return *n;
        }
        let n = if is_secret_file(p) { None } else { std::fs::read_to_string(p).ok().map(|c| c.lines().count()) };
        self.lines.insert(p.to_path_buf(), n);
        n
    }

    fn content(&mut self, p: &Path) -> Option<String> {
        if let Some(c) = self.contents.get(p) {
            return c.clone();
        }
        let c = if is_secret_file(p) || std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) > 2 * 1024 * 1024 { None } else { std::fs::read_to_string(p).ok() };
        self.contents.insert(p.to_path_buf(), c.clone());
        c
    }

    /// 符号在项目里搜不搜得到（`mod::fn` 搜最后一段）
    fn symbol_found(&mut self, dirs: &[String], sym: &str) -> Option<bool> {
        let needle = sym.rsplit("::").next().unwrap_or(sym).to_string();
        let key = (dirs.join("|"), needle.clone());
        if let Some(f) = self.symbols.get(&key) {
            return Some(*f);
        }
        if self.symbol_searches >= MAX_SYMBOL_SEARCHES {
            return None;
        }
        let bin = rg_bin()?;
        self.symbol_searches += 1;
        let mut found = false;
        let mut owned: Vec<String> = ["-l", "-F", "--max-count", "1", "--glob", "!.env*", "--glob", "!*.lock", "--glob", "!node_modules", "--glob", "!target"].iter().map(|s| s.to_string()).collect();
        for x in BUILD_OUTPUT_DIRS.iter() {
            owned.push("--glob".into());
            owned.push(format!("!{x}"));
        }
        owned.extend(["--".to_string(), needle.clone(), ".".to_string()]);
        let args: Vec<&str> = owned.iter().map(String::as_str).collect();
        for d in dirs {
            if run_cmd(bin, &args, d, 10).is_ok_and(|o| !o.trim().is_empty()) {
                found = true;
                break;
            }
        }
        self.symbols.insert(key, found);
        Some(found)
    }

    fn commit_found(&mut self, dirs: &[String], sha: &str) -> Option<bool> {
        let git_dirs: Vec<&String> = dirs.iter().filter(|d| Path::new(d).join(".git").exists()).collect();
        if git_dirs.is_empty() {
            return None;
        }
        let key = (dirs.join("|"), sha.to_string());
        if let Some(f) = self.commits.get(&key) {
            return Some(*f);
        }
        let spec = format!("{sha}^{{commit}}");
        let found = git_dirs.iter().any(|d| run_cmd("git", &["cat-file", "-e", spec.as_str()], d, 5).is_ok());
        self.commits.insert(key, found);
        Some(found)
    }
}

/// 一条记忆的核验结果
#[derive(Debug, Default, Clone)]
pub struct Checked {
    pub anchors: Vec<Value>,
    /// 会降级的缺失（项目文件、行号、章节、Wiki 页、daily 引用）
    pub missing: Vec<String>,
    /// 只提示的（符号没搜到、提交号不在）
    pub hints: Vec<String>,
    /// 改名线索
    pub renamed: Vec<String>,
}

/// 检查一条记忆的锚点。`deep = false` 时不跑 rg / git（沿用上次的提示）
pub fn check(conn: &Connection, env: &mut Env, m: &MemoryItem, deep: bool, prev: Option<&Value>) -> Checked {
    let mut out = Checked::default();
    let anchors = extract(m);
    let prev_hints: Vec<String> = prev.and_then(|p| p["hints"].as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let prev_fps: HashMap<String, FileFp> = prev
        .and_then(|p| p["anchors"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| Some((x["value"].as_str()?.to_string(), FileFp::from_json(&x["fp"])?)))
                .collect()
        })
        .unwrap_or_default();
    let baseline_ms = m.last_confirmed_at.or(m.verified_at).unwrap_or(m.updated_at);
    let dirs: Vec<String> = env.index(conn, m.space_id.as_deref()).map(|i| i.dirs.clone()).unwrap_or_default();
    for a in anchors {
        let label = a.label();
        let mut fp_record: Option<FileFp> = None;
        let (status, note): (&str, Option<String>) = match &a {
            Anchor::Path(p) | Anchor::Line(p, _) | Anchor::Section(p, _) => {
                let Some(idx) = env.index(conn, m.space_id.as_deref()) else {
                    out.anchors.push(json!({ "kind": a.kind(), "value": label, "status": "skip" }));
                    continue;
                };
                let (found, in_project) = idx.resolve(p);
                let unsure = !has_extension(p) || is_placeholder(p);
                match (found, in_project) {
                    (None, false) => ("skip", None),
                    // 没扩展名 / 占位符：不确定是不是文件，不查
                    (None, true) if unsure => ("skip", None),
                    // 同名文件在项目别处：多半写的是子仓库 / 子目录里的相对路径
                    (None, true) if idx.has_basename(p) => ("ok", None),
                    (None, true) => {
                        let moved = env.moved.iter().find(|(old, _)| p.ends_with(old.as_str()) || old.ends_with(p.as_str())).map(|(_, new)| new.clone());
                        let note = match moved {
                            Some(Some(n)) => {
                                out.renamed.push(format!("{p} → {n}"));
                                format!("{p} 已改名为 {n}")
                            }
                            _ => format!("找不到 {p}"),
                        };
                        out.missing.push(note.clone());
                        ("missing", Some(note))
                    }
                    (Some(abs), _) => {
                        let cur_fp = env.file_fp(&abs);
                        let structural = match &a {
                            Anchor::Line(_, l) => match env.line_count(&abs) {
                                Some(n) if *l > n => {
                                    let note = format!("{label} 超出行数（现在共 {n} 行）");
                                    out.missing.push(note.clone());
                                    Some(("missing", Some(note)))
                                }
                                _ => None,
                            },
                            Anchor::Section(_, s) => match env.content(&abs) {
                                Some(c) if !has_section(&c, s) => {
                                    let note = format!("{p} 里没有第{s}节了");
                                    out.missing.push(note.clone());
                                    Some(("missing", Some(note)))
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(st) = structural {
                            fp_record = prev_fps.get(&label).cloned().or(cur_fp);
                            st
                        } else if let Some(cur) = cur_fp {
                            match prev_fps.get(&label) {
                                Some(prev_fp) if cur.changed_from(prev_fp) => {
                                    // 保留旧基线直到人工或读时核验确认后刷新
                                    fp_record = Some(prev_fp.clone());
                                    let note = format!("引用的 {p} 在 {} 有改动", store::date_of_ms(cur.mtime * 1000));
                                    out.missing.push(note.clone());
                                    ("changed", Some(note))
                                }
                                Some(_) => {
                                    fp_record = Some(cur);
                                    ("ok", None)
                                }
                                None if cur.mtime * 1000 > baseline_ms + FP_INITIAL_GRACE_MS => {
                                    // 首次建基线但文件在记忆确认之后被改过：标出变动并记当前指纹避免重复波动
                                    let note = format!("引用的 {p} 在 {} 有改动", store::date_of_ms(cur.mtime * 1000));
                                    out.missing.push(note.clone());
                                    ("changed", Some(note))
                                }
                                None => {
                                    fp_record = Some(cur);
                                    ("ok", None)
                                }
                            }
                        } else {
                            ("ok", None)
                        }
                    }
                }
            }
            Anchor::Wiki(t) => {
                // Wiki 页（标题或文件名），或者一条记忆的标题（原生记忆里 `[[名字]]` 链的是另一条记忆）
                let n: i64 = conn
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM wiki_page WHERE title = ?1 COLLATE NOCASE OR file_path LIKE '%/' || ?1 || '.md')
                              + (SELECT COUNT(*) FROM memory_item WHERE title = ?1 COLLATE NOCASE)",
                        [t],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                if n > 0 {
                    ("ok", None)
                } else {
                    // 没有对应的页或记忆：只提示，不降级（链接可能是先挂着、还没写的）
                    let h = format!("没有「{t}」这页 / 这条记忆");
                    out.hints.push(h.clone());
                    ("hint", Some(h))
                }
            }
            Anchor::Daily(d, l) => {
                let p = super::vault::root().join(super::notes::rel_of(d));
                match env.line_count(&p) {
                    None => {
                        let note = format!("daily/{d}.md 不在了");
                        out.missing.push(note.clone());
                        ("missing", Some(note))
                    }
                    Some(n) if l.is_some_and(|l| l > n) => {
                        let note = format!("{} 超出行数（现在共 {n} 行）", a.label());
                        out.missing.push(note.clone());
                        ("missing", Some(note))
                    }
                    _ => ("ok", None),
                }
            }
            Anchor::Symbol(s) => {
                if dirs.is_empty() {
                    ("skip", None)
                } else if !deep {
                    let h = format!("没搜到 `{s}`");
                    if prev_hints.contains(&h) {
                        out.hints.push(h.clone());
                        ("hint", Some(h))
                    } else {
                        ("ok", None)
                    }
                } else {
                    match env.symbol_found(&dirs, s) {
                        Some(false) => {
                            let h = format!("没搜到 `{s}`");
                            out.hints.push(h.clone());
                            ("hint", Some(h))
                        }
                        Some(true) => ("ok", None),
                        None => ("skip", None),
                    }
                }
            }
            Anchor::Commit(c) => {
                if !deep || dirs.is_empty() {
                    ("skip", None)
                } else {
                    match env.commit_found(&dirs, c) {
                        Some(false) => {
                            let h = format!("提交 {c} 不在仓库里");
                            out.hints.push(h.clone());
                            ("hint", Some(h))
                        }
                        Some(true) => ("ok", None),
                        None => ("skip", None),
                    }
                }
            }
        };
        let mut v = json!({ "kind": a.kind(), "value": label, "status": status });
        if let Some(n) = note {
            v["note"] = json!(n);
        }
        if let Some(fp) = fp_record {
            v["fp"] = fp.to_json();
        }
        out.anchors.push(v);
    }
    out
}

/// 人工或读时核验确认记忆有效后，用当前工作区文件刷新指纹基线，并将已确认的缺失项记入 acked
pub fn refresh_fingerprints(conn: &Connection, m: &mut MemoryItem) {
    let anchors = extract(m);
    if anchors.is_empty() {
        return;
    }
    let dir_scope = connector::Scope::for_caller(None);
    if !dir_scope.sees_item(m) || !dir_scope.sees_space(conn, m.space_id.as_deref()) {
        return;
    }
    let prev = m.anchors.clone().unwrap_or(Value::Null);
    let mut acked: HashSet<String> = prev["acked"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if let Some(arr) = prev["missing"].as_array() {
        for x in arr.iter().filter_map(Value::as_str) {
            if !x.starts_with("引用的 ") {
                acked.insert(x.to_string());
            }
        }
    }
    let mut env = Env::with_scope(dir_scope);
    let mut list = Vec::new();
    for a in anchors {
        let label = a.label();
        let mut item = json!({ "kind": a.kind(), "value": label, "status": "ok" });
        if let Anchor::Path(p) | Anchor::Line(p, _) | Anchor::Section(p, _) = &a {
            if let Some(idx) = env.index(conn, m.space_id.as_deref()) {
                if let (Some(abs), _) = idx.resolve(p) {
                    if let Some(fp) = env.file_fp(&abs) {
                        item["fp"] = fp.to_json();
                    }
                }
            }
        }
        list.push(item);
    }
    let prev_hints = prev["hints"].as_array().cloned().unwrap_or_default();
    let mut state = json!({
        "anchors": list,
        "missing": [],
        "hints": prev_hints,
        "checkedAt": journal::now_ms(),
        "degraded": false,
    });
    if !acked.is_empty() {
        state["acked"] = json!(acked.into_iter().collect::<Vec<_>>());
    }
    m.anchors = Some(state);
}

/// 这次核验的结论
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 没变化（或没有锚点）
    Same,
    /// 新标了疑似过期
    Flagged,
    /// 锚点都回来了，撤掉 V0 标的疑似过期
    Restored,
    /// 缺失的锚点已经被 V1 / 人工确认过（不再降）
    Acknowledged,
}

const V0_NOTE: &str = "离线核验：";

/// 按核验结果更新这条记忆（不动 updated_at；状态变了才留 `anchor_check` 版本）
pub fn apply(conn: &Connection, m: &MemoryItem, c: &Checked, actor: &str) -> Result<Outcome, String> {
    apply_with(conn, m, c, actor, &|_, _| {})
}

fn apply_with(conn: &Connection, m: &MemoryItem, c: &Checked, actor: &str, before_change: &dyn Fn(&Connection, &str)) -> Result<Outcome, String> {
    let now = journal::now_ms();
    let prev = m.anchors.clone().unwrap_or(Value::Null);
    let flagged_at = prev["flaggedAt"].as_i64();
    let by_v0 = prev["flaggedBy"].as_str() == Some("v0");
    let mut state = json!({
        "anchors": c.anchors,
        "missing": c.missing,
        "hints": c.hints,
        "checkedAt": now,
        "degraded": false,
    });
    if !c.renamed.is_empty() {
        state["renamed"] = json!(c.renamed);
    }
    for k in ["prevStatus", "prevNote", "flaggedAt", "flaggedBy", "acked"] {
        if !prev[k].is_null() {
            state[k] = prev[k].clone();
        }
    }
    let mut next = m.clone();
    let mut outcome = Outcome::Same;
    if c.missing.is_empty() {
        // 锚点都回来了：V0 自己标的疑似过期撤掉
        if m.verify_status == "stale" && by_v0 {
            next.verify_status = state["prevStatus"].as_str().unwrap_or("unverified").to_string();
            next.verify_note = state["prevNote"].as_str().map(str::to_string);
            outcome = Outcome::Restored;
        }
        for k in ["prevStatus", "prevNote", "flaggedAt", "flaggedBy", "acked"] {
            state.as_object_mut().map(|o| o.remove(k));
        }
    } else {
        // 已经确认过（V1 核验过 / 人工确认过）的同一批缺失：不再降
        let confirmed_after = flagged_at.is_some_and(|f| m.verified_at.is_some_and(|v| v > f) || m.last_confirmed_at.is_some_and(|v| v > f));
        let acked: HashSet<String> = state["acked"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let all_acked = c.missing.iter().all(|x| acked.contains(x));
        // 人工记录、偏好 / 纠正不自动降级（和 V1 一致，08 第七节）：只记缺了什么，留给人看
        let protected = m.owner == "human" || matches!(m.kind.as_str(), "user" | "feedback");
        // V0 标了之后又被 V1 核验过：以 V1 为准
        let verified_after = flagged_at.is_some_and(|f| m.verified_at.is_some_and(|v| v > f));
        if m.verify_status == "stale" && by_v0 && (protected || verified_after) {
            // V0 以前标过的人工 / 偏好记录，或之后核验过的：撤掉疑似过期，这批缺失记为已确认
            next.verify_status = state["prevStatus"].as_str().unwrap_or("unverified").to_string();
            next.verify_note = state["prevNote"].as_str().map(str::to_string);
            let mut a = acked;
            a.extend(c.missing.iter().cloned());
            state["acked"] = json!(a.into_iter().collect::<Vec<_>>());
            for k in ["prevStatus", "prevNote", "flaggedBy"] {
                state.as_object_mut().map(|o| o.remove(k));
            }
            outcome = Outcome::Restored;
        } else if m.verify_status == "stale" {
            state["degraded"] = json!(by_v0);
        } else if confirmed_after || all_acked {
            let mut a = acked;
            a.extend(c.missing.iter().cloned());
            state["acked"] = json!(a.into_iter().collect::<Vec<_>>());
            outcome = if all_acked { Outcome::Same } else { Outcome::Acknowledged };
        } else if protected {
            state["degraded"] = json!(false);
        } else if m.verify_status != "fact_mismatch" && m.status == "active" {
            state["prevStatus"] = json!(m.verify_status);
            if let Some(n) = &m.verify_note {
                state["prevNote"] = json!(n);
            }
            state["flaggedAt"] = json!(now);
            state["flaggedBy"] = json!("v0");
            state["degraded"] = json!(true);
            next.verify_status = "stale".into();
            next.verify_note = Some(format!("{V0_NOTE}{}", c.missing.join("；")));
            outcome = Outcome::Flagged;
        }
    }
    if matches!(outcome, Outcome::Flagged | Outcome::Restored) {
        before_change(conn, &m.memory_id);
    }
    next.anchors = Some(state.clone());
    conn.execute(
        "UPDATE memory_item SET anchors_json = ?2, verify_status = ?3, verify_note = ?4 WHERE memory_id = ?1",
        params![m.memory_id, state.to_string(), next.verify_status, next.verify_note],
    )
    .map_err(|e| e.to_string())?;
    if matches!(outcome, Outcome::Flagged | Outcome::Restored) {
        let note = match outcome {
            Outcome::Flagged => format!("疑似过期：{}", c.missing.join("；")),
            _ if c.missing.is_empty() => "锚点都在了，撤销疑似过期".into(),
            _ => "人工记录、偏好 / 纠正或已核验过的不自动降级，撤销疑似过期".into(),
        };
        store::add_version(conn, &next, "anchor_check", actor, Some(&note)).map_err(|e| e.to_string())?;
    }
    Ok(outcome)
}

/// Git 补充：这段时间删掉 / 改名的路径（只看有 `.git` 的项目目录）
pub fn git_moves(dirs: &[String], since_ms: i64) -> HashMap<String, Option<String>> {
    let mut out = HashMap::new();
    let since = chrono::DateTime::from_timestamp_millis(since_ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%dT%H:%M:%S").to_string()).unwrap_or_default();
    if since.is_empty() {
        return out;
    }
    for d in dirs.iter().filter(|d| Path::new(d).join(".git").exists()) {
        let arg = format!("--since={since}");
        let Ok(o) = run_cmd("git", &["log", "-M", "--name-status", "--pretty=format:", arg.as_str()], d, 15) else { continue };
        for line in o.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.as_slice() {
                [s, old] if s.starts_with('D') => {
                    out.entry(old.to_lowercase()).or_insert(None);
                }
                [s, old, new] if s.starts_with('R') => {
                    out.insert(old.to_lowercase(), Some(new.to_string()));
                }
                _ => {}
            }
        }
    }
    out
}

/// 一次 V0 运行的汇总
#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub checked: usize,
    pub with_anchors: usize,
    pub deep: usize,
    pub flagged: Vec<String>,
    pub restored: Vec<String>,
    pub acknowledged: usize,
    pub hints: usize,
    pub renamed: usize,
}

fn last_run_key(scope: Option<&str>) -> String {
    format!("v0_last_run:{}", scope.unwrap_or("*"))
}

/// 跑一遍 V0：所有有效记忆都查文件在不在（便宜）；新增 / 改过的、引用的文件有变动或被删 / 改名的，才搜符号、查提交
pub fn run(conn: &Connection, scope: Option<&str>, actor: &str) -> Result<Summary, String> {
    run_with(conn, scope, actor, &|_, _| {})
}

/// 同 [`run`]；`before_change(conn, id)` 在改状态前调用（Dreaming 用它做快照，整批回滚能撤回）
pub fn run_with(conn: &Connection, scope: Option<&str>, actor: &str, before_change: &dyn Fn(&Connection, &str)) -> Result<Summary, String> {
    let dir_scope = connector::Scope::for_caller(None);
    run_with_scope(conn, scope, actor, &dir_scope, before_change)
}

/// 带显式目录范围的规则与文件指纹核验（不在 Scope 内的空间和目录直接跳过）
pub fn run_with_scope(
    conn: &Connection,
    scope: Option<&str>,
    actor: &str,
    dir_scope: &connector::Scope,
    before_change: &dyn Fn(&Connection, &str),
) -> Result<Summary, String> {
    let now = journal::now_ms();
    let since: i64 = usage::meta_get(conn, &last_run_key(scope)).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut env = Env::with_scope(dir_scope.clone());
    // Git 补充删除 / 改名的线索（仅对有 .git 且在允许范围内的目录作为可选增强）
    if since > 0 {
        let mut all_dirs: Vec<String> = Vec::new();
        for sp in space::list(conn).unwrap_or_default() {
            if scope.is_none_or(|s| s == sp.space_id) && dir_scope.sees_space(conn, Some(&sp.space_id)) {
                all_dirs.extend(sp.project_dirs.into_iter().filter(|d| dir_scope.sees(Some(d.as_str()))));
            }
        }
        env.moved = git_moves(&all_dirs, since);
    }
    let sql = format!(
        "SELECT {} FROM memory_item WHERE status = 'active' AND archived_at IS NULL AND (?1 IS NULL OR COALESCE(space_id, 'global') = ?1) ORDER BY updated_at DESC",
        store::COLS
    );
    let items: Vec<MemoryItem> = conn
        .prepare(&sql)
        .and_then(|mut s| s.query_map(params![scope], store::from_row).map(|rows| rows.flatten().collect()))
        .map_err(|e| e.to_string())?;
    let mut sum = Summary::default();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for m in items {
        if !dir_scope.sees_item(&m) || !dir_scope.sees_space(&tx, m.space_id.as_deref()) {
            continue;
        }
        sum.checked += 1;
        let prev = m.anchors.clone();
        let anchors_now = extract(&m);
        if anchors_now.is_empty() {
            // 以前有锚点、现在正文改得没了：清掉状态（V0 标的疑似过期一并撤销）
            if prev.is_some() {
                let c = Checked::default();
                if apply_with(&tx, &m, &c, actor, before_change)? == Outcome::Restored {
                    sum.restored.push(m.memory_id.clone());
                }
                tx.execute("UPDATE memory_item SET anchors_json = NULL WHERE memory_id = ?1", [&m.memory_id]).map_err(|e| e.to_string())?;
            }
            continue;
        }
        sum.with_anchors += 1;
        let touched_by_git = !env.moved.is_empty()
            && anchors_now.iter().any(|a| match a {
                Anchor::Path(p) | Anchor::Line(p, _) | Anchor::Section(p, _) => env.moved.keys().any(|old| p.ends_with(old.as_str()) || old.ends_with(p.as_str())),
                _ => false,
            });
        let deep = prev.is_none() || m.updated_at > since || touched_by_git;
        if deep {
            sum.deep += 1;
        }
        let c = check(&tx, &mut env, &m, deep, prev.as_ref());
        sum.hints += c.hints.len();
        sum.renamed += c.renamed.len();
        match apply_with(&tx, &m, &c, actor, before_change)? {
            Outcome::Flagged => sum.flagged.push(m.memory_id.clone()),
            Outcome::Restored => sum.restored.push(m.memory_id.clone()),
            Outcome::Acknowledged => sum.acknowledged += 1,
            Outcome::Same => {}
        }
    }
    usage::meta_set(&tx, &last_run_key(scope), &now.to_string());
    tx.commit().map_err(|e| e.to_string())?;
    Ok(sum)
}

/// 疑似过期在排序 / 召回里的可靠度（降级不累加：只减这一次，`trust` 本身不改）
pub fn effective_trust(m: &MemoryItem) -> f64 {
    if m.verify_status == "stale" {
        (m.trust - 0.1).max(0.0)
    } else {
        m.trust
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::test_conn;

    fn project() -> (PathBuf, String) {
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::create_dir_all(dir.join("src/memory")).unwrap();
        std::fs::create_dir_all(dir.join("docs/plans")).unwrap();
        std::fs::write(dir.join("src/memory/store.rs"), "pub struct MemoryItem;\nfn corroborate() {}\n").unwrap();
        std::fs::write(dir.join("docs/plans/08.md"), "# 08\n## 七、检索优化\n正文\n").unwrap();
        let d = dir.to_string_lossy().into_owned();
        (dir, d)
    }

    fn space_with(conn: &Connection, dir: &str) {
        conn.execute(
            "INSERT INTO memory_space (space_id, name, description, project_dirs_json, created_at, updated_at) VALUES ('sp', 'demo', '', ?1, 0, 0)",
            [json!([dir]).to_string()],
        )
        .unwrap();
    }

    fn mk(conn: &Connection, title: &str, body: &str) -> MemoryItem {
        store::insert(conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: title.into(), description: "d".into(), body: body.into(), space_id: Some("sp".into()), trust: 0.7, ..Default::default() }, "t").unwrap()
    }

    #[test]
    fn extracts_only_checkable_anchors() {
        let m = MemoryItem {
            title: "改 src/memory/store.rs:300".into(),
            body: "见 docs/plans/08.md 第七节；`gate::corroborate` 和 `MemoryItem`、`run()`；参数 `--resume`、包 `serde_json`；配置在 ~/.codex/config.toml；[[检索排序]]；daily/2026-12-01.md#L12；提交 3f2a9c1".into(),
            ..Default::default()
        };
        let a = extract(&m);
        let labels: Vec<String> = a.iter().map(|x| x.label()).collect();
        assert!(a.contains(&Anchor::Line("src/memory/store.rs".into(), 300)), "{labels:?}");
        assert!(a.contains(&Anchor::Path("docs/plans/08.md".into())), "{labels:?}");
        assert!(a.contains(&Anchor::Section("docs/plans/08.md".into(), "七".into())), "{labels:?}");
        assert!(a.contains(&Anchor::Symbol("gate::corroborate".into())));
        assert!(a.contains(&Anchor::Symbol("MemoryItem".into())));
        assert!(a.contains(&Anchor::Symbol("run".into())));
        assert!(a.contains(&Anchor::Wiki("检索排序".into())));
        assert!(a.contains(&Anchor::Daily("2026-12-01".into(), Some(12))));
        assert!(a.contains(&Anchor::Commit("3f2a9c1".into())));
        // CLI 参数、外部包名、家目录配置不查
        assert!(!labels.iter().any(|l| l.contains("resume") || l.contains("serde_json") || l.contains("codex")), "{labels:?}");
    }

    #[test]
    fn flags_missing_project_files_once_and_restores() {
        let conn = test_conn();
        let (root, dir) = project();
        space_with(&conn, &dir);
        let ok = mk(&conn, "store 的结构", "看 src/memory/store.rs:2 和 docs/plans/08.md 第七节");
        let gone = mk(&conn, "旧模块", "逻辑在 src/memory/legacy.rs 里");
        let far = mk(&conn, "别的项目", "那边的 other/place/file.rs 不在这个项目");
        let sym = mk(&conn, "符号", "`NoSuchType` 负责排序，见 src/memory/store.rs");
        let s = run(&conn, None, "dream:dr_t").unwrap();
        assert_eq!(s.flagged, vec![gone.memory_id.clone()], "{s:?}");
        let g = store::get(&conn, &gone.memory_id).unwrap().unwrap();
        assert_eq!(g.verify_status, "stale");
        assert!(g.verify_note.clone().unwrap_or_default().contains("legacy.rs"));
        assert!((g.trust - 0.7).abs() < 1e-9, "不改 trust");
        assert!((effective_trust(&g) - 0.6).abs() < 1e-9);
        assert!(g.updated_at == gone.updated_at, "不动 updated_at");
        assert_eq!(store::get(&conn, &ok.memory_id).unwrap().unwrap().verify_status, "unverified");
        assert_eq!(store::get(&conn, &far.memory_id).unwrap().unwrap().verify_status, "unverified", "不在本项目的路径不查");
        let sy = store::get(&conn, &sym.memory_id).unwrap().unwrap();
        assert_eq!(sy.verify_status, "unverified", "符号没搜到只提示");
        if rg_bin().is_some() {
            assert!(sy.anchors.unwrap()["hints"].to_string().contains("NoSuchType"));
        }
        // 再跑一次：不重复降级、不重复记版本
        let s2 = run(&conn, None, "dream:dr_t").unwrap();
        assert!(s2.flagged.is_empty());
        let versions = store::versions(&conn, &gone.memory_id).unwrap();
        assert_eq!(versions.iter().filter(|v| v["op"] == "anchor_check").count(), 1);
        // 文件又出现了：撤销
        std::fs::write(root.join("src/memory/legacy.rs"), "// back").unwrap();
        let s3 = run(&conn, None, "dream:dr_t").unwrap();
        assert_eq!(s3.restored, vec![gone.memory_id.clone()]);
        assert_eq!(store::get(&conn, &gone.memory_id).unwrap().unwrap().verify_status, "unverified");
    }

    #[test]
    fn confirmed_after_flag_is_not_degraded_again() {
        let conn = test_conn();
        let (_root, dir) = project();
        space_with(&conn, &dir);
        let m = mk(&conn, "行号", "在 src/memory/store.rs:99 里");
        run(&conn, None, "dream:dr_t").unwrap();
        let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
        assert_eq!(x.verify_status, "stale");
        // V1 核验后确认结论还成立
        x.verify_status = "verified".into();
        x.verified_at = Some(journal::now_ms() + 10);
        store::save(&conn, x, "verify", "dream:dr_v", None).unwrap();
        let s = run(&conn, None, "dream:dr_t").unwrap();
        assert!(s.flagged.is_empty(), "{s:?}");
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().verify_status, "verified");
    }

    #[test]
    fn human_and_preferences_are_never_degraded_and_human_confirm_sticks() {
        let conn = test_conn();
        let (_root, dir) = project();
        space_with(&conn, &dir);
        let human = mk(&conn, "人工记的", "逻辑在 src/memory/gone_a.rs 里");
        let mut h = store::get(&conn, &human.memory_id).unwrap().unwrap();
        h.owner = "human".into();
        h.writer = "human".into();
        store::save(&conn, h, "edit", "human", None).unwrap();
        let pref = mk(&conn, "偏好", "别再改 src/memory/gone_b.rs");
        let mut p = store::get(&conn, &pref.memory_id).unwrap().unwrap();
        p.kind = "feedback".into();
        store::save(&conn, p, "edit", "t", None).unwrap();
        let agent = mk(&conn, "Agent 记的", "逻辑在 src/memory/gone_c.rs 里");
        let s = run(&conn, None, "dream:dr_t").unwrap();
        assert_eq!(s.flagged, vec![agent.memory_id.clone()], "{s:?}");
        for id in [&human.memory_id, &pref.memory_id] {
            let m = store::get(&conn, id).unwrap().unwrap();
            assert_ne!(m.verify_status, "stale");
            assert!(m.anchors.unwrap()["missing"].to_string().contains("gone_"), "缺失照样记下给人看");
        }
        // 人工点「确认准确」：直接撤掉疑似过期，之后 V0 不再降级
        store::annotate(&conn, &agent.memory_id, "accurate", "human", true, None).unwrap();
        assert_eq!(store::get(&conn, &agent.memory_id).unwrap().unwrap().verify_status, "verified");
        let s2 = run(&conn, None, "dream:dr_t").unwrap();
        assert!(s2.flagged.is_empty(), "{s2:?}");
        assert_eq!(store::get(&conn, &agent.memory_id).unwrap().unwrap().verify_status, "verified");
        // 以前被 V0 标过的人工记录（旧版本留下的）：下次运行撤掉
        let old = mk(&conn, "旧版标过的", "逻辑在 src/memory/gone_d.rs 里");
        run(&conn, None, "dream:dr_t").unwrap();
        let mut o = store::get(&conn, &old.memory_id).unwrap().unwrap();
        assert_eq!(o.verify_status, "stale");
        o.owner = "human".into();
        conn.execute("UPDATE memory_item SET owner = 'human' WHERE memory_id = ?1", [&o.memory_id]).unwrap();
        let s3 = run(&conn, None, "dream:dr_t").unwrap();
        assert!(s3.restored.contains(&o.memory_id), "{s3:?}");
        assert_ne!(store::get(&conn, &o.memory_id).unwrap().unwrap().verify_status, "stale");
    }

    #[test]
    fn sections_and_wiki_and_daily() {
        assert!(has_section("## 七、检索优化", "七"));
        assert!(has_section("## 7. Retrieval", "七"));
        assert!(has_section("### 第3节 结论", "3"));
        assert!(!has_section("## 六、问题页", "七"));
        let conn = test_conn();
        let (_root, dir) = project();
        space_with(&conn, &dir);
        let m = mk(&conn, "章节", "docs/plans/08.md 第九节说了接入");
        let w = mk(&conn, "页", "见 [[不存在的页]]");
        let linked = mk(&conn, "记忆链接", "相关的见 [[章节]]");
        let s = run(&conn, None, "dream:dr_t").unwrap();
        assert!(s.flagged.contains(&m.memory_id), "{s:?}");
        // [[…]] 没有对应的页或记忆只提示，不降级；对得上记忆标题的算在
        assert!(!s.flagged.contains(&w.memory_id), "{s:?}");
        let wv = store::get(&conn, &w.memory_id).unwrap().unwrap();
        assert_eq!(wv.verify_status, "unverified");
        assert!(wv.anchors.unwrap()["hints"].to_string().contains("不存在的页"));
        let lv = store::get(&conn, &linked.memory_id).unwrap().unwrap();
        assert!(!lv.anchors.unwrap()["hints"].to_string().contains("章节"), "链到记忆标题的不提示");
    }

    #[test]
    fn routes_placeholders_and_moved_files_are_not_flagged() {
        let conn = test_conn();
        let (root, dir) = project();
        space_with(&conn, &dir);
        std::fs::create_dir_all(root.join("src/auth")).unwrap();
        std::fs::create_dir_all(root.join("web/connect")).unwrap();
        std::fs::write(root.join("web/connect/FiberDialog.vue"), "<template/>").unwrap();
        // 接口路由、简写（没有扩展名）
        let route = mk(&conn, "网关", "POST src/auth/oauth2/token 会被过滤器拦截；方案见 docs/plans/06");
        // 占位符
        let ph = mk(&conn, "目录结构", "每天一个 src/memory/yyyy-mm-dd.md，音频放 src/memory/xxx_audio_1.wav");
        // 同名文件在项目别处（写的是子目录里的相对路径）
        let moved = mk(&conn, "成端对话框", "改 connect/fiberdialog.vue 里的两步式");
        // 真的没了
        let gone = mk(&conn, "旧脚本", "执行 src/memory/backfill_20261130.sql");
        let s = run(&conn, None, "dream:dr_t").unwrap();
        assert_eq!(s.flagged, vec![gone.memory_id.clone()], "{s:?}");
        for m in [&route, &ph, &moved] {
            assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().verify_status, "unverified", "{}", m.title);
        }
        assert!(has_extension("a/b.vue") && has_extension("db/x_1.sql") && !has_extension("auth/oauth2/token") && !has_extension("docs/plans/06") && !has_extension("v1.2/x"));
    }

    #[test]
    fn fingerprints_detect_non_code_doc_edits_and_annotate_refreshes() {
        let conn = test_conn();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("方案")).unwrap();
        let doc = root.join("方案/报价方案.md");
        std::fs::write(&doc, "# 报价方案\n标准版 1000 元\n").unwrap();
        let dir_str = root.to_string_lossy().into_owned();
        space_with(&conn, &dir_str);
        let m = mk(&conn, "标准版报价", "详见 `方案/报价方案.md`，目前定价 1000 元");
        let allow_all = connector::Scope::with(crate::settings::ConnectSettings::default(), None);
        // 首次建基线不误报
        let s1 = run_with_scope(&conn, None, "dream:dr_1", &allow_all, &|_, _| {}).unwrap();
        assert!(s1.flagged.is_empty(), "{s1:?}");
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().verify_status, "unverified");
        // 修改非代码文档内容 -> 零 Token 指纹变化标 stale
        std::fs::write(&doc, "# 报价方案\n标准版 1200 元\n").unwrap();
        let s2 = run_with_scope(&conn, None, "dream:dr_2", &allow_all, &|_, _| {}).unwrap();
        assert_eq!(s2.flagged, vec![m.memory_id.clone()], "{s2:?}");
        let m_stale = store::get(&conn, &m.memory_id).unwrap().unwrap();
        assert_eq!(m_stale.verify_status, "stale");
        assert!(m_stale.verify_note.unwrap_or_default().contains("报价方案.md"));
        // 读时核验：Agent 调 memory_annotate(accurate) -> 清 stale 并刷新指纹基线
        let updated = store::annotate(&conn, &m.memory_id, "accurate", "agent:claude", false, Some("已核对最新报价方案")).unwrap();
        assert_eq!(updated.verify_status, "verified");
        // 再跑一次 V0：基线已刷新，不再标 stale
        let s3 = run_with_scope(&conn, None, "dream:dr_3", &allow_all, &|_, _| {}).unwrap();
        assert!(s3.flagged.is_empty(), "{s3:?}");
        // 再次改文件 -> 又能检出新变更
        std::fs::write(&doc, "# 报价方案\n标准版 1500 元\n").unwrap();
        let s4 = run_with_scope(&conn, None, "dream:dr_4", &allow_all, &|_, _| {}).unwrap();
        assert_eq!(s4.flagged, vec![m.memory_id.clone()], "{s4:?}");
    }

    #[test]
    fn scope_excludes_disallowed_dirs_from_anchor_scan() {
        let conn = test_conn();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let dir_str = root.to_string_lossy().into_owned();
        space_with(&conn, &dir_str);
        let gone = mk(&conn, "排除目录里的旧文件", "见 `docs/deleted.md`");
        let cfg = crate::settings::ConnectSettings {
            scope: "exclude".into(),
            dirs: vec![dir_str],
            ..Default::default()
        };
        let denied = connector::Scope::with(cfg, None);
        let s = run_with_scope(&conn, None, "dream:dr_scope", &denied, &|_, _| {}).unwrap();
        assert_eq!(s.checked, 0);
        assert!(s.flagged.is_empty());
        assert_eq!(store::get(&conn, &gone.memory_id).unwrap().unwrap().verify_status, "unverified");
    }
}
