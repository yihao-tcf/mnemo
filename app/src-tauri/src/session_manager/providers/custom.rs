//! 声明式会话来源（08 第十节第 1 项）：会话是明文、但还没写解析器的应用，在 `<数据目录>/sources/*.json` 写一份说明就能读：
//!
//! ```json
//! {
//!   "id": "newmax", "name": "NewMax", "enabled": true,
//!   "paths": ["~/.newmax/sessions/**/*.jsonl"],
//!   "format": "jsonl",                      // jsonl / json / md
//!   "messages": "/messages",                // json：消息数组的位置（JSON Pointer，空 = 根就是数组）
//!   "fields": { "role": ["role", "message.role"], "content": ["content", "message.content"],
//!               "time": ["timestamp"], "session": ["session_id"], "cwd": ["cwd"] },   // 字段路径，可以多选一
//!   "roles": { "user": ["user", "human"], "assistant": ["assistant", "ai"] },
//!   "match": { "all": [{ "field": "type", "op": "in", "value": ["message"] }] }   // contains / regex / starts_with / in / equals，可嵌套 all / any
//! }
//! ```
//!
//! - 路径通配支持 `*`、`?`、`**`（任意层目录），`~` 开头展开成家目录；最多扫 8 层、5000 个文件；
//! - jsonl 按字节位置 + 尾部指纹增量读：文件只是在后面追加了，就只解析新增的部分；
//! - **钩子回写**（第十节第 2 项）是内置的一份：`<数据目录>/captured/<agent>/<会话>.jsonl`，会话 ID 是文件名，来源算到那个 Agent 上；
//! - 只读，不改这些文件。

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::utils;
use crate::session_manager::model::SessionBlock;
use crate::session_manager::{SessionMessage, SessionMeta};

/// 内置解析器的 provider id：自定义来源不能重名（否则删索引时会互相影响）
const BUILTIN_PROVIDERS: [&str; 20] = ["codex", "claude", "qoder", "qoder_cn", "qwenwork", "opencode", "openclaw", "hermes", "copilot", "mcode", "pi", "qwen", "cursor", "kiro", "octop", "dsh", "agy", "workbuddy", "kimi", "zcode"];
const MAX_DEPTH: usize = 8;
const MAX_FILES: usize = 5000;
const TAIL_FP: u64 = 256;
/// 单个文件最多读多少字节（.json / .md 整文件解析；.jsonl 一次增量）：超过的跳过，免得一个大文件吃光内存
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// `**` 递归时不进的目录（依赖、构建产物、版本库、系统资料库）；通配里明写了这个名字的照进
const SKIP_DIRS: [&str; 9] = [".git", "node_modules", "target", ".venv", "venv", "__pycache__", "Library", ".cache", "dist"];
/// 单条消息最多留多少字（太长的工具输出截掉）
const MAX_CONTENT: usize = 20_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Fields {
    pub role: Vec<String>,
    pub content: Vec<String>,
    pub time: Vec<String>,
    pub session: Vec<String>,
    pub cwd: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Spec {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub paths: Vec<String>,
    pub format: String,
    pub messages: String,
    pub fields: Fields,
    pub roles: HashMap<String, Vec<String>>,
    #[serde(rename = "match")]
    pub matcher: Option<Value>,
    /// 内置预设（不能改、不能删）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub builtin: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            id: String::new(),
            name: String::new(),
            enabled: true,
            paths: Vec::new(),
            format: "jsonl".into(),
            messages: String::new(),
            fields: Fields::default(),
            roles: HashMap::new(),
            matcher: None,
            builtin: false,
        }
    }
}

fn data_dir() -> PathBuf {
    crate::config::get_app_config_dir()
}

pub fn sources_dir() -> PathBuf {
    data_dir().join("sources")
}

pub fn captured_dir() -> PathBuf {
    data_dir().join("captured")
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// 钩子回写的那一份（内置）
fn captured_spec() -> Spec {
    Spec {
        id: "captured".into(),
        name: "钩子回写".into(),
        paths: vec![format!("{}/*/*.jsonl", captured_dir().to_string_lossy())],
        fields: Fields { role: strs(&["role"]), content: strs(&["content"]), time: strs(&["timestamp"]), session: strs(&["session_id"]), cwd: strs(&["cwd"]) },
        builtin: true,
        ..Default::default()
    }
}

/// 内置的几份预设（界面上「从预设新建」，路径要用户确认后才启用）
pub fn presets() -> Vec<Spec> {
    vec![
        Spec {
            id: "generic_jsonl".into(),
            name: "通用 JSONL（每行一条消息：role / content / timestamp）".into(),
            enabled: false,
            paths: vec!["~/path/to/sessions/**/*.jsonl".into()],
            fields: Fields { role: strs(&["role", "message.role", "type"]), content: strs(&["content", "message.content", "text"]), time: strs(&["timestamp", "ts", "created_at", "time"]), session: strs(&["session_id", "sessionId", "conversation_id"]), cwd: strs(&["cwd", "workdir", "project"]) },
            ..Default::default()
        },
        Spec {
            id: "openai_messages_json".into(),
            name: "OpenAI 风格 JSON（{ messages: [{ role, content }] }）".into(),
            enabled: false,
            paths: vec!["~/path/to/chats/*.json".into()],
            format: "json".into(),
            messages: "/messages".into(),
            fields: Fields { role: strs(&["role"]), content: strs(&["content"]), time: strs(&["created_at", "timestamp"]), session: strs(&["id"]), cwd: Vec::new() },
            ..Default::default()
        },
        Spec {
            id: "markdown_chat".into(),
            name: "Markdown 对话（## User / ## Assistant 分段）".into(),
            enabled: false,
            paths: vec!["~/path/to/notes/*.md".into()],
            format: "md".into(),
            ..Default::default()
        },
    ]
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// 用户写的说明（坏的跳过）+ 内置的钩子回写
pub fn specs() -> Vec<Spec> {
    let mut out = vec![captured_spec()];
    if let Ok(rd) = std::fs::read_dir(sources_dir()) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        for f in files {
            let Some(mut s) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Spec>(&t).ok()) else { continue };
            s.builtin = false;
            if valid_id(&s.id) && s.id != "captured" && !BUILTIN_PROVIDERS.contains(&s.id.as_str()) && !out.iter().any(|o| o.id == s.id) {
                out.push(s);
            }
        }
    }
    out
}

/// 保存一份说明（界面「自定义来源」）
pub fn save_spec(spec: &Spec) -> Result<PathBuf, String> {
    if !valid_id(&spec.id) || spec.id == "captured" {
        return Err("来源 ID 只能用小写字母、数字、- 和 _（最多 40 个字符），也不能叫 captured".into());
    }
    if BUILTIN_PROVIDERS.contains(&spec.id.as_str()) {
        return Err(format!("{} 是已经内置解析的应用，换一个来源 ID", spec.id));
    }
    if spec.paths.iter().all(|p| p.trim().is_empty()) {
        return Err("至少要有一个路径".into());
    }
    if !matches!(spec.format.as_str(), "jsonl" | "json" | "md") {
        return Err("格式只能是 jsonl / json / md".into());
    }
    if let Some(m) = &spec.matcher {
        compile_rule(m)?;
    }
    let dir = sources_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", spec.id));
    let mut s = spec.clone();
    s.builtin = false;
    let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    crate::config::atomic_write(&path, format!("{text}\n").as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn delete_spec(id: &str) -> Result<(), String> {
    if !valid_id(id) || id == "captured" {
        return Err("内置来源不能删".into());
    }
    let path = sources_dir().join(format!("{id}.json"));
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ─── 路径通配 ────────────────────────────────────────────────────────────────

fn glob_regex(pattern: &str) -> Option<regex::Regex> {
    let mut re = String::from("^");
    #[cfg(windows)]
    let pattern = pattern.replace('\\', "/");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                // `**/` 匹配零层或多层目录
                if chars.get(i + 2) == Some(&'/') {
                    re.push_str(if cfg!(windows) { r"(?:.*[/\\])?" } else { "(?:.*/)?" });
                    i += 3;
                } else {
                    re.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '/' if cfg!(windows) => re.push_str(r"[/\\]"),
            '*' if cfg!(windows) => re.push_str(r"[^/\\]*"),
            '?' if cfg!(windows) => re.push_str(r"[^/\\]"),
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    regex::Regex::new(&re).ok()
}

/// 通配之前的固定目录
fn fixed_root(pattern: &str) -> PathBuf {
    let mut root = PathBuf::new();
    for part in Path::new(pattern).components() {
        let s = part.as_os_str().to_string_lossy();
        if s.contains(['*', '?', '[']) {
            break;
        }
        root.push(part);
    }
    root
}

fn expand(p: &str) -> String {
    crate::settings::expand_home(p.trim()).to_string_lossy().into_owned()
}

/// 一份说明匹配到的文件
pub fn files_of(spec: &Spec) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for pat in spec.paths.iter().map(|p| expand(p)).filter(|p| !p.is_empty()) {
        let Some(re) = glob_regex(&pat) else { continue };
        let root = fixed_root(&pat);
        if root.is_file() {
            if re.is_match(&root.to_string_lossy()) {
                out.push(root);
            }
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() && depth < MAX_DEPTH {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if SKIP_DIRS.contains(&name.as_str()) && !pat.contains(&format!("/{name}/")) {
                        continue;
                    }
                    stack.push((p, depth + 1));
                } else if ft.is_file() && re.is_match(&p.to_string_lossy()) {
                    out.push(p);
                    if out.len() >= MAX_FILES {
                        return out;
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 这个文件归哪份说明（读会话时校验用：只读说明里声明过的文件）
pub fn spec_of(provider_id: &str, source_path: &str) -> Option<Spec> {
    let path = Path::new(source_path);
    if !path.is_absolute() || source_path.contains("/../") {
        return None;
    }
    specs().into_iter().filter(|s| s.enabled).find(|s| {
        let matches_provider = if s.id == "captured" { captured_agent(path).as_deref() == Some(provider_id) } else { s.id == provider_id };
        matches_provider && s.paths.iter().flat_map(|p| pattern_variants(&expand(p))).filter_map(|p| glob_regex(&p)).any(|re| re.is_match(source_path))
    })
}

/// 通配本身 + 把固定目录换成真实路径后的通配：读会话前路径会被规范化（macOS 的 `/tmp` → `/private/tmp`、
/// 家目录在软链接下），只按原样匹配会认不出自己声明过的文件
fn pattern_variants(pat: &str) -> Vec<String> {
    let mut out = vec![pat.to_string()];
    let root = fixed_root(pat);
    if let Ok(real) = std::fs::canonicalize(&root) {
        if real != root {
            if let Ok(rest) = Path::new(pat).strip_prefix(&root) {
                out.push(real.join(rest).to_string_lossy().into_owned());
            }
        }
    }
    out
}

/// 自定义来源会产生的 provider id（扫描完整时用来判断哪些旧会话可以从索引里删掉）
pub fn provider_ids() -> Vec<String> {
    let mut out: Vec<String> = specs().into_iter().filter(|s| s.enabled && s.id != "captured").map(|s| s.id).collect();
    if let Ok(rd) = std::fs::read_dir(captured_dir()) {
        out.extend(rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()));
    }
    out
}

pub fn owns(provider_id: &str, source_path: &str) -> bool {
    spec_of(provider_id, source_path).is_some()
}

/// `captured/<agent>/<会话>.jsonl` 里的 agent
fn captured_agent(path: &Path) -> Option<String> {
    let dir = captured_dir();
    // 读会话前路径可能已被规范化（数据目录在软链接下）
    let rel = path.strip_prefix(&dir).ok().or_else(|| std::fs::canonicalize(&dir).ok().and_then(|real| path.strip_prefix(real).ok()))?;
    let first = rel.components().next()?.as_os_str().to_string_lossy().to_string();
    (rel.components().count() == 2).then_some(first)
}

// ─── 解析 ────────────────────────────────────────────────────────────────────

/// `a.b.0.c` 这样的字段路径
fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        cur = match cur {
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => cur.get(part)?,
        };
    }
    (!cur.is_null()).then_some(cur)
}

fn first_of<'a>(v: &'a Value, paths: &[String]) -> Option<&'a Value> {
    paths.iter().find_map(|p| get_path(v, p))
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => utils::extract_text(other),
    }
}

enum Rule {
    All(Vec<Rule>),
    Any(Vec<Rule>),
    Leaf { field: String, op: String, value: Value, re: Option<regex::Regex> },
}

fn compile_rule(v: &Value) -> Result<Rule, String> {
    if let Some(a) = v.get("all").and_then(Value::as_array) {
        return a.iter().map(compile_rule).collect::<Result<Vec<_>, _>>().map(Rule::All);
    }
    if let Some(a) = v.get("any").and_then(Value::as_array) {
        return a.iter().map(compile_rule).collect::<Result<Vec<_>, _>>().map(Rule::Any);
    }
    let field = v["field"].as_str().ok_or("匹配规则缺少 field")?.to_string();
    let op = v["op"].as_str().unwrap_or("equals").to_string();
    if !matches!(op.as_str(), "contains" | "regex" | "starts_with" | "in" | "equals") {
        return Err(format!("不认识的匹配方式 {op}（contains / regex / starts_with / in / equals）"));
    }
    let re = if op == "regex" { Some(regex::Regex::new(v["value"].as_str().unwrap_or_default()).map_err(|e| format!("正则不对：{e}"))?) } else { None };
    Ok(Rule::Leaf { field, op, value: v["value"].clone(), re })
}

fn rule_ok(rule: &Rule, v: &Value) -> bool {
    match rule {
        Rule::All(rs) => rs.iter().all(|r| rule_ok(r, v)),
        Rule::Any(rs) => rs.iter().any(|r| rule_ok(r, v)),
        Rule::Leaf { field, op, value, re } => {
            let got = get_path(v, field).map(as_text).unwrap_or_default();
            match op.as_str() {
                "contains" => value.as_str().is_some_and(|x| got.contains(x)),
                "starts_with" => value.as_str().is_some_and(|x| got.starts_with(x)),
                "regex" => re.as_ref().is_some_and(|r| r.is_match(&got)),
                "in" => value.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(got.as_str()))),
                _ => value.as_str().map_or_else(|| *value == get_path(v, field).cloned().unwrap_or(Value::Null), |x| got == x),
            }
        }
    }
}

/// 角色名归一：说明里的 roles 映射，没写就认常见的几种
fn role_of(spec: &Spec, raw: &str) -> Option<&'static str> {
    let r = raw.trim().to_lowercase();
    for (target, names) in &spec.roles {
        if names.iter().any(|n| n.to_lowercase() == r) {
            return match target.as_str() {
                "user" => Some("user"),
                "assistant" => Some("assistant"),
                "system" => Some("system"),
                "tool" => Some("tool"),
                _ => None,
            };
        }
    }
    match r.as_str() {
        "user" | "human" | "me" | "用户" => Some("user"),
        "assistant" | "ai" | "model" | "bot" | "agent" | "助手" => Some("assistant"),
        "system" | "developer" => Some("system"),
        "tool" | "function" => Some("tool"),
        _ => None,
    }
}

struct Parsed {
    messages: Vec<SessionMessage>,
    session: Option<String>,
    cwd: Option<String>,
}

fn message_of(spec: &Spec, rule: Option<&Rule>, v: &Value, out: &mut Parsed) {
    if rule.is_some_and(|r| !rule_ok(r, v)) {
        return;
    }
    if out.session.is_none() {
        out.session = first_of(v, &spec.fields.session).map(as_text).filter(|s| !s.is_empty());
    }
    if out.cwd.is_none() {
        out.cwd = first_of(v, &spec.fields.cwd).map(as_text).filter(|s| s.starts_with('/'));
    }
    let Some(role) = first_of(v, &spec.fields.role).map(as_text).and_then(|r| role_of(spec, &r)) else { return };
    let content = first_of(v, &spec.fields.content).map(as_text).unwrap_or_default();
    if content.trim().is_empty() {
        return;
    }
    let content = crate::retrieval::text::truncate_chars(&content, MAX_CONTENT);
    let ts = first_of(v, &spec.fields.time).and_then(utils::parse_timestamp_to_ms);
    out.messages.push(SessionMessage::from_blocks(role, ts, vec![SessionBlock::text(content)]));
}

fn parse_md(spec: &Spec, text: &str) -> Vec<SessionMessage> {
    let mut out = Vec::new();
    let mut role: Option<&'static str> = None;
    let mut buf = String::new();
    let flush = |role: Option<&'static str>, buf: &mut String, out: &mut Vec<SessionMessage>| {
        if let Some(r) = role {
            if !buf.trim().is_empty() {
                out.push(SessionMessage::from_blocks(r, None, vec![SessionBlock::text(buf.trim().to_string())]));
            }
        }
        buf.clear();
    };
    for line in text.lines() {
        let head = line.trim_start_matches('#').trim();
        let heading = line.starts_with('#') && role_of(spec, head.trim_end_matches(':')).is_some();
        let prefix = line.split_once(':').or_else(|| line.split_once('：')).and_then(|(r, rest)| role_of(spec, r.trim_matches('*').trim()).map(|x| (x, rest)));
        if heading {
            flush(role, &mut buf, &mut out);
            role = role_of(spec, head.trim_end_matches(':'));
        } else if let Some((r, rest)) = prefix {
            flush(role, &mut buf, &mut out);
            role = Some(r);
            buf.push_str(rest.trim());
            buf.push('\n');
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(role, &mut buf, &mut out);
    out
}

/// jsonl 增量缓存：(路径, 说明指纹) → (已读字节数, 尾部指纹, 解析结果)。
/// 带说明指纹：改了字段 / 角色 / 匹配规则后预览、重扫要按新说明重新解析，不能拿旧结果
type JsonlCache = HashMap<(PathBuf, u64), (u64, Vec<u8>, Vec<SessionMessage>, Option<String>, Option<String>)>;
static JSONL_CACHE: LazyLock<Mutex<JsonlCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 说明里影响解析的部分的指纹
fn spec_fingerprint(spec: &Spec) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(spec).unwrap_or_default().hash(&mut h);
    h.finish()
}

fn too_big(len: u64) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, format!("文件太大（{} MB），超过 {} MB 不读", len / 1024 / 1024, MAX_FILE_BYTES / 1024 / 1024))
}

fn read_text_capped(path: &Path) -> std::io::Result<String> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_FILE_BYTES {
        return Err(too_big(len));
    }
    std::fs::read_to_string(path)
}

fn tail_bytes(f: &mut std::fs::File, end: u64) -> Vec<u8> {
    let start = end.saturating_sub(TAIL_FP);
    let mut buf = vec![0u8; (end - start) as usize];
    if f.seek(SeekFrom::Start(start)).is_ok() && f.read_exact(&mut buf).is_ok() {
        buf
    } else {
        Vec::new()
    }
}

fn parse_jsonl(spec: &Spec, rule: Option<&Rule>, path: &Path) -> std::io::Result<Parsed> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut out = Parsed { messages: Vec::new(), session: None, cwd: None };
    let mut from = 0u64;
    let key = (path.to_path_buf(), spec_fingerprint(spec));
    if let Some((done, fp, msgs, session, cwd)) = JSONL_CACHE.lock().ok().and_then(|c| c.get(&key).cloned()) {
        // 只是在后面追加了：接着读新的部分
        if len >= done && done > 0 && tail_bytes(&mut f, done) == fp {
            out.messages = msgs;
            out.session = session;
            out.cwd = cwd;
            from = done;
        }
    }
    if len.saturating_sub(from) > MAX_FILE_BYTES {
        return Err(too_big(len - from));
    }
    f.seek(SeekFrom::Start(from))?;
    let mut rest = Vec::new();
    f.read_to_end(&mut rest)?;
    // 最后一行没写完（没有换行）先不读，下次再说
    let complete = rest.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
    for line in String::from_utf8_lossy(&rest[..complete]).lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            message_of(spec, rule, &v, &mut out);
        }
    }
    let done = from + complete as u64;
    let fp = tail_bytes(&mut f, done);
    if let Ok(mut c) = JSONL_CACHE.lock() {
        // 同一个文件换了说明：旧说明的缓存丢掉
        c.retain(|(p, _), _| p != path);
        c.insert(key, (done, fp, out.messages.clone(), out.session.clone(), out.cwd.clone()));
    }
    Ok(out)
}

fn parse_file(spec: &Spec, path: &Path) -> std::io::Result<Parsed> {
    let rule = spec.matcher.as_ref().and_then(|m| compile_rule(m).ok());
    match spec.format.as_str() {
        "json" => {
            let v: Value = serde_json::from_str(&read_text_capped(path)?).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            let list = if spec.messages.is_empty() { &v } else { v.pointer(&spec.messages).unwrap_or(&Value::Null) };
            let mut out = Parsed { messages: Vec::new(), session: first_of(&v, &spec.fields.session).map(as_text), cwd: first_of(&v, &spec.fields.cwd).map(as_text) };
            for m in list.as_array().into_iter().flatten() {
                message_of(spec, rule.as_ref(), m, &mut out);
            }
            Ok(out)
        }
        "md" => Ok(Parsed { messages: parse_md(spec, &read_text_capped(path)?), session: None, cwd: None }),
        _ => parse_jsonl(spec, rule.as_ref(), path),
    }
}

fn meta_of(spec: &Spec, path: &Path, p: &Parsed) -> Option<SessionMeta> {
    if p.messages.is_empty() {
        return None;
    }
    let provider = if spec.id == "captured" { captured_agent(path)? } else { spec.id.clone() };
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let session = if spec.id == "captured" { stem } else { p.session.clone().unwrap_or(stem) };
    let first_user = p.messages.iter().find(|m| m.role == "user").map(|m| utils::truncate_summary(&m.content, 80));
    let modified = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    Some(SessionMeta {
        provider_id: provider,
        session_id: session,
        title: first_user.clone(),
        summary: first_user,
        project_dir: p.cwd.clone(),
        created_at: p.messages.iter().find_map(|m| m.ts).or(modified),
        last_active_at: p.messages.iter().rev().find_map(|m| m.ts).or(modified),
        source_path: Some(path.to_string_lossy().into_owned()),
        origin: (spec.id != "captured").then(|| format!("custom:{}", spec.id)),
        ..Default::default()
    })
}

pub(crate) fn scan_sessions_with_status(status: &mut utils::ScanStatus) -> Vec<SessionMeta> {
    let mut out = Vec::new();
    for spec in specs().into_iter().filter(|s| s.enabled) {
        for f in files_of(&spec) {
            match parse_file(&spec, &f) {
                Ok(p) => out.extend(meta_of(&spec, &f, &p)),
                Err(e) => {
                    status.incomplete = true;
                    log::debug!("自定义来源 {} 读取失败 {}: {e}", spec.id, f.display());
                }
            }
        }
    }
    out
}

/// 自定义来源 / 钩子回写的一个会话文件的项目目录（会话详情里预览本地图片时用来划定允许的目录）
pub fn project_dir_of(provider_id: &str, path: &Path) -> Option<String> {
    let spec = spec_of(provider_id, &path.to_string_lossy())?;
    let p = parse_file(&spec, path).ok()?;
    meta_of(&spec, path, &p)?.project_dir
}

pub fn load_messages(provider_id: &str, path: &Path) -> Result<Vec<SessionMessage>, String> {
    let spec = spec_of(provider_id, &path.to_string_lossy()).ok_or("这个文件不在任何自定义来源的路径里")?;
    parse_file(&spec, path).map(|p| p.messages).map_err(|e| e.to_string())
}

/// 界面「保存前预览」：按还没保存的说明解析，给出匹配到的文件数和前 20 条消息
pub fn preview(spec: &Spec) -> Result<Value, String> {
    if let Some(m) = &spec.matcher {
        compile_rule(m)?;
    }
    let files = files_of(spec);
    let mut msgs: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for f in files.iter().rev().take(20) {
        match parse_file(spec, f) {
            Ok(p) => {
                for m in p.messages.iter() {
                    if msgs.len() >= 20 {
                        break;
                    }
                    msgs.push(json!({ "file": f.to_string_lossy(), "role": m.role, "ts": m.ts, "content": crate::retrieval::text::truncate_chars(&m.content, 300) }));
                }
            }
            Err(e) => errors.push(format!("{}：{e}", f.display())),
        }
        if msgs.len() >= 20 {
            break;
        }
    }
    Ok(json!({ "files": files.len(), "sample": files.iter().take(5).map(|f| f.to_string_lossy()).collect::<Vec<_>>(), "messages": msgs, "errors": errors }))
}

// ─── 钩子回写 ────────────────────────────────────────────────────────────────

/// 文件名里只留安全字符
fn safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    let t = t.trim_matches('.').to_string();
    if t.is_empty() {
        "session".into()
    } else {
        crate::retrieval::text::truncate_chars(&t, 120)
    }
}

/// 追加一条（钩子回写）：`captured/<agent>/<会话>.jsonl`；正文先去掉密钥
pub fn append_captured(agent: &str, session: &str, cwd: Option<&str>, role: &str, content: &str) -> Result<(), String> {
    use std::io::Write;
    let content = crate::retrieval::text::secret_scan(content).cleaned;
    if content.trim().is_empty() {
        return Ok(());
    }
    let dir = captured_dir().join(safe(agent));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.jsonl", safe(session)));
    let line = json!({
        "role": role,
        "content": crate::retrieval::text::truncate_chars(&content, MAX_CONTENT),
        "timestamp": crate::retrieval::journal::now_ms(),
        "session_id": session,
        "cwd": cwd,
    });
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| e.to_string())?;
    writeln!(f, "{line}").map_err(|e| e.to_string())
}

/// 这个 Agent 有没有回写下来的会话
pub fn has_captured(agent: &str) -> bool {
    std::fs::read_dir(captured_dir().join(safe(agent))).is_ok_and(|mut rd| rd.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "jsonl"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches() {
        let re = glob_regex("/a/**/*.jsonl").unwrap();
        assert!(re.is_match("/a/x.jsonl") && re.is_match("/a/b/c/x.jsonl"));
        assert!(!re.is_match("/a/x.json"));
        let re = glob_regex("/a/*/s-?.md").unwrap();
        assert!(re.is_match("/a/b/s-1.md") && !re.is_match("/a/b/c/s-1.md"));
        assert_eq!(fixed_root("/a/b/*/c"), PathBuf::from("/a/b"));
    }

    #[cfg(unix)]
    #[test]
    fn pattern_matches_canonical_path_too() {
        // 读会话前路径会被规范化：软链接下的目录（macOS 的 /tmp 就是）也要认得
        let base = std::env::temp_dir().join(format!("mnemo-link-{}", crate::retrieval::journal::new_id("t")));
        let real = base.join("real");
        std::fs::create_dir_all(real.join("s")).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let pat = format!("{}/s/**/*.jsonl", link.display());
        let vs = pattern_variants(&pat);
        let canon = std::fs::canonicalize(&real).unwrap();
        let file = canon.join("s/a.jsonl");
        assert!(vs.iter().filter_map(|p| glob_regex(p)).any(|re| re.is_match(&file.to_string_lossy())), "{vs:?}");
        assert!(vs.iter().filter_map(|p| glob_regex(p)).any(|re| re.is_match(&format!("{}/s/a.jsonl", link.display()))));
    }

    #[test]
    fn parses_jsonl_with_rules_incrementally_and_md() {
        let dir = std::env::temp_dir().join(format!("mnemo-src-{}", crate::retrieval::journal::new_id("t")));
        std::fs::create_dir_all(dir.join("s")).unwrap();
        let f = dir.join("s/one.jsonl");
        std::fs::write(
            &f,
            "{\"type\":\"message\",\"message\":{\"role\":\"human\",\"content\":\"购物车上限多少\"},\"ts\":1765000000,\"sessionId\":\"abc\",\"cwd\":\"/w/shop\"}\n\
             {\"type\":\"meta\",\"message\":{\"role\":\"human\",\"content\":\"不该算\"}}\n\
             {\"type\":\"message\",\"message\":{\"role\":\"ai\",\"content\":[{\"type\":\"text\",\"text\":\"上限 100\"}]}}\n",
        )
        .unwrap();
        let spec = Spec {
            id: "demo".into(),
            paths: vec![format!("{}/**/*.jsonl", dir.display())],
            fields: Fields { role: strs(&["message.role"]), content: strs(&["message.content"]), time: strs(&["ts"]), session: strs(&["sessionId"]), cwd: strs(&["cwd"]) },
            roles: HashMap::from([("user".to_string(), strs(&["human"])), ("assistant".to_string(), strs(&["ai"]))]),
            matcher: Some(json!({ "all": [{ "field": "type", "op": "in", "value": ["message"] }] })),
            ..Default::default()
        };
        assert_eq!(files_of(&spec), vec![f.clone()]);
        let p = parse_file(&spec, &f).unwrap();
        assert_eq!(p.messages.len(), 2);
        assert_eq!((p.messages[0].role.as_str(), p.messages[1].content.as_str()), ("user", "上限 100"));
        assert_eq!(p.session.as_deref(), Some("abc"));
        assert_eq!(p.messages[0].ts, Some(1_765_000_000_000));
        let m = meta_of(&spec, &f, &p).unwrap();
        assert_eq!((m.provider_id.as_str(), m.session_id.as_str(), m.project_dir.as_deref()), ("demo", "abc", Some("/w/shop")));
        // 追加一行：增量读到
        use std::io::Write;
        let mut h = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        writeln!(h, "{{\"type\":\"message\",\"message\":{{\"role\":\"human\",\"content\":\"那 422 呢\"}}}}").unwrap();
        assert_eq!(parse_file(&spec, &f).unwrap().messages.len(), 3);
        // 预览
        let pv = preview(&spec).unwrap();
        assert_eq!(pv["files"], 1);
        assert_eq!(pv["messages"].as_array().unwrap().len(), 3);
        // Markdown
        let md = Spec { format: "md".into(), ..Default::default() };
        let msgs = parse_md(&md, "# 标题\n## User\n怎么配钩子\n## Assistant\n用设置里的开关\n用户：再问一句\n");
        assert_eq!(msgs.iter().map(|m| m.role.as_str()).collect::<Vec<_>>(), vec!["user", "assistant", "user"]);
        assert!(compile_rule(&json!({ "field": "x", "op": "nope" })).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
