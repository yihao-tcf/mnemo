//! Agent 记忆：读取各 Agent 自己写下的记忆文件，只读。
//!
//! | Agent | 默认位置 | 结构 |
//! | --- | --- | --- |
//! | Claude Code | `<Claude 目录>/projects/<项目>/memory/` | `MEMORY.md` 索引 + 每条记忆一个文件（YAML 头） |
//! | Codex | `<Codex 目录>/memories/` | Markdown 文件 |
//! | Qoder | `<Qoder 目录>/memories/<账号>/{global,projects/<项目>}/<分类>/` | 每条记忆一个文件（YAML 头） |
//! | WorkBuddy | `<WorkBuddy 目录>/`：`memory/*.md`、`USER.md` | 用户画像 |
//! | 千问办公 | `~/.qwenworkcn/awareness/<档案>/`：`MEMORY.md`、`USER.md`、`memory/*.md` | 条目之间用单独一行 `§` 分隔 |
//! | Hermes | `<Hermes 目录>/memories/`：`MEMORY.md`、`USER.md` | 同上，用 `§` 分隔 |
//! | Muse | 家目录：`MEMORY.md`、`USER.md`、`memory/*.md`、`memory/bank/*.md` | Markdown（只读这几个位置，不扫家目录） |
//! | Kimi（桌面版） | `<应用数据>/kimi-desktop/daimon-share/daimon/agents/<agent>/memory/vault/`：`about_user.md`、`sections/*.md`、`entities/` | Markdown |
//! | Qwen Code | `<qwen>/QWEN.md`（`save_memory` 追加在「Qwen Added Memories」一节） | Markdown（只读这一个文件） |
//! | Kiro Crew | `<kiro>/crew/`：`memory.db` 的 `semantic_memory`（学到的规则），`memory_stores/<成员>/memory.db`，`workspace/memory/*.md` | SQLite 当成一份文档，每条规则一个条目 |
//! | Octop | `~/.octop/agents/<agent>/`：`MEMORY.md`、`USER.md`、`memory/*.md` | Markdown（OpenClaw 式工作区） |
//! | Claude Managed Agents | 导出目录（默认 `~/.mnemo/imports/claude-managed-agents/`，可在设置里指定） | Markdown 文件 |
//!
//! 每个 Agent 的记忆目录可在设置里单独指定（`memoryDirs`），没指定时由 Agent 目录推导，
//! 所以改了 Agent 目录，记忆目录会跟着变。

use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// 单个文件最多读取的字节数，超过的只显示前面一部分
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
/// 列表摘要的最大字符数
const DESCRIPTION_CHARS: usize = 160;

/// 支持读取记忆的 Agent，顺序即设置页、记忆页的顺序
pub const MEMORY_AGENTS: [&str; 13] = ["claude", "codex", "qoder", "qoder_cn", "workbuddy", "qwenwork", "hermes", "kimi", "qwen", "kiro", "octop", "muse", "cma"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    ClaudeProjects,
    Plain,
    Qoder,
    WorkBuddy,
    QwenAwareness,
    Muse,
    KimiVault,
    QwenMd,
    KiroCrew,
    AgentWorkspaces,
}

fn layout_of(agent: &str) -> Option<Layout> {
    Some(match agent {
        "claude" => Layout::ClaudeProjects,
        "codex" | "hermes" | "cma" => Layout::Plain,
        "muse" => Layout::Muse,
        "qoder" | "qoder_cn" => Layout::Qoder,
        "workbuddy" => Layout::WorkBuddy,
        "qwenwork" => Layout::QwenAwareness,
        "kimi" => Layout::KimiVault,
        "qwen" => Layout::QwenMd,
        "kiro" => Layout::KiroCrew,
        "octop" => Layout::AgentWorkspaces,
        _ => return None,
    })
}

/// 不指定时的记忆目录（由 Agent 目录推导）
pub fn default_root(agent: &str) -> Option<PathBuf> {
    Some(match agent {
        "claude" => crate::config::get_claude_config_dir().join("projects"),
        "codex" => crate::codex_config::get_codex_config_dir().join("memories"),
        "qoder_cn" => crate::qoder_config::cn_dir().join("memories"),
        "qoder" => crate::qoder_config::data_dir().join("memories"),
        "workbuddy" => crate::workbuddy_config::data_dir(),
        // 千问办公的会话库在应用数据目录里，记忆在家目录下，两者不相关
        "qwenwork" => crate::config::get_home_dir().join(".qwenworkcn").join("awareness"),
        "hermes" => crate::hermes_config::get_hermes_dir().join("memories"),
        "muse" => crate::config::get_home_dir(),
        // Kimi Code CLI 没有记忆，桌面版的 Agent 有一份 vault
        "kimi" => dirs::config_dir()
            .unwrap_or_else(crate::config::get_home_dir)
            .join("kimi-desktop")
            .join("daimon-share")
            .join("daimon")
            .join("agents"),
        "qwen" => crate::agent_dirs::data_dir("qwen"),
        "kiro" => crate::agent_dirs::data_dir("kiro").join("crew"),
        "octop" => crate::agent_dirs::data_dir("octop").join("agents"),
        "cma" => crate::config::get_app_config_dir().join("imports").join("claude-managed-agents"),
        _ => return None,
    })
}

/// 当前生效的记忆目录：设置里指定的 → 默认
pub fn resolved_root(agent: &str) -> Option<PathBuf> {
    layout_of(agent)?;
    crate::settings::memory_override_dir(agent).or_else(|| default_root(agent))
}

/// 实际读取的位置（设置页显示用）
pub fn reading_paths(agent: &str, root: &Path) -> Vec<PathBuf> {
    match layout_of(agent) {
        Some(Layout::ClaudeProjects) => vec![root.join("*").join("memory")],
        Some(Layout::Qoder) => vec![root.join("*").join("global"), root.join("*").join("projects")],
        Some(Layout::WorkBuddy) => vec![root.join("memory"), root.join("USER.md")],
        Some(Layout::QwenAwareness) => vec![root.join("*").join("MEMORY.md"), root.join("*").join("USER.md"), root.join("*").join("memory")],
        Some(Layout::Muse) => muse_paths(root),
        Some(Layout::KimiVault) => vec![root.join("*").join("memory").join("vault")],
        Some(Layout::QwenMd) => vec![root.join("QWEN.md")],
        Some(Layout::KiroCrew) => vec![root.join("memory.db"), root.join("memory_stores").join("*").join("memory.db"), root.join("workspace").join("memory")],
        Some(Layout::AgentWorkspaces) => vec![root.join("*").join("MEMORY.md"), root.join("*").join("USER.md"), root.join("*").join("memory")],
        Some(Layout::Plain) | None => vec![root.to_path_buf()],
    }
}

/// 设置页里一个 Agent 的记忆目录信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDirInfo {
    pub id: &'static str,
    pub resolved_dir: String,
    pub default_dir: String,
    pub reading: Vec<String>,
    pub exists: bool,
}

pub fn dir_infos() -> Vec<MemoryDirInfo> {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    MEMORY_AGENTS
        .iter()
        .filter_map(|&id| {
            let root = resolved_root(id)?;
            let default = default_root(id)?;
            let exists = if layout_of(id) == Some(Layout::Muse) {
                muse_paths(&root).iter().any(|p| p.exists())
            } else {
                root.exists()
            };
            Some(MemoryDirInfo {
                id,
                resolved_dir: text(&root),
                default_dir: text(&default),
                reading: reading_paths(id, &root).iter().map(|p| text(p)).collect(),
                exists,
            })
        })
        .collect()
}

// ─── 列表 ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFile {
    pub provider_id: String,
    /// 绝对路径，也是这条记忆的标识
    pub path: String,
    /// 相对记忆目录的路径
    pub rel_path: String,
    /// `global` 全局 / `project` 属于某个项目
    pub scope: &'static str,
    /// 所属项目的工作目录（能还原时）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    /// 还原不出工作目录时显示的项目名（目录名原样）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_label: Option<String>,
    /// 分组：Qoder 的分类目录、千问办公的档案名
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// `index` 索引 / `memory` 记忆 / `profile` 用户画像
    pub kind: &'static str,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 记忆类型（Claude 的 user / feedback / project / reference 等）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_type: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// 写下这条记忆的会话（Claude 记忆头里的 originSessionId）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_session_id: Option<String>,
    /// 更新时间（毫秒）：记忆头里的 modified，没有时用文件修改时间
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
    pub size: u64,
    /// 用 `§` 分隔的条目数（只有这种格式的文件才有）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_count: Option<usize>,
    /// 记忆头里没写日期，`modified_at` 取的是文件修改时间
    pub date_inferred: bool,
    /// 记忆头里的重要度（salience / importance：high / medium / low）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub salience: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryList {
    pub files: Vec<MemoryFile>,
    /// 工作目录 → 项目归属（同会话列表）
    pub workspaces: HashMap<String, crate::workspace::WorkspaceInfo>,
}

/// 扫描全部 Agent 的记忆文件，按更新时间倒序
pub fn list() -> MemoryList {
    let mut files: Vec<MemoryFile> = std::thread::scope(|scope| {
        let handles: Vec<_> = MEMORY_AGENTS
            .iter()
            .map(|&agent| scope.spawn(move || scan_agent(agent)))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).flatten().collect()
    });
    files.sort_by(|a, b| b.modified_at.unwrap_or(0).cmp(&a.modified_at.unwrap_or(0)).then_with(|| a.path.cmp(&b.path)));
    let workspaces = crate::workspace::resolve_all(files.iter().filter_map(|f| f.project_dir.clone()));
    MemoryList { files, workspaces }
}

/// 一个记忆文件在列表里的位置信息
struct Slot<'a> {
    agent: &'a str,
    root: &'a Path,
    scope: &'static str,
    project_dir: Option<String>,
    project_label: Option<String>,
    group: Option<String>,
}

fn scan_agent(agent: &str) -> Vec<MemoryFile> {
    let (Some(layout), Some(root)) = (layout_of(agent), resolved_root(agent)) else {
        return Vec::new();
    };
    if !root.exists() {
        return Vec::new();
    }
    let root = root.as_path();
    let mut out = Vec::new();
    let slot = |scope, project_dir, project_label, group| Slot { agent, root, scope, project_dir, project_label, group };
    match layout {
        Layout::ClaudeProjects => {
            for project in read_dirs(root) {
                let memory = project.join("memory");
                if !memory.is_dir() {
                    continue;
                }
                let name = file_name(&project);
                let project_dir = claude_project_cwd(&project).or_else(|| decode_dashed_path(&name));
                let label = project_dir.is_none().then(|| name.clone());
                let s = slot("project", project_dir, label, None);
                for file in md_files(&memory, false) {
                    out.extend(load_file(&s, &file));
                }
            }
        }
        Layout::Plain => {
            let s = slot("global", None, None, None);
            for file in md_files(root, true) {
                out.extend(load_file(&s, &file));
            }
        }
        Layout::Qoder => {
            for account in read_dirs(root) {
                let global = account.join("global");
                for file in md_files(&global, true) {
                    let s = slot("global", None, None, category_of(&global, &file));
                    out.extend(load_file(&s, &file));
                }
                for project in read_dirs(&account.join("projects")) {
                    let name = file_name(&project);
                    let project_dir = decode_dashed_path(&name);
                    let label = project_dir.is_none().then(|| name.clone());
                    for file in md_files(&project, true) {
                        let s = slot("project", project_dir.clone(), label.clone(), category_of(&project, &file));
                        out.extend(load_file(&s, &file));
                    }
                }
            }
        }
        Layout::WorkBuddy => {
            let s = slot("global", None, None, None);
            for file in md_files(&root.join("memory"), false).into_iter().chain(existing(root.join("USER.md"))) {
                out.extend(load_file(&s, &file));
            }
        }
        Layout::Muse => {
            let s = slot("global", None, None, None);
            let files = existing(root.join("MEMORY.md"))
                .into_iter()
                .chain(existing(root.join("USER.md")))
                .chain(md_files(&root.join("memory"), false))
                .chain(md_files(&root.join("memory").join("bank"), false));
            for file in files {
                out.extend(load_file(&s, &file));
            }
        }
        Layout::KimiVault => {
            for agent_dir in read_dirs(root) {
                let vault = agent_dir.join("memory").join("vault");
                let s = slot("global", None, None, Some(file_name(&agent_dir)));
                let files = existing(vault.join("about_user.md"))
                    .into_iter()
                    .chain(md_files(&vault.join("sections"), false))
                    .chain(md_files(&vault.join("entities"), true));
                for file in files {
                    if has_content(&file) {
                    out.extend(load_file(&s, &file));
                }
                }
            }
        }
        Layout::QwenMd => {
            let s = slot("global", None, None, None);
            if let Some(file) = existing(root.join("QWEN.md")) {
                out.extend(load_file(&s, &file));
            }
        }
        Layout::KiroCrew => {
            for (db, group) in kiro_dbs(root) {
                out.extend(load_kiro_db(&slot("global", None, None, group), &db));
            }
            let s = slot("global", None, None, None);
            for file in md_files(&root.join("workspace").join("memory"), true) {
                if has_content(&file) {
                    out.extend(load_file(&s, &file));
                }
            }
        }
        Layout::AgentWorkspaces => {
            for agent_dir in read_dirs(root) {
                let s = slot("global", None, None, Some(file_name(&agent_dir)));
                let files = existing(agent_dir.join("MEMORY.md"))
                    .into_iter()
                    .chain(existing(agent_dir.join("USER.md")))
                    .chain(md_files(&agent_dir.join("memory"), true));
                for file in files {
                    if has_content(&file) {
                    out.extend(load_file(&s, &file));
                }
                }
            }
        }
        Layout::QwenAwareness => {
            for profile in read_dirs(root) {
                let s = slot("global", None, None, Some(file_name(&profile)));
                let files = existing(profile.join("MEMORY.md"))
                    .into_iter()
                    .chain(existing(profile.join("USER.md")))
                    .chain(md_files(&profile.join("memory"), true));
                for file in files {
                    out.extend(load_file(&s, &file));
                }
            }
        }
    }
    out
}

fn load_file(slot: &Slot, path: &Path) -> Option<MemoryFile> {
    let meta = fs::metadata(path).ok()?;
    let text = read_limited(path).ok()?.0;
    let doc = parse_document(&text);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let upper = stem.to_ascii_uppercase();
    let kind = match (slot.agent, upper.as_str()) {
        ("claude", "MEMORY") => "index",
        (_, "USER") | (_, "ABOUT_USER") => "profile",
        ("workbuddy", _) => "profile",
        _ => "memory",
    };
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| doc.frontmatter.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()))
            .filter(|v| !v.is_empty())
    };
    let title = field(&["name", "title"]).or_else(|| first_heading(&doc.body)).unwrap_or(stem);
    let description = field(&["description", "summary"]).or_else(|| first_paragraph(&doc.body)).map(|d| truncate_chars(&d, DESCRIPTION_CHARS));
    let memory_type = field(&["type", "category"]).or_else(|| (slot.agent == "qoder" || slot.agent == "qoder_cn").then(|| slot.group.clone()).flatten());
    let keywords = doc
        .frontmatter_lists
        .iter()
        .find(|(k, _)| k == "keywords" || k == "tags")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let meta_date = field(&["modified", "updated", "updatedAt", "date", "created"]).and_then(|v| {
        chrono::DateTime::parse_from_rfc3339(&v)
            .ok()
            .map(|d| d.timestamp_millis())
            .or_else(|| chrono::NaiveDate::parse_from_str(&v, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(12, 0, 0)).map(|d| d.and_utc().timestamp_millis()))
    });
    let date_inferred = meta_date.is_none();
    let modified_at = meta_date.or_else(|| meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64));
    let salience = field(&["salience", "importance", "priority"]).map(|v| v.to_lowercase()).map(|v| match v.as_str() {
        "high" | "critical" | "高" => "high".to_string(),
        "low" | "低" => "low".to_string(),
        _ => "medium".to_string(),
    });
    Some(MemoryFile {
        provider_id: slot.agent.to_string(),
        path: path.to_string_lossy().into_owned(),
        rel_path: path.strip_prefix(slot.root).unwrap_or(path).to_string_lossy().into_owned(),
        scope: slot.scope,
        project_dir: slot.project_dir.clone(),
        project_label: slot.project_label.clone(),
        group: if slot.agent == "qoder" || slot.agent == "qoder_cn" { None } else { slot.group.clone() },
        kind,
        title,
        description,
        memory_type,
        keywords,
        origin_session_id: field(&["originSessionId", "origin_session_id"]),
        modified_at,
        size: meta.len(),
        entry_count: (!doc.entries.is_empty()).then_some(doc.entries.len()),
        date_inferred,
        salience,
    })
}

// ─── 读取单个文件 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaField {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDocument {
    pub path: String,
    /// YAML 头（嵌套一层的键展平，列表用「, 」连接）
    pub frontmatter: Vec<MetaField>,
    /// 去掉 YAML 头之后的正文
    pub body: String,
    /// 用 `§` 分隔的条目；不是这种格式时为空
    pub entries: Vec<String>,
    /// 文件超过 2MB，只读了前面一部分
    pub truncated: bool,
}

/// 读取一个记忆文件；只允许读当前各 Agent 记忆目录下的 Markdown 文件
pub fn read(path: &str) -> Result<MemoryDocument, String> {
    if let Some(db) = validate_kiro_db(path) {
        let entries = kiro_entries(&db).map_err(|e| format!("读取失败: {e}"))?;
        return Ok(MemoryDocument {
            path: db.to_string_lossy().into_owned(),
            frontmatter: Vec::new(),
            body: entries.join("\n\n§\n\n"),
            entries,
            truncated: false,
        });
    }
    let path = validate(path)?;
    let (text, truncated) = read_limited(&path).map_err(|e| format!("读取失败: {e}"))?;
    let doc = parse_document(&text);
    Ok(MemoryDocument {
        path: path.to_string_lossy().into_owned(),
        frontmatter: doc.frontmatter.into_iter().map(|(key, value)| MetaField { key, value }).collect(),
        body: doc.body,
        entries: doc.entries,
        truncated,
    })
}

fn validate(path: &str) -> Result<PathBuf, String> {
    let candidate = fs::canonicalize(path).map_err(|_| "记忆文件不存在".to_string())?;
    let is_md = candidate.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !is_md || !candidate.is_file() {
        return Err("只能读取记忆目录里的 Markdown 文件".into());
    }
    // Muse 的根是家目录：只允许它那几个固定位置，不能借此读家目录下任意 Markdown
    let inside = MEMORY_AGENTS.iter().filter_map(|a| resolved_root(a).map(|r| (*a, r))).any(|(agent, root)| {
        if layout_of(agent) == Some(Layout::Muse) {
            return muse_paths(&root).iter().filter_map(|p| fs::canonicalize(p).ok()).any(|p| if p.is_dir() { candidate.parent() == Some(p.as_path()) } else { candidate == p });
        }
        // 这几个的根目录里还有别的 Markdown（技能、提示词等），只允许记忆所在的位置
        if let Some(allowed) = restricted_paths(agent, &root) {
            return allowed.iter().filter_map(|p| fs::canonicalize(p).ok()).any(|p| if p.is_dir() { candidate.starts_with(&p) } else { candidate == p });
        }
        fs::canonicalize(root).is_ok_and(|root| candidate.starts_with(root))
    });
    if inside {
        Ok(candidate)
    } else {
        Err("这个文件不在任何 Agent 的记忆目录里".into())
    }
}

/// 去掉 YAML 头、标题、HTML 注释和模板占位（`_斜体提示_`）后还有正文：
/// Kiro Crew、Octop、Kimi 会先建好空模板，没写过东西的不列出
fn has_content(path: &Path) -> bool {
    let Ok((text, _)) = read_limited(path) else { return false };
    let doc = parse_document(&text);
    let mut in_comment = false;
    doc.body.lines().any(|line| {
        let mut l = line.trim();
        if in_comment {
            match l.find("-->") {
                Some(end) => {
                    in_comment = false;
                    l = l[end + 3..].trim();
                }
                None => return false,
            }
        }
        while let Some(start) = l.find("<!--") {
            match l[start..].find("-->") {
                Some(end) => l = if start == 0 { l[start + end + 3..].trim() } else { &l[..start] },
                None => {
                    in_comment = true;
                    l = l[..start].trim();
                    break;
                }
            }
        }
        let l = l.trim_start_matches(['-', '*']).trim();
        !(l.is_empty() || l.starts_with('#') || (l.starts_with('_') && l.ends_with('_')) || l.ends_with(":**") || l.ends_with(':'))
    })
}

/// 只允许读取的具体位置（目录按前缀算）；None 表示整个记忆目录都可以
fn restricted_paths(agent: &str, root: &Path) -> Option<Vec<PathBuf>> {
    match layout_of(agent)? {
        Layout::ClaudeProjects => Some(read_dirs(root).into_iter().map(|p| p.join("memory")).collect()),
        Layout::WorkBuddy => Some(vec![root.join("memory"), root.join("USER.md")]),
        Layout::KimiVault => Some(read_dirs(root).into_iter().map(|a| a.join("memory").join("vault")).collect()),
        Layout::QwenMd => Some(vec![root.join("QWEN.md")]),
        Layout::KiroCrew => Some(vec![root.join("workspace").join("memory")]),
        Layout::AgentWorkspaces => Some(
            read_dirs(root)
                .into_iter()
                .flat_map(|a| [a.join("MEMORY.md"), a.join("USER.md"), a.join("memory")])
                .collect(),
        ),
        _ => None,
    }
}

// ─── Kiro Crew 的 SQLite 记忆 ──────────────────────────────────────────────

/// `memory.db` 和各成员的 `memory_stores/<成员>/memory.db`，带分组名
fn kiro_dbs(root: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut out: Vec<(PathBuf, Option<String>)> = existing(root.join("memory.db")).into_iter().map(|p| (p, None)).collect();
    for store in read_dirs(&root.join("memory_stores")) {
        if let Some(db) = existing(store.join("memory.db")) {
            out.push((db, Some(file_name(&store))));
        }
    }
    out
}

/// 有效的语义记忆（学到的规则）：`[类别] 规则`，按不可变的 created_at, key 排序（避免更新一条规则导致后续序号错位）；同时返回最新的更新时间
fn kiro_rows(db: &Path) -> rusqlite::Result<(Vec<String>, Option<i64>)> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    let mut stmt = conn.prepare("SELECT key, value_json, updated_at FROM semantic_memory WHERE is_deleted = 0 ORDER BY created_at, key")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?)))?;
    let mut entries = Vec::new();
    let mut latest = None;
    for (key, value, updated) in rows.flatten() {
        let parsed: serde_json::Value = serde_json::from_str(&value).unwrap_or(serde_json::Value::String(value.clone()));
        let text = parsed
            .get("rule")
            .or_else(|| parsed.get("text"))
            .or_else(|| parsed.get("value"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| parsed.as_str().map(str::to_string))
            .unwrap_or_else(|| value.clone());
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let category = parsed.get("category").and_then(|v| v.as_str()).unwrap_or_else(|| key.split('.').next().unwrap_or_default());
        entries.push(if category.is_empty() { text.to_string() } else { format!("[{category}] {text}") });
        if let Some(ts) = updated.and_then(|u| chrono::DateTime::parse_from_rfc3339(&u).ok()).map(|d| d.timestamp_millis()) {
            latest = latest.max(Some(ts));
        }
    }
    Ok((entries, latest))
}

fn kiro_entries(db: &Path) -> rusqlite::Result<Vec<String>> {
    kiro_rows(db).map(|(entries, _)| entries)
}

fn load_kiro_db(slot: &Slot, db: &Path) -> Option<MemoryFile> {
    let (entries, latest) = kiro_rows(db).ok()?;
    if entries.is_empty() {
        return None;
    }
    let size = entries.iter().map(|e| e.len() as u64).sum();
    Some(MemoryFile {
        provider_id: slot.agent.to_string(),
        path: db.to_string_lossy().into_owned(),
        rel_path: db.strip_prefix(slot.root).unwrap_or(db).to_string_lossy().into_owned(),
        scope: slot.scope,
        project_dir: None,
        project_label: None,
        group: slot.group.clone(),
        kind: "memory",
        title: "Kiro Crew 学到的规则".into(),
        description: entries.first().map(|e| truncate_chars(e, DESCRIPTION_CHARS)),
        memory_type: None,
        keywords: Vec::new(),
        origin_session_id: None,
        modified_at: latest,
        size,
        entry_count: Some(entries.len()),
        date_inferred: latest.is_none(),
        salience: None,
    })
}

/// 传进来的路径是当前 Kiro Crew 记忆目录里的某个 `memory.db` 时返回它（规范化后）
fn validate_kiro_db(path: &str) -> Option<PathBuf> {
    let candidate = fs::canonicalize(path).ok()?;
    if candidate.file_name()? != "memory.db" {
        return None;
    }
    let root = resolved_root("kiro")?;
    kiro_dbs(&root).into_iter().filter_map(|(db, _)| fs::canonicalize(db).ok()).find(|db| *db == candidate)
}

/// Muse 本地记忆的固定位置
fn muse_paths(root: &Path) -> Vec<PathBuf> {
    vec![root.join("MEMORY.md"), root.join("USER.md"), root.join("memory"), root.join("memory").join("bank")]
}

// ─── 解析 ──────────────────────────────────────────────────────────────────

struct ParsedDocument {
    frontmatter: Vec<(String, String)>,
    frontmatter_lists: Vec<(String, Vec<String>)>,
    body: String,
    entries: Vec<String>,
}

fn parse_document(text: &str) -> ParsedDocument {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (yaml, body) = split_frontmatter(text);
    let mut frontmatter = Vec::new();
    let mut frontmatter_lists = Vec::new();
    if let Some(serde_yaml::Value::Mapping(map)) = yaml.and_then(|y| serde_yaml::from_str::<serde_yaml::Value>(y).ok()) {
        for (key, value) in map {
            let Some(key) = key.as_str().map(str::to_string) else { continue };
            match value {
                // 嵌套一层（如 Claude 的 metadata: { type, originSessionId }）展平
                serde_yaml::Value::Mapping(inner) => {
                    for (k, v) in inner {
                        if let Some(k) = k.as_str() {
                            push_field(&mut frontmatter, &mut frontmatter_lists, k.to_string(), v);
                        }
                    }
                }
                other => push_field(&mut frontmatter, &mut frontmatter_lists, key, other),
            }
        }
    }
    let body = body.trim_start_matches(['\r', '\n']).to_string();
    let entries = split_entries(&body);
    ParsedDocument { frontmatter, frontmatter_lists, body, entries }
}

fn push_field(fields: &mut Vec<(String, String)>, lists: &mut Vec<(String, Vec<String>)>, key: String, value: serde_yaml::Value) {
    let scalar = |v: &serde_yaml::Value| match v {
        serde_yaml::Value::String(s) => Some(s.trim().to_string()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    match &value {
        serde_yaml::Value::Sequence(items) => {
            let items: Vec<String> = items.iter().filter_map(scalar).filter(|s| !s.is_empty()).collect();
            fields.push((key.clone(), items.join(", ")));
            lists.push((key, items));
        }
        serde_yaml::Value::Null => fields.push((key, String::new())),
        other => {
            if let Some(v) = scalar(other) {
                fields.push((key, v));
            } else if let Ok(text) = serde_yaml::to_string(other) {
                fields.push((key, text.trim().to_string()));
            }
        }
    }
}

/// 拆出开头 `---` 包着的 YAML 头
fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return (None, text);
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return (Some(&rest[..offset]), &rest[offset + line.len()..]);
        }
        offset += line.len();
    }
    (None, text)
}

/// Hermes / 千问办公的格式：条目之间是单独一行 `§`
fn split_entries(body: &str) -> Vec<String> {
    if !body.lines().any(|l| l.trim() == "§") {
        return Vec::new();
    }
    let mut entries = Vec::new();
    let mut current = String::new();
    for line in body.lines() {
        if line.trim() == "§" {
            entries.push(std::mem::take(&mut current));
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    entries.push(current);
    entries.into_iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()
}

fn first_heading(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix('#').map(|h| h.trim_start_matches('#').trim().to_string()))
        .filter(|h| !h.is_empty())
}

fn first_paragraph(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "§" && !l.starts_with("---"))
        .map(|l| l.trim_start_matches(['>', '-', '*', ' ']).replace("**", "").trim().to_string())
        .find(|l| !l.is_empty())
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

// ─── 文件系统 ──────────────────────────────────────────────────────────────

fn read_limited(path: &Path) -> std::io::Result<(String, bool)> {
    use std::io::Read;
    let len = fs::metadata(path)?.len();
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_READ_BYTES).read_to_end(&mut bytes)?;
    Ok((String::from_utf8_lossy(&bytes).into_owned(), len > MAX_READ_BYTES))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn existing(path: PathBuf) -> Option<PathBuf> {
    path.is_file().then_some(path)
}

/// 子目录（跳过隐藏目录），按名字排序
fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !file_name(p).starts_with('.'))
        .collect();
    dirs.sort();
    dirs
}

/// 目录下的 `.md` 文件（跳过隐藏文件和 `.bak`），`recursive` 时最多往下 4 层
fn md_files(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, recursive: bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = file_name(&path);
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if recursive && depth < 4 {
                    walk(&path, depth + 1, recursive, out);
                }
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, recursive, &mut out);
    out.sort();
    out
}

/// Qoder：记忆文件所在的分类目录（`<项目或 global>/<分类>/<文件>.md`）
fn category_of(base: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(base).ok()?;
    let mut parts = rel.components();
    let first = parts.next()?;
    parts.next()?; // 至少还有文件名，说明 first 是目录
    Some(first.as_os_str().to_string_lossy().into_owned())
}

/// Claude 项目目录里最近的会话记录中的 `cwd`
fn claude_project_cwd(project: &Path) -> Option<String> {
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(project)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    logs.iter().take(3).find_map(|(_, path)| {
        let file = fs::File::open(path).ok()?;
        BufReader::new(file).lines().take(200).map_while(Result::ok).find_map(|line| {
            if !line.contains("\"cwd\"") {
                return None;
            }
            let value: serde_json::Value = serde_json::from_str(&line).ok()?;
            value.get("cwd")?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
        })
    })
}

/// Claude Code、Qoder 用「把路径里的非字母数字换成 `-`」的方式给项目目录起名
/// （如 `-Users-liz-my-project-mnemo`），这里沿着真实文件系统把它还原成路径；还原不出返回 None。
pub(crate) fn decode_dashed_path(name: &str) -> Option<String> {
    let encoded = name.strip_prefix('-').unwrap_or(name);
    if encoded.is_empty() {
        return None;
    }
    let root = if cfg!(windows) { return None } else { PathBuf::from("/") };
    let mut budget = 400usize;
    decode_from(&root, encoded, &mut budget).map(|p| p.to_string_lossy().into_owned())
}

fn normalize_segment(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn decode_from(dir: &Path, rest: &str, budget: &mut usize) -> Option<PathBuf> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    let mut candidates: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| (normalize_segment(&e.file_name().to_string_lossy()), e.path()))
        .filter(|(norm, _)| !norm.is_empty() && rest.starts_with(norm.as_str()) && (rest.len() == norm.len() || rest.as_bytes()[norm.len()] == b'-'))
        .collect();
    // 名字长的先试（`my-project` 优先于 `my`）
    candidates.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    for (norm, path) in candidates {
        if rest.len() == norm.len() {
            return Some(path);
        }
        if let Some(found) = decode_from(&path, &rest[norm.len() + 1..], budget) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn kiro_semantic_memory_becomes_entries() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("memory.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE semantic_memory (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, confidence REAL, source TEXT, created_at TEXT, updated_at TEXT, is_deleted INTEGER DEFAULT 0);
               INSERT INTO semantic_memory VALUES ('lesson.a', '{"rule":"用 uv 管理依赖","category":"preference"}', 1.0, 'import', '2026-11-06T04:41:35Z', '2026-11-06T04:41:35Z', 0);
               INSERT INTO semantic_memory VALUES ('lesson.b', '{"rule":"已删除","category":"preference"}', 1.0, 'import', '2026-11-06T04:41:36Z', '2026-11-06T04:41:36Z', 1);
               INSERT INTO semantic_memory VALUES ('fact.c', '"纯文本值"', 0.5, 'chat', '2026-11-07T00:00:00Z', '2026-11-07T00:00:00Z', 0);"#,
        )
        .unwrap();
        drop(conn);
        let (entries, latest) = kiro_rows(&db).unwrap();
        assert_eq!(entries, vec!["[preference] 用 uv 管理依赖".to_string(), "[fact] 纯文本值".to_string()]);
        assert!(latest.is_some());
        let slot = Slot { agent: "kiro", root: temp.path(), scope: "global", project_dir: None, project_label: None, group: None };
        let file = load_kiro_db(&slot, &db).unwrap();
        assert_eq!(file.entry_count, Some(2));
        assert_eq!(file.rel_path, "memory.db");
    }

    #[test]
    fn workspace_layouts_only_allow_memory_files() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("main").join("memory")).unwrap();
        let allowed = restricted_paths("octop", temp.path()).unwrap();
        assert!(allowed.contains(&temp.path().join("main").join("MEMORY.md")));
        assert!(!allowed.iter().any(|p| p.ends_with("SOUL.md")));
        assert_eq!(restricted_paths("qwen", temp.path()).unwrap(), vec![temp.path().join("QWEN.md")]);
        assert_eq!(restricted_paths("workbuddy", temp.path()).unwrap(), vec![temp.path().join("memory"), temp.path().join("USER.md")]);
        assert!(restricted_paths("codex", temp.path()).is_none());
    }

    use super::*;

    #[test]
    fn parses_claude_memory_frontmatter() {
        let text = "---\nname: mnemo-tech\ndescription: 技术路线\nmetadata:\n  type: project\n  originSessionId: abc\n  modified: 2026-11-21T10:39:51.734Z\n---\n\n正文第一行\n";
        let doc = parse_document(text);
        let get = |k: &str| doc.frontmatter.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        assert_eq!(get("name"), Some("mnemo-tech"));
        assert_eq!(get("type"), Some("project"));
        assert_eq!(get("originSessionId"), Some("abc"));
        assert_eq!(doc.body, "正文第一行\n");
        assert!(doc.entries.is_empty());
    }

    #[test]
    fn keeps_keyword_lists() {
        let doc = parse_document("---\ntitle: \"规范\"\nkeywords:\n    - \"a\"\n    - \"b\"\n---\nbody");
        assert_eq!(doc.frontmatter_lists, vec![("keywords".to_string(), vec!["a".to_string(), "b".to_string()])]);
    }

    #[test]
    fn splits_section_sign_entries() {
        let doc = parse_document("第一条\n§\n第二条\n多行\n§\n\n");
        assert_eq!(doc.entries, vec!["第一条".to_string(), "第二条\n多行".to_string()]);
    }

    #[test]
    fn no_frontmatter_means_whole_body() {
        let doc = parse_document("# 标题\n\n内容");
        assert!(doc.frontmatter.is_empty());
        assert_eq!(first_heading(&doc.body).as_deref(), Some("标题"));
        assert_eq!(first_paragraph(&doc.body).as_deref(), Some("内容"));
    }

    #[test]
    fn decodes_dashed_paths_against_the_filesystem() {
        let base = std::env::temp_dir().join(format!("mnemo-mem-{}", std::process::id()));
        let target = base.join("my_project").join(".hidden").join("app");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(base.join("my")).unwrap();
        let mut budget = 100;
        let rest = format!("my-project--hidden-app");
        assert_eq!(decode_from(&base, &rest, &mut budget), Some(target));
        let mut budget = 100;
        assert_eq!(decode_from(&base, "missing-dir", &mut budget), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn qoder_category_is_first_directory() {
        let base = Path::new("/m/global");
        assert_eq!(category_of(base, Path::new("/m/global/user_hobby/a.md")).as_deref(), Some("user_hobby"));
        assert_eq!(category_of(base, Path::new("/m/global/a.md")), None);
    }
}
