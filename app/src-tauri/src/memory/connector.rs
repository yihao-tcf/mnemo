//! 一键接入（08 第九节）：钩子 + MCP + 技能 + 指引四件事按 Agent 分别开关，MCP 自动注册，目录范围，注入策略，接入统计和等级。
//!
//! - **只对本机检测到的 Agent 生效，必须手动点**：装智忆时不自动接入；
//! - **安全写入**：合并写进 Agent 自己的配置，保留原有内容；第一次改某个文件前备份（沿用钩子、指引已有的 `<文件>.mnemo-bak`，
//!   不另起一套备份名）；写了什么记在清单 `<数据目录>/connect/manifest.json`，卸载只删清单里的条目；重复执行结果相同；
//! - **MCP 自动注册**：按各家格式写 stdio 服务（指向 `mnemo-mcp`）。同名、但不是我们写的服务就停下，提示去改「MCP 服务名」；
//!   计划里标「待实测」的（Factory Droid、CodeBuddy / WorkBuddy、Kimi Code、Trae、Qoder、Windsurf 等）不写，只给可复制的配置；
//! - **目录范围**：全部目录 / 只在指定目录 / 排除指定目录。目录外钩子什么都不注入、写入被拒绝、检索只给全局记忆；
//!   没有项目目录的调用方（`cwd` 为空、`/` 或家目录）只读写全局记忆，要写项目记忆必须显式传允许范围内的 `project`；
//!   worktree 跟主仓库一起判断；拿不准就当不允许；
//! - **接入等级**：A 钩子 + MCP + 能读会话 / B MCP + 能读会话 / C 只有 MCP / D 只能读会话 / E 只能导入。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{guide, hook, recall, skill, store};
use crate::retrieval::journal;
use crate::settings::ConnectSettings;

const DAY: i64 = 86_400_000;
/// 统计看最近几天
pub const STATS_DAYS: i64 = 7;

// ─── 目录范围 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// 「全部目录」模式：不限制
    All,
    /// 在允许范围里
    Allowed,
    /// 没有项目目录（`cwd` 为空、`/`、家目录）：只读写全局记忆
    NoProject,
    /// 不在允许范围
    Denied,
}

fn norm(p: &str) -> String {
    let p = crate::settings::expand_home(p.trim());
    let s = p.to_string_lossy();
    #[cfg(windows)]
    let s = s.replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if s.is_empty() {
        "/".into()
    } else {
        s
    }
}

fn under(p: &str, dir: &str) -> bool {
    p == dir || p.starts_with(&format!("{dir}/"))
}

/// 没有项目目录的调用方
pub fn no_project(cwd: Option<&str>) -> bool {
    match cwd.map(str::trim).filter(|c| !c.is_empty()) {
        None => true,
        Some(c) => {
            let c = norm(c);
            c == "/" || c == norm(&crate::config::get_home_dir().to_string_lossy())
        }
    }
}

/// 按给定配置判断一个目录（测试用；平时用 [`access`]）
pub fn access_with(cfg: &ConnectSettings, cwd: Option<&str>) -> Access {
    if cfg.scope == "all" {
        return Access::All;
    }
    if no_project(cwd) {
        return Access::NoProject;
    }
    let c = norm(cwd.unwrap_or_default());
    // 拿不准就当不允许：相对路径不认
    if (!c.starts_with('/') && !std::path::Path::new(&c).is_absolute()) || c.split('/').any(|p| p == "..") {
        return Access::Denied;
    }
    // worktree 跟主仓库一起判断
    let root = crate::workspace::main_root(&c).map(|p| norm(&p.to_string_lossy()));
    let dirs: Vec<String> = cfg.dirs.iter().map(|d| norm(d)).filter(|d| d != "/").collect();
    let hit = |d: &String| under(&c, d) || root.as_deref().is_some_and(|r| under(r, d));
    match cfg.scope.as_str() {
        "only" if dirs.iter().any(hit) => Access::Allowed,
        "only" => Access::Denied,
        _ if dirs.iter().any(hit) => Access::Denied,
        _ => Access::Allowed,
    }
}

pub fn access(cwd: Option<&str>) -> Access {
    access_with(&crate::settings::load().memory.connect, cwd)
}

/// 每日笔记条目 `- [Claude Code @ acme-shop] …` 的项目名
/// 项目名 → 目录：名字取 `space::project_of` 的项目名和目录名（每日笔记的标签用的是前者，老笔记可能是后者）
fn project_names(dirs: impl Iterator<Item = String>) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for d in dirs {
        let d = norm(&d);
        if d == "/" || no_project(Some(&d)) {
            continue;
        }
        let mut names = vec![super::space::project_of(&d).1];
        if let Some(n) = Path::new(&d).file_name() {
            names.push(n.to_string_lossy().to_string());
        }
        names.dedup();
        for n in names.into_iter().filter(|n| !n.is_empty()) {
            let v = out.entry(n).or_default();
            if !v.contains(&d) {
                v.push(d.clone());
            }
        }
    }
    out
}

fn note_tag_project(line: &str) -> Option<&str> {
    let t = line.trim_start().trim_start_matches("- ");
    let (tag, _) = t.strip_prefix('[')?.split_once(']')?;
    tag.split_once(" @ ").map(|(_, p)| p.trim()).filter(|p| !p.is_empty())
}

/// 一个项目目录在不在允许范围（`None` / 家目录 / `/` 算全局，总在）。后台整理、受控推送这类没有调用方目录的用它
pub fn dir_allowed(project_dir: Option<&str>) -> bool {
    dir_allowed_with(&crate::settings::load().memory.connect, project_dir)
}

pub fn dir_allowed_with(cfg: &ConnectSettings, project_dir: Option<&str>) -> bool {
    match project_dir.map(str::trim).filter(|p| !p.is_empty()) {
        None => true,
        Some(p) if no_project(Some(p)) => true,
        Some(p) => matches!(access_with(cfg, Some(p)), Access::All | Access::Allowed),
    }
}

/// 外部调用方（MCP / REST / 命令行 / 钩子）能看到哪些数据（08 第九节「目录范围」的统一出口）：
/// - 「全部目录」：都能看；
/// - 范围外的调用方：只看全局（没有项目目录的）数据；
/// - 范围内 / 没有项目目录的调用方：全局 + 允许范围里的项目，排除目录（或白名单外）的一概看不到。
///
/// 记忆按 `project_dir` 判断；会话片段按会话的项目目录；笔记、问题页按空间（空间里任何一个目录不允许，整个空间都不给）。
/// 按目录缓存判断结果（`access_with` 要往上找 `.git`）
#[derive(Debug, Clone)]
pub struct Scope {
    cfg: ConnectSettings,
    caller: Access,
    dirs: std::sync::Arc<std::sync::Mutex<HashMap<String, bool>>>,
    /// 库里登记过的项目：项目名 → 目录（每日笔记的 `[Agent @ 项目名]` 只有名字，要靠它找回目录再按目录判断）
    projects: std::sync::Arc<std::sync::OnceLock<HashMap<String, Vec<String>>>>,
    /// 第一次用到时从库里读项目（`for_caller` 开；单测用 [`Scope::with_projects`] 直接给）
    load_projects: bool,
}

impl Scope {
    /// 按当前设置和调用方目录
    pub fn for_caller(cwd: Option<&str>) -> Scope {
        Scope { load_projects: true, ..Scope::with(crate::settings::load().memory.connect, cwd) }
    }

    pub fn with(cfg: ConnectSettings, cwd: Option<&str>) -> Scope {
        let caller = access_with(&cfg, cwd);
        Scope { cfg, caller, dirs: Default::default(), projects: Default::default(), load_projects: false }
    }

    /// 指定库里登记过的项目目录（单测用；正式调用从空间表和记忆的项目目录读）
    pub fn with_projects(self, dirs: &[&str]) -> Scope {
        let _ = self.projects.set(project_names(dirs.iter().map(|d| d.to_string())));
        self
    }

    fn projects(&self) -> &HashMap<String, Vec<String>> {
        self.projects.get_or_init(|| {
            if !self.load_projects {
                return HashMap::new();
            }
            let Ok(conn) = store::open() else { return HashMap::new() };
            let mut dirs: Vec<String> = super::space::list(&conn).unwrap_or_default().into_iter().flat_map(|s| s.project_dirs).collect();
            if let Ok(mut stmt) = conn.prepare("SELECT DISTINCT project_dir FROM memory_item WHERE project_dir IS NOT NULL AND project_dir != ''") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    dirs.extend(rows.flatten());
                }
            }
            project_names(dirs.into_iter())
        })
    }

    /// 没有任何限制（「全部目录」）
    pub fn unrestricted(&self) -> bool {
        self.caller == Access::All
    }

    pub fn caller(&self) -> Access {
        self.caller
    }

    /// 这个项目目录的数据能不能给调用方
    pub fn sees(&self, project_dir: Option<&str>) -> bool {
        if self.caller == Access::All {
            return true;
        }
        let global = project_dir.map(str::trim).filter(|p| !p.is_empty()).is_none_or(|p| no_project(Some(p)));
        if global {
            return true;
        }
        if self.caller == Access::Denied {
            return false;
        }
        let p = project_dir.unwrap_or_default().trim().to_string();
        if let Some(v) = self.dirs.lock().ok().and_then(|m| m.get(&p).copied()) {
            return v;
        }
        let v = dir_allowed_with(&self.cfg, Some(&p));
        if let Ok(mut m) = self.dirs.lock() {
            m.insert(p, v);
        }
        v
    }

    pub fn sees_item(&self, m: &store::MemoryItem) -> bool {
        self.sees(m.project_dir.as_deref())
    }

    /// 空间（笔记、问题页）：`None` / `global` 是全局；其余要求空间登记的每个目录都在范围里
    pub fn sees_space(&self, conn: &rusqlite::Connection, space_id: Option<&str>) -> bool {
        if self.caller == Access::All {
            return true;
        }
        let Some(sp) = space_id.map(str::trim).filter(|s| !s.is_empty() && *s != "global") else { return true };
        if self.caller == Access::Denied {
            return false;
        }
        let dirs = super::space::dirs_of(conn, sp);
        // 没登记目录的空间（不是 global）：白名单下不在任何允许目录里，不给；排除模式下没碰到排除目录，给
        if dirs.is_empty() {
            return self.cfg.scope != "only";
        }
        dirs.iter().all(|d| self.sees(Some(d)))
    }

    /// 笔记块的空间字段是逗号分隔的多个空间：每个都要能看
    pub fn sees_spaces(&self, conn: &rusqlite::Connection, spaces: Option<&str>) -> bool {
        match spaces.map(str::trim).filter(|s| !s.is_empty()) {
            None => true,
            Some(list) => list.split(',').all(|s| self.sees_space(conn, Some(s.trim()))),
        }
    }

    /// 每日笔记条目前缀 `[Agent @ 项目名]` 里的项目名（`space::project_of` 的名字）能不能给调用方
    pub fn sees_project_name(&self, name: &str) -> bool {
        let name = name.trim();
        match self.caller {
            Access::All => true,
            _ if name.is_empty() => true,
            Access::Denied => false,
            _ => {
                // 库里登记过这个名字的项目：按它的目录判断（目录范围配的是父目录时，子项目名和配置里的目录名对不上）；
                // 同名项目有一个看不到就不给
                if let Some(dirs) = self.projects().get(name) {
                    return dirs.iter().all(|d| self.sees(Some(d)));
                }
                // 没登记过的名字：只能和目录范围里配置的目录名比
                let hit = self.cfg.dirs.iter().map(|d| norm(d)).filter(|d| d != "/").any(|d| super::space::project_of(&d).1 == name || Path::new(&d).file_name().is_some_and(|n| n.to_string_lossy() == name));
                if self.cfg.scope == "only" {
                    hit
                } else {
                    !hit
                }
            }
        }
    }

    /// 一段每日笔记文字里有没有看不到的项目的条目
    pub fn sees_note_text(&self, text: &str) -> bool {
        self.unrestricted() || text.lines().all(|l| note_tag_project(l).is_none_or(|p| self.sees_project_name(p)))
    }

    /// 去掉每日笔记里看不到的项目的条目（连同它下面缩进的子行）；`## 主题` 节里的条目全被去掉的，整节（含标题）去掉
    pub fn strip_note(&self, content: &str) -> String {
        if self.unrestricted() {
            return content.to_string();
        }
        let mut out: Vec<&str> = Vec::new();
        let mut section: Vec<&str> = Vec::new();
        let (mut removed, mut kept) = (0usize, 0usize);
        fn flush<'a>(section: &mut Vec<&'a str>, removed: usize, kept: usize, out: &mut Vec<&'a str>) {
            if !(removed > 0 && kept == 0) {
                out.append(section);
            }
            section.clear();
        }
        let mut skipping: Option<usize> = None;
        for line in content.lines() {
            if line.starts_with("## ") {
                flush(&mut section, removed, kept, &mut out);
                (removed, kept, skipping) = (0, 0, None);
                section.push(line);
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if let Some(level) = skipping {
                if line.trim().is_empty() || indent > level {
                    continue;
                }
                skipping = None;
            }
            match note_tag_project(line) {
                Some(p) if !self.sees_project_name(p) => {
                    removed += 1;
                    skipping = Some(indent);
                    continue;
                }
                Some(_) => kept += 1,
                None if line.trim_start().starts_with("- ") => kept += 1,
                None => {}
            }
            section.push(line);
        }
        flush(&mut section, removed, kept, &mut out);
        out.join("\n")
    }

    /// 按 ID 读写一条记忆前检查（memory_get / explain / annotate / update / supersede）
    pub fn check_item(&self, m: &store::MemoryItem) -> Result<(), String> {
        if self.sees_item(m) {
            Ok(())
        } else {
            Err(format!("{} 属于不在智忆允许范围里的项目（设置 → 连接器 → 目录范围），不能读写", m.memory_id))
        }
    }
}

const DENIED: &str = "当前目录不在智忆的允许范围（设置 → 连接器 → 目录范围），这次不写入";

/// 写入前检查（MCP / REST / CLI 共用的 `write_one_in`）。`explicit`：调用方显式传的 project；
/// `project`：按默认规则算出的项目目录，没有项目目录的调用方没显式传时改成全局
pub fn check_write(cwd: Option<&str>, explicit: Option<&str>, project: &mut Option<String>) -> Result<(), String> {
    check_write_with(&crate::settings::load().memory.connect, cwd, explicit, project)
}

pub fn check_write_with(cfg: &ConnectSettings, cwd: Option<&str>, explicit: Option<&str>, project: &mut Option<String>) -> Result<(), String> {
    let explicit_ok = |p: &str| matches!(access_with(cfg, Some(p)), Access::All | Access::Allowed);
    match access_with(cfg, cwd) {
        Access::All => Ok(()),
        Access::Denied => Err(DENIED.into()),
        Access::Allowed => match explicit {
            Some(p) if !explicit_ok(p) => Err(format!("project {p} 不在智忆的允许范围，这次不写入")),
            _ => Ok(()),
        },
        Access::NoProject => match explicit {
            None => {
                // 没有项目目录：只写全局记忆
                *project = None;
                Ok(())
            }
            Some(p) if explicit_ok(p) && !no_project(Some(p)) => Ok(()),
            Some(p) => Err(format!("没有项目目录的调用方要写项目记忆，project 必须在允许范围里（{p} 不在）")),
        },
    }
}

/// 每日笔记追加前检查：不在允许范围的不写
pub fn check_note(cwd: Option<&str>) -> Result<(), String> {
    match access(cwd) {
        Access::Denied => Err(DENIED.into()),
        _ => Ok(()),
    }
}

/// 检索的范围：`None` 不改；`Some("global")` 只给全局记忆；`Some(目录)` 换成这个项目
pub fn search_project(cwd: Option<&str>, project_arg: Option<&str>) -> (Option<String>, bool) {
    search_project_with(&crate::settings::load().memory.connect, cwd, project_arg)
}

/// 返回（检索的 project 参数覆盖，要不要带历史会话 / 笔记区）
pub fn search_project_with(cfg: &ConnectSettings, cwd: Option<&str>, project_arg: Option<&str>) -> (Option<String>, bool) {
    let dir_arg = project_arg.filter(|p| !matches!(*p, "auto" | "strict" | "all" | "global" | ""));
    let allowed = |p: &str| matches!(access_with(cfg, Some(p)), Access::All | Access::Allowed) && !no_project(Some(p));
    match access_with(cfg, cwd) {
        Access::All => (None, true),
        Access::Allowed => match dir_arg {
            Some(p) if !allowed(p) => (Some("global".into()), true),
            // 允许范围里查「全部项目」：不能把范围外的项目带出来，退回自动（本项目 + 全局）
            _ if project_arg == Some("all") => (Some("auto".into()), true),
            _ => (None, true),
        },
        Access::NoProject => match dir_arg {
            Some(p) if allowed(p) => (Some(p.to_string()), true),
            _ => (Some("global".into()), true),
        },
        // 范围外：只给全局记忆，历史会话和笔记都不带
        Access::Denied => (Some("global".into()), false),
    }
}

// ─── 清单与备份 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub agent: String,
    /// hook / mcp / skill / guide
    pub part: String,
    pub path: String,
    /// MCP 服务名等（其他部分为空）
    #[serde(default)]
    pub key: String,
    pub at: i64,
}

fn manifest_path() -> PathBuf {
    crate::config::get_app_config_dir().join("connect").join("manifest.json")
}

pub fn manifest() -> Vec<Entry> {
    std::fs::read_to_string(manifest_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| serde_json::from_value(v["entries"].clone()).ok()).unwrap_or_default()
}

fn save_manifest(entries: &[Entry]) -> Result<(), String> {
    let p = manifest_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&json!({ "version": 1, "entries": entries })).map_err(|e| e.to_string())?;
    crate::config::atomic_write(&p, format!("{text}\n").as_bytes()).map_err(|e| e.to_string())
}

fn record(agent: &str, part: &str, path: &str, key: &str) {
    let mut all = manifest();
    all.retain(|e| !(e.agent == agent && e.part == part));
    all.push(Entry { agent: agent.into(), part: part.into(), path: path.into(), key: key.into(), at: journal::now_ms() });
    let _ = save_manifest(&all);
}

fn forget_entry(agent: &str, part: &str) {
    let mut all = manifest();
    let before = all.len();
    all.retain(|e| !(e.agent == agent && e.part == part));
    if all.len() != before {
        let _ = save_manifest(&all);
    }
}

fn entry(agent: &str, part: &str) -> Option<Entry> {
    manifest().into_iter().find(|e| e.agent == agent && e.part == part)
}

/// 第一次改动前备份（已有备份不覆盖，保留用户原始配置），再原子写入
fn backup_target(path: &Path) -> Result<(), String> {
    if path.exists() {
        let bak = PathBuf::from(format!("{}.mnemo-bak", path.display()));
        if !bak.exists() {
            std::fs::copy(path, &bak).map_err(|e| format!("备份 {} 失败：{e}", path.display()))?;
        }
    } else if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_backed(path: &Path, text: &str) -> Result<(), String> {
    backup_target(path)?;
    crate::config::atomic_write(path, text.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
}

// ─── MCP 注册 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpFormat {
    /// `{"mcpServers": {名: {command, args}}}`；`typed` 时多一个 `"type": "stdio"`（Claude Code）
    Json { typed: bool },
    /// Cline：多一个 `"disabled": false`
    Cline,
    /// Copilot CLI：`{"type": "local", command, args, tools: ["*"]}`
    Copilot,
    /// OpenCode：`{"mcp": {名: {"type": "local", "command": [程序], "enabled": true}}}`
    OpenCode,
    /// Codex：`config.toml` 的 `[mcp_servers.名]`
    Codex,
    Dsh,
}

struct McpTarget {
    agent: &'static str,
    path: PathBuf,
    /// 这个目录在 = 装了这个 Agent
    detect: PathBuf,
    format: McpFormat,
}

fn home() -> PathBuf {
    crate::config::get_home_dir()
}

/// 已确认格式和位置的（计划第九节第 3 小节）
fn mcp_targets() -> Vec<McpTarget> {
    let h = home();
    let claude_json = std::env::var_os("CLAUDE_CONFIG_DIR").map(|d| PathBuf::from(d).join(".claude.json")).unwrap_or_else(|| h.join(".claude.json"));
    let codex = crate::codex_config::get_codex_config_dir();
    let app_support = h.join("Library/Application Support");
    let t = |agent, path: PathBuf, detect: PathBuf, format| McpTarget { agent, path, detect, format };
    vec![
        t("dsh", crate::dsh_config::profile_path("desktop"), crate::dsh_config::data_dir().join("sessions"), McpFormat::Dsh),
        t("qoder_cn", h.join(".qoder-cn/settings.json"), h.join(".qoder-cn"), McpFormat::Json { typed: true }),
        t("workbuddy", hook::workbuddy_dir().join("mcp.json"), hook::workbuddy_dir(), McpFormat::Json { typed: true }),
        t("claude", claude_json, crate::config::get_claude_config_dir(), McpFormat::Json { typed: true }),
        t("codex", codex.join("config.toml"), codex.clone(), McpFormat::Codex),
        t("gemini", h.join(".gemini/settings.json"), h.join(".gemini/settings.json"), McpFormat::Json { typed: false }),
        t("agy", h.join(".gemini/config/mcp_config.json"), h.join(".gemini/config"), McpFormat::Json { typed: false }),
        t("cursor", h.join(".cursor/mcp.json"), h.join(".cursor"), McpFormat::Json { typed: false }),
        t("qwen", h.join(".qwen/settings.json"), h.join(".qwen"), McpFormat::Json { typed: false }),
        t("copilot", h.join(".copilot/mcp-config.json"), h.join(".copilot"), McpFormat::Copilot),
        t("kiro", h.join(".kiro/settings/mcp.json"), h.join(".kiro"), McpFormat::Json { typed: false }),
        t("opencode", h.join(".config/opencode/opencode.json"), h.join(".config/opencode"), McpFormat::OpenCode),
        t(
            "cline",
            app_support.join("Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json"),
            app_support.join("Code/User/globalStorage/saoudrizwan.claude-dev"),
            McpFormat::Cline,
        ),
        t("claude_desktop", app_support.join("Claude/claude_desktop_config.json"), app_support.join("Claude"), McpFormat::Json { typed: false }),
    ]
}

/// 计划里标「待实测」的：不写，只给可复制的配置（装好、确认格式后再加进上面的表）
const MCP_PENDING: [&str; 10] = ["droid", "codebuddy", "kimi", "trae", "trae_cn", "qoder", "windsurf", "zed", "goose", "warp"];

fn mcp_target(agent: &str) -> Option<McpTarget> {
    mcp_targets().into_iter().find(|t| t.agent == agent)
}

fn binary() -> Option<String> {
    crate::retrieval::api::mcp_binary().map(|p| p.to_string_lossy().into_owned())
}

fn server_value(format: McpFormat, bin: &str) -> Value {
    match format {
        McpFormat::Json { typed: true } => json!({ "type": "stdio", "command": bin, "args": [], "env": {} }),
        McpFormat::Json { typed: false } => json!({ "command": bin, "args": [] }),
        McpFormat::Cline => json!({ "command": bin, "args": [], "disabled": false }),
        McpFormat::Copilot => json!({ "type": "local", "command": bin, "args": [], "tools": ["*"] }),
        McpFormat::OpenCode => json!({ "type": "local", "command": [bin], "enabled": true }),
        McpFormat::Dsh => json!({ "type": "stdio", "command": bin, "args": [] }),
        McpFormat::Codex => json!({ "command": bin, "args": [] }),
    }
}

/// 一项服务的命令（字符串或数组的第一个）
fn command_of(v: &Value) -> Option<String> {
    match &v["command"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => a.first().and_then(|x| x.as_str()).map(str::to_string),
        _ => None,
    }
}

/// 是不是我们的服务：命令指向 mnemo-mcp
fn is_ours(cmd: Option<&str>) -> bool {
    cmd.and_then(|c| Path::new(c).file_name().map(|f| f.to_string_lossy().to_string())).is_some_and(|f| f.starts_with("mnemo-mcp"))
}

fn servers_key(format: McpFormat) -> &'static str {
    if format == McpFormat::OpenCode {
        "mcp"
    } else {
        "mcpServers"
    }
}

fn read_json(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(s) if s.trim().is_empty() => Ok(json!({})),
        Ok(s) => {
            let v: Value = serde_json::from_str(&s).map_err(|e| format!("{} 不是合法的 JSON（{e}），不改它", path.display()))?;
            if v.is_object() {
                Ok(v)
            } else {
                Err(format!("{} 不是 JSON 对象，不改它", path.display()))
            }
        }
        Err(_) => Ok(json!({})),
    }
}

fn read_toml(path: &Path) -> Result<toml_edit::DocumentMut, String> {
    let s = std::fs::read_to_string(path).unwrap_or_default();
    s.parse::<toml_edit::DocumentMut>().map_err(|e| format!("{} 不是合法的 TOML（{e}），不改它", path.display()))
}

/// 现在配置里的这一项：（命令，整项）
fn current_server(t: &McpTarget, name: &str) -> Result<Option<(Option<String>, Value)>, String> {
    if !t.path.exists() {
        return Ok(None);
    }
    if t.format == McpFormat::Dsh {
        let text = std::fs::read_to_string(&t.path).map_err(|e| e.to_string())?;
        let entry = crate::dsh_config::existing_mcp_entry(&text, name).map_err(|e| e.to_string())?;
        return Ok(entry.map(|row| {
            let cmd = row["config"]["command"].as_str().map(str::to_owned);
            (cmd, json!({"disabled": row["disabled"].as_bool().unwrap_or(false)}))
        }));
    }
    if t.format == McpFormat::Codex {
        let doc = read_toml(&t.path)?;
        let Some(item) = doc.get("mcp_servers").and_then(|s| s.get(name)) else { return Ok(None) };
        let cmd = item.get("command").and_then(|c| c.as_str()).map(str::to_string);
        let url = item.get("url").and_then(|c| c.as_str()).map(str::to_string);
        return Ok(Some((cmd.clone(), json!({ "command": cmd, "url": url }))));
    }
    let root = read_json(&t.path)?;
    Ok(root.get(servers_key(t.format)).and_then(|s| s.get(name)).map(|v| (command_of(v), v.clone())))
}

pub fn mcp_status(agent: &str) -> Value {
    let name = crate::settings::load().memory.connect.mcp_name;
    if MCP_PENDING.contains(&agent) {
        return json!({ "supported": false, "pending": true, "name": name, "manual": manual_snippet(&name) });
    }
    let Some(t) = mcp_target(agent) else { return json!({ "supported": false, "pending": false }) };
    let bin = binary();
    let (installed, ours, cmd, err) = match current_server(&t, &name) {
        Ok(Some((cmd, v))) => {
            // 同名的 HTTP 接入（url）也算我们的（手动加的 streamable HTTP）
            let http = v["url"].as_str().is_some_and(|u| u.contains("127.0.0.1") && u.contains("/mcp"));
            ((v["disabled"] != true && v["enabled"] != false) || !is_ours(cmd.as_deref()),
             is_ours(cmd.as_deref()) || http, cmd, None)
        }
        Ok(None) => (false, false, None, None),
        Err(e) => (false, false, None, Some(e)),
    };
    let up_to_date = installed && ours && (cmd.is_none() || cmd == bin);
    json!({
        "supported": true,
        "pending": false,
        "name": name,
        "path": t.path.to_string_lossy(),
        "detected": t.detect.exists() || t.path.exists(),
        "installed": installed && ours,
        "conflict": installed && !ours,
        "upToDate": up_to_date,
        "command": cmd,
        "managed": entry(agent, "mcp").is_some(),
        "error": err,
    })
}

/// 待实测的 Agent：给一段可复制的通用 JSON
fn manual_snippet(name: &str) -> Value {
    let bin = binary().unwrap_or_else(|| "mnemo-mcp".into());
    json!({ "mcpServers": { name: { "command": bin, "args": [] } } })
}

pub fn mcp_install(agent: &str) -> Result<Value, String> {
    if MCP_PENDING.contains(&agent) {
        return Err(format!("{} 的 MCP 配置位置还没在本机实测确认，先不自动写；可以复制配置手动添加", recall::agent_name(agent)));
    }
    let t = mcp_target(agent).ok_or("这个 Agent 不支持自动注册 MCP")?;
    let name = crate::settings::load().memory.connect.mcp_name;
    let bin = binary().ok_or("找不到 mnemo-mcp 程序（应和智忆放在一起），重新安装智忆后再试")?;
    install_target(&t, &name, &bin)?;
    record(agent, "mcp", &t.path.to_string_lossy(), &name);
    Ok(mcp_status(agent))
}

/// 把我们的服务合并写进一个配置文件（保留其他内容；同名的别人的服务就停下；已经一样就不写）
fn edit_dsh(t: &McpTarget, name: &str, spec: Option<&Value>) -> Result<(), String> {
    backup_target(&t.path)?;
    crate::dsh_config::sync_mcp_files_and_commit(
        std::slice::from_ref(&t.path), name, spec, || Ok(()),
    ).map_err(|e| e.to_string())
}

fn install_target(t: &McpTarget, name: &str, bin: &str) -> Result<(), String> {
    if let Some((cmd, v)) = current_server(t, name)? {
        let http = v["url"].as_str().is_some_and(|u| u.contains("127.0.0.1") && u.contains("/mcp"));
        if !is_ours(cmd.as_deref()) && !http {
            return Err(format!(
                "{} 里已经有一个叫「{name}」的 MCP 服务，不是智忆写的。请到 设置 → 连接器 → 一键接入 把「MCP 服务名」改成别的（比如 mnemo-memory）再试；工具名不受影响",
                t.path.display()
            ));
        }
        if http {
            // 用户手动接的 HTTP：不覆盖
            return Ok(());
        }
    }
    if t.format == McpFormat::Dsh {
        return edit_dsh(t, name, Some(&server_value(t.format, bin)));
    }
    if t.format == McpFormat::Codex {
        let mut doc = read_toml(&t.path)?;
        if doc.get("mcp_servers").is_none() {
            let mut tbl = toml_edit::Table::new();
            tbl.set_implicit(true);
            doc["mcp_servers"] = toml_edit::Item::Table(tbl);
        }
        let mut s = toml_edit::Table::new();
        s["command"] = toml_edit::value(bin);
        s["args"] = toml_edit::value(toml_edit::Array::new());
        doc["mcp_servers"][name] = toml_edit::Item::Table(s);
        let next = doc.to_string();
        if std::fs::read_to_string(&t.path).ok().as_deref() != Some(next.as_str()) {
            write_backed(&t.path, &next)?;
        }
    } else {
        let mut server = server_value(t.format, bin);
        let mut root = read_json(&t.path)?;
        let key = servers_key(t.format);
        if !root.get(key).is_some_and(Value::is_object) {
            root[key] = json!({});
        }
        if matches!(t.agent, "workbuddy" | "qoder_cn") {
            if let Some(existing) = root[key].get(name) {
                server = existing.clone();
                server["command"] = json!(bin);
                server["type"] = json!("stdio");
                if server["disabled"] == true { server["disabled"] = json!(false); }
                if server["enabled"] == false { server["enabled"] = json!(true); }
            }
            if t.agent == "workbuddy" {
                if server["env"].is_null() { server["env"] = json!({}); }
                if !server["env"].is_object() { return Err("MCP env 格式错误".into()); }
                server["env"]["MNEMO_CLIENT"] = json!("workbuddy");
            }
        }
        if root[key].get(name) != Some(&server) {
            root[key][name] = server;
            let text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            write_backed(&t.path, &format!("{text}\n"))?;
        }
    }
    Ok(())
}

/// 去掉我们的那一项（不是我们的不动）；返回有没有改
fn uninstall_target(t: &McpTarget, name: &str) -> Result<bool, String> {
    let Some((cmd, _)) = current_server(t, name)? else { return Ok(false) };
    if t.format == McpFormat::Dsh && is_ours(cmd.as_deref()) {
        return edit_dsh(t, name, None).map(|()| true);
    }
    if !is_ours(cmd.as_deref()) {
        return Ok(false);
    }
    if t.format == McpFormat::Codex {
        let mut doc = read_toml(&t.path)?;
        if let Some(tbl) = doc.get_mut("mcp_servers").and_then(|s| s.as_table_like_mut()) {
            tbl.remove(name);
            if tbl.is_empty() {
                doc.remove("mcp_servers");
            }
        }
        if doc.as_table().is_empty() {
            return restore_empty(&t.path);
        }
        write_backed(&t.path, &doc.to_string())?;
    } else {
        let mut root = read_json(&t.path)?;
        let key = servers_key(t.format);
        if let Some(obj) = root.get_mut(key).and_then(Value::as_object_mut) {
            obj.remove(name);
            if obj.is_empty() {
                root.as_object_mut().map(|r| r.remove(key));
            }
        }
        if root.as_object().is_some_and(|r| r.is_empty()) {
            return restore_empty(&t.path);
        }
        let text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
        write_backed(&t.path, &format!("{text}\n"))?;
    }
    Ok(true)
}

/// 卸载后配置文件里只剩一个空壳：接入前没有这个文件（没有 `.mnemo-bak`）就删掉，接入前是空文件就还原成空文件，
/// 让卸载后的状态和接入前一致
fn restore_empty(path: &Path) -> Result<bool, String> {
    let bak = PathBuf::from(format!("{}.mnemo-bak", path.display()));
    match std::fs::read_to_string(&bak) {
        Err(_) => std::fs::remove_file(path).map_err(|e| format!("删除 {} 失败：{e}", path.display()))?,
        Ok(orig) if orig.trim().is_empty() || orig.trim() == "{}" => {
            crate::config::atomic_write(path, orig.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?
        }
        // 接入前有内容（理论上不会走到这里：内容都留在文件里了）：写个空对象，不去猜
        Ok(_) => crate::config::atomic_write(path, b"{}\n").map_err(|e| format!("写入 {} 失败：{e}", path.display()))?,
    }
    Ok(true)
}

/// 只删清单里记着的、而且确实是我们的那一项
pub fn mcp_uninstall(agent: &str) -> Result<Value, String> {
    let Some(e) = entry(agent, "mcp") else {
        return Err("清单里没有智忆写过的 MCP 服务，不动（可能是手动添加的，请手动删除）".into());
    };
    let t = mcp_target(agent).ok_or("这个 Agent 不支持自动注册 MCP")?;
    let name = if e.key.is_empty() { crate::settings::load().memory.connect.mcp_name } else { e.key.clone() };
    uninstall_target(&t, &name)?;
    forget_entry(agent, "mcp");
    Ok(mcp_status(agent))
}

/// 智忆升级、程序挪了位置：把清单里记着的 MCP 服务路径一起刷新（钩子有 `hook::refresh_installed`）
pub fn refresh_mcp() -> usize {
    let mut n = 0;
    for e in manifest().into_iter().filter(|e| e.part == "mcp") {
        let st = mcp_status(&e.agent);
        // 开发构建：已经指向正式版的不改成 target/debug
        let keep = st["command"].as_str().is_some_and(super::cli::keep_release_ref);
        if !keep && st["installed"].as_bool() == Some(true) && st["upToDate"].as_bool() != Some(true) && st["command"].is_string() && mcp_install(&e.agent).is_ok() {
            n += 1;
        }
    }
    n
}

/// 一个配置文件里把我们的服务从旧名挪到新名：先按新名写（撞上别人的同名服务就停下、旧名保留），再删旧名
fn rename_target(t: &McpTarget, old: &str, new: &str, bin: &str) -> Result<(), String> {
    install_target(t, new, bin)?;
    uninstall_target(t, old)?;
    Ok(())
}

/// 改「MCP 服务名」：存设置，清单里智忆写过的服务跟着改名；某一家改不了（新名撞上别人的服务）就留着旧名报出来
pub fn rename_mcp(new_name: &str) -> Result<Value, String> {
    let mut s = crate::settings::load();
    let old = s.memory.connect.mcp_name.clone();
    let name = ConnectSettings { mcp_name: new_name.to_string(), ..Default::default() }.sanitized().mcp_name;
    if name != new_name.trim() {
        return Err("MCP 服务名只能用字母、数字、- 和 _，最长 40 个字符".into());
    }
    let mut renamed = 0;
    let mut failed: Vec<Value> = Vec::new();
    if name != old {
        s.memory.connect.mcp_name = name.clone();
        crate::settings::save(s).map_err(|e| e.to_string())?;
        let bin = binary();
        for e in manifest().into_iter().filter(|e| e.part == "mcp") {
            let Some(t) = mcp_target(&e.agent) else { continue };
            let old_key = if e.key.is_empty() { old.clone() } else { e.key.clone() };
            if old_key == name {
                continue;
            }
            let r = bin.as_deref().ok_or_else(|| "找不到 mnemo-mcp 程序（应和智忆放在一起），重新安装智忆后再试".to_string()).and_then(|b| rename_target(&t, &old_key, &name, b));
            match r {
                Ok(()) => {
                    record(&e.agent, "mcp", &t.path.to_string_lossy(), &name);
                    renamed += 1;
                }
                Err(err) => failed.push(json!({ "agent": e.agent, "name": recall::agent_name(&e.agent), "error": err })),
            }
        }
    }
    // 说明和会话开始注入的那句话里写着服务名
    if name != old {
        let _ = guide::refresh_installed();
    }
    Ok(json!({ "renamed": renamed, "failed": failed, "overview": overview() }))
}

// ─── 总览、统计、等级 ────────────────────────────────────────────────────────

/// 会话能被智忆直接读到的 Agent（`session_manager` 的解析器，加上外壳应用 ZCode）
pub const READABLE: [&str; 20] = ["codex", "claude", "qoder", "qoder_cn", "qwenwork", "opencode", "openclaw", "hermes", "copilot", "mcode", "pi", "qwen", "cursor", "kiro", "octop", "dsh", "agy", "workbuddy", "kimi", "zcode"];

/// 会话能读到（解析器，或者钩子回写已经有了内容）
pub fn readable(agent: &str) -> bool {
    READABLE.contains(&agent) || crate::session_manager::providers::custom::has_captured(agent)
}

/// 接入等级
pub fn level(hook: bool, mcp: bool, readable: bool) -> &'static str {
    match (hook, mcp, readable) {
        (true, true, true) => "A",
        (_, true, true) => "B",
        (_, true, false) => "C",
        (_, false, true) => "D",
        _ => "E",
    }
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub starts: i64,
    pub recalls: i64,
    pub injected_chars: i64,
    pub mcp_calls: i64,
    pub connections: i64,
    pub failed_calls: i64,
    pub writes: i64,
    pub annotations: i64,
    pub last_at: Option<i64>,
}

/// 每个 Agent 最近 `days` 天：启动注入、提问召回、注入字数、MCP 调用、写入、标注
pub fn stats(days: i64) -> HashMap<String, Stats> {
    let since = journal::now_ms() - days * DAY;
    let mut out: HashMap<String, Stats> = HashMap::new();
    if let Ok(conn) = store::open() {
        if let Ok(mut st) = conn.prepare("SELECT agent, status, COUNT(*), COALESCE(SUM(injected_chars), 0), MAX(created_at) FROM recall_log WHERE created_at >= ?1 AND status IN ('start', 'ok') GROUP BY agent, status") {
            let rows = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<i64>>(4)?)));
            for (agent, status, n, chars, last) in rows.into_iter().flatten().flatten() {
                let s = out.entry(agent).or_default();
                if status == "start" {
                    s.starts += n;
                } else {
                    s.recalls += n;
                }
                s.injected_chars += chars;
                s.last_at = s.last_at.max(last);
            }
        }
        if let Ok(mut st) = conn.prepare("SELECT actor, op, COUNT(*), MAX(created_at) FROM memory_version WHERE created_at >= ?1 AND actor LIKE 'agent:%' AND op IN ('create', 'annotate', 'corroborate') GROUP BY actor, op") {
            let rows = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?)));
            for (actor, op, n, last) in rows.into_iter().flatten().flatten() {
                let Some(agent) = super::mcp_tools::agent_of(actor.strip_prefix("agent:")) else { continue };
                let s = out.entry(agent).or_default();
                if op == "annotate" {
                    s.annotations += n;
                } else {
                    s.writes += n;
                }
                s.last_at = s.last_at.max(last);
            }
        }
    }
    if let Ok(j) = journal::open() {
        if let Ok(mut st) = j.prepare("SELECT client_name, COUNT(*) FROM mcp_connection WHERE started_at >= ?1 GROUP BY client_name") {
            let rows = st.query_map([since], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)));
            for (client, n) in rows.into_iter().flatten().flatten() {
                if let Some(agent) = super::mcp_tools::agent_of(client.as_deref()) {
                    out.entry(agent).or_default().connections += n;
                }
            }
        }
        if let Ok(mut st) = j.prepare("SELECT c.client_name, COUNT(*), MAX(t.created_at), t.status = 'ok' FROM tool_call t JOIN mcp_connection c ON c.conn_id = t.conn_id WHERE t.created_at >= ?1 GROUP BY c.client_name, t.status") {
            let rows = st.query_map([since], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, bool>(3)?)));
            for (client, n, last, ok) in rows.into_iter().flatten().flatten() {
                let Some(agent) = super::mcp_tools::agent_of(client.as_deref()) else { continue };
                let s = out.entry(agent).or_default();
                if ok { s.mcp_calls += n; } else { s.failed_calls += n; }
                s.last_at = s.last_at.max(last);
            }
        }
    }
    out
}

fn by_agent(list: &Value) -> HashMap<String, Value> {
    list.as_array().into_iter().flatten().filter_map(|v| v["agent"].as_str().map(|a| (a.to_string(), v.clone()))).collect()
}

/// 连接器中心「一键接入」的总览：每个 Agent 一行
pub fn overview() -> Value {
    let cfg = crate::settings::load().memory.connect;
    let hooks = by_agent(&hook::statuses());
    let guides = by_agent(&guide::statuses()["targets"]);
    let skills = by_agent(&skill::statuses()["targets"]);
    let stats = stats(STATS_DAYS);
    let mut ids: Vec<String> = Vec::new();
    let mut push = |a: &str| {
        if !ids.iter().any(|x| x == a) && a != "agents" {
            ids.push(a.to_string());
        }
    };
    hook::AGENTS.iter().for_each(|a| push(a));
    mcp_targets().iter().for_each(|t| push(t.agent));
    MCP_PENDING.iter().for_each(|a| push(a));
    guides.keys().for_each(|a| push(a));
    skills.keys().for_each(|a| push(a));
    READABLE.iter().for_each(|a| push(a));
    let captured: HashSet<String> = hook::CAPTURE_AGENTS.iter().map(|s| s.to_string()).collect();
    let mut rows: Vec<Value> = Vec::new();
    for id in ids {
        let hook_st = hooks.get(&id).cloned();
        let mcp = mcp_status(&id);
        let guide_st = guides.get(if id == "gemini" { "agy" } else { id.as_str() }).cloned();
        let skill_st = skills.get(&id).cloned();
        let hook_on = hook_st.as_ref().is_some_and(|h| h["installed"].as_bool() == Some(true));
        let mcp_on = mcp["installed"].as_bool() == Some(true);
        let can_read = readable(&id);
        let detected = [hook_st.as_ref(), Some(&mcp), guide_st.as_ref(), skill_st.as_ref()].into_iter().flatten().any(|v| v["detected"].as_bool() == Some(true));
        let st = stats.get(&id).cloned().unwrap_or_default();
        let triggered = st.starts + st.recalls + st.mcp_calls + st.writes + st.annotations > 0;
        let ever = hook_st.as_ref().is_some_and(|h| h["lastTriggered"].is_object()) || st.starts + st.recalls > 0;
        let hint = if hook_on && !ever {
            Some("装了却从没触发过：去检查（钩子的「检查」能实际跑一次）")
        } else {
            None
        };
        rows.push(json!({
            "agent": id,
            "name": recall::agent_name(&id),
            "detected": detected,
            "hook": hook_st.map(|h| json!({ "supported": true, "installed": h["installed"], "upToDate": h["upToDate"], "configPath": h["configPath"], "capture": captured.contains(&id), "captureReplies": captured.contains(&id) && hook::capture_stop(&id).is_some() })).unwrap_or(json!({ "supported": false })),
            "mcp": mcp,
            "guide": guide_st.map(|g| json!({ "supported": true, "installed": g["installed"], "upToDate": g["upToDate"], "path": g["path"] })).unwrap_or(json!({ "supported": false })),
            "skill": skill_st.map(|s| json!({ "supported": true, "installed": s["installed"], "upToDate": s["upToDate"], "path": s["path"] })).unwrap_or(json!({ "supported": false })),
            "readable": can_read,
            "level": level(hook_on, mcp_on, can_read),
            "stats": st,
            "active": triggered,
            "hint": hint,
            "inject": cfg.strategy(&id),
            "push": cfg.push.get(&id).copied().unwrap_or(false),
            "pushSupported": super::push::supported(&id),
        }));
    }
    // 检测到的排前面，再按等级
    // 检测到的在前，其余保持固定顺序：不按接入等级排，否则一拨开关这一行就跳走了
    rows.sort_by_key(|r| r["detected"].as_bool() != Some(true));
    json!({
        "agents": rows,
        "mcpName": cfg.mcp_name,
        "scope": { "mode": cfg.scope, "dirs": cfg.dirs },
        "binary": binary(),
        "manifest": manifest_path().to_string_lossy(),
        "statsDays": STATS_DAYS,
    })
}

/// 四件事里要做哪几件
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Parts {
    pub hook: bool,
    pub mcp: bool,
    pub skill: bool,
    pub guide: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Parts { hook: true, mcp: true, skill: true, guide: true }
    }
}

/// 接入（`enable`）或断开一个 Agent 的几件事；返回每件的结果
pub fn apply(agent: &str, parts: Parts, enable: bool) -> Value {
    let mut results = BTreeMap::new();
    let mut put = |part: &str, r: Result<Option<String>, String>| {
        results.insert(part.to_string(), match r {
            Ok(path) => json!({ "ok": true, "path": path }),
            Err(e) => json!({ "ok": false, "error": e }),
        });
    };
    if parts.hook && hook::spec_supported(agent) {
        let r = if enable { hook::install(agent) } else { hook::uninstall(agent) };
        let path = hook::config_path(agent).map(|p| p.to_string_lossy().into_owned());
        if r.is_ok() {
            if enable {
                record(agent, "hook", path.as_deref().unwrap_or_default(), "");
            } else {
                forget_entry(agent, "hook");
            }
        }
        put("hook", r.map(|_| path));
    }
    if parts.mcp && (mcp_target(agent).is_some() || MCP_PENDING.contains(&agent)) {
        let r = if enable { mcp_install(agent) } else { mcp_uninstall(agent) };
        put("mcp", r.map(|v| v["path"].as_str().map(str::to_string)));
    }
    if parts.skill && skill::targets().iter().any(|t| t.agent == agent) {
        let r = skill::set(agent, enable);
        let path = skill::targets().into_iter().find(|t| t.agent == agent).map(|t| t.path.to_string_lossy().into_owned());
        if r.is_ok() {
            if enable {
                record(agent, "skill", path.as_deref().unwrap_or_default(), "");
            } else {
                forget_entry(agent, "skill");
            }
        }
        put("skill", r.map(|_| path));
        // 说明文字里写了「见 mnemo skill」：技能装上 / 卸掉后，已经写进别家的说明跟着刷新
        let _ = guide::refresh_installed();
    }
    let guide_agent = if agent == "gemini" { "agy" } else { agent };
    if parts.guide && guide::targets().iter().any(|t| t.agent == guide_agent) {
        let r = guide::set(guide_agent, enable);
        let path = guide::targets().into_iter().find(|t| t.agent == guide_agent).map(|t| t.path.to_string_lossy().into_owned());
        if r.is_ok() {
            if enable {
                record(agent, "guide", path.as_deref().unwrap_or_default(), "");
            } else {
                forget_entry(agent, "guide");
            }
        }
        put("guide", r.map(|_| path));
    }
    json!({ "agent": agent, "name": recall::agent_name(agent), "results": results })
}

/// 技能目录改过位置（Antigravity 从 `~/.gemini/skills/` 挪到 `~/.gemini/config/skills/`，旧位置归 Gemini CLI）：
/// 清单里按旧位置记着的，在新位置补装一份；旧位置的文件留给 Gemini CLI，清单里改记到它名下（卸载时一起删）。返回补装了几个
pub fn migrate_skill_targets() -> usize {
    let mut n = 0;
    for e in manifest().into_iter().filter(|e| e.part == "skill") {
        let Some(t) = skill::targets().into_iter().find(|t| t.agent == e.agent) else { continue };
        let now = t.path.to_string_lossy().into_owned();
        if e.path == now {
            continue;
        }
        if let Some(owner) = skill::targets().into_iter().find(|x| x.path.to_string_lossy() == e.path) {
            if entry(owner.agent, "skill").is_none() && owner.path.is_file() {
                record(owner.agent, "skill", &e.path, "");
            }
        }
        if skill::set(&e.agent, true).is_ok() {
            record(&e.agent, "skill", &now, "");
            n += 1;
        }
    }
    n
}

/// 「全部接入」：只对检测到的 Agent；`agents` 为空 = 全部检测到的
pub fn connect_all(agents: &[String], parts: Parts) -> Value {
    let ov = overview();
    let rows: Vec<Value> = ov["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["detected"].as_bool() == Some(true))
        .filter(|r| agents.is_empty() || r["agent"].as_str().is_some_and(|a| agents.iter().any(|x| x == a)))
        .cloned()
        .collect();
    let mut out = Vec::new();
    for r in rows {
        let agent = r["agent"].as_str().unwrap_or_default();
        // 待实测的 MCP 不算失败，只跳过
        let p = Parts { mcp: parts.mcp && r["mcp"]["supported"].as_bool() == Some(true), ..parts };
        out.push(apply(agent, p, true));
    }
    // 通用技能目录 ~/.agents/skills（不对应某一个 Agent，总览里没有它这一行）：全部接入时一起装
    if parts.skill && agents.is_empty() && skill::set("agents", true).is_ok() {
        if let Some(t) = skill::targets().into_iter().find(|t| t.agent == "agents") {
            record("agents", "skill", &t.path.to_string_lossy(), "");
        }
    }
    let failed = out.iter().filter(|r| r["results"].as_object().is_some_and(|m| m.values().any(|x| x["ok"] == false))).count();
    json!({ "results": out, "failed": failed, "overview": overview() })
}

/// 设置页：改一个 Agent 的注入策略 / 受控推送
pub fn set_agent(agent: &str, patch: &Value) -> Result<Value, String> {
    let mut s = crate::settings::load();
    let mut st = s.memory.connect.strategy(agent);
    if let Some(v) = patch["start"].as_str() {
        if !matches!(v, "off" | "directory" | "recall") {
            return Err("会话开始的注入只能是 off / directory / recall".into());
        }
        st.start = v.into();
    }
    if let Some(v) = patch["prompt"].as_bool() {
        st.prompt = v;
    }
    s.memory.connect.inject.insert(agent.to_string(), st);
    if let Some(v) = patch["push"].as_bool() {
        if v && !super::push::supported(agent) {
            return Err("这个 Agent 没有可写的工作区规则文件，不能受控推送".into());
        }
        s.memory.connect.push.insert(agent.to_string(), v);
    }
    crate::settings::save(s).map_err(|e| e.to_string())?;
    if patch["push"].as_bool() == Some(false) {
        let _ = super::push::remove(agent);
    } else if patch["push"].as_bool() == Some(true) {
        let _ = super::push::refresh_one(agent);
    }
    Ok(overview())
}

/// 记录调用方没有项目目录时的提示（设置页用）
pub fn scope_note() -> &'static str {
    "没有项目目录的调用方（Claude 桌面版纯聊天、部分 Bot）只读写全局记忆；要写项目记忆必须显式传允许范围里的 project。如果主要是想挡住某几个敏感项目，用「排除目录」更顺手。"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cn_and_workbuddy_registration() {
        assert!(mcp_target("qoder").is_none());
        assert!(!MCP_PENDING.contains(&"qoder_cn"));
        let cn = mcp_target("qoder_cn").unwrap();
        assert_eq!(Some(cn.path.clone()), hook::config_path("qoder_cn"));
        assert_ne!(Some(cn.path), hook::config_path("qoder"));
        assert_eq!(mcp_target("workbuddy").unwrap().path, hook::workbuddy_dir().join("mcp.json"));
        let targets = skill::targets();
        let path = |id: &str| targets.iter().find(|t| t.agent == id).unwrap().path.clone();
        assert_ne!(path("qoder"), path("qoder_cn"));
        assert!(path("workbuddy").ends_with("skills/mnemo/SKILL.md"));
    }

    fn cfg(scope: &str, dirs: &[&str]) -> ConnectSettings {
        ConnectSettings { scope: scope.into(), dirs: dirs.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn scope_hides_excluded_projects_everywhere() {
        let ex = cfg("exclude", &["/w/secret"]);
        // 允许目录里的调用方：全局 + 别的允许项目，排除目录的看不到
        let a = Scope::with(ex.clone(), Some("/w/app"));
        assert!(a.sees(None) && a.sees(Some("/w/app")) && a.sees(Some("/w/other")));
        assert!(!a.sees(Some("/w/secret")) && !a.sees(Some("/w/secret/sub")));
        // 没有项目目录的调用方（Bot）：一样看不到排除目录
        let bot = Scope::with(ex.clone(), None);
        assert!(bot.sees(Some("/w/app")) && !bot.sees(Some("/w/secret")));
        // 范围外的调用方：只看全局
        let out = Scope::with(ex.clone(), Some("/w/secret"));
        assert!(out.sees(None) && !out.sees(Some("/w/app")));
        // 白名单
        let only = Scope::with(cfg("only", &["/w/app"]), Some("/w/app"));
        assert!(only.sees(Some("/w/app/x")) && !only.sees(Some("/w/other")));
        assert!(Scope::with(cfg("all", &[]), Some("/w/secret")).unrestricted());
        // 后台（每小时整理、受控推送）没有调用方，按目录本身
        assert!(dir_allowed_with(&ex, None) && dir_allowed_with(&ex, Some("/w/app")) && !dir_allowed_with(&ex, Some("/w/secret")));
    }

    #[test]
    fn scope_strips_hidden_projects_from_daily_notes() {
        let a = Scope::with(cfg("exclude", &["/w/secret"]), Some("/w/app"));
        let note = "---\ndate: 2026-12-10\n---\n\n## 保密项目的决定\n\n- [Claude Code @ secret] 客户 A 的价格\n  - 细节\n\n## 公开的\n\n- [Codex @ app] 端口 5173\n- [Claude Code @ secret] 夹带的一条\n\n## 人工\n\n- 自己写的\n";
        let out = a.strip_note(note);
        assert!(!out.contains("secret") && !out.contains("保密项目的决定") && !out.contains("细节"), "{out}");
        assert!(out.contains("端口 5173") && out.contains("## 公开的") && out.contains("自己写的"), "{out}");
        assert!(!a.sees_note_text("- [Claude Code @ secret] x") && a.sees_note_text("- [Codex @ app] y\n- 人工"));
    }

    #[test]
    fn note_project_names_resolve_through_registered_dirs() {
        // 排除的是父目录：子项目名和配置里的目录名对不上，要靠登记过的项目目录判断
        let ex = Scope::with(cfg("exclude", &["/w/secret-clients"]), Some("/w/app")).with_projects(&["/w/secret-clients/bank-alpha", "/w/app"]);
        assert!(!ex.sees_note_text("- [Codex @ bank-alpha] 报价"), "父目录被排除，子项目的笔记也不给");
        assert!(ex.sees_note_text("- [Codex @ app] 端口 5173"));
        assert!(!ex.strip_note("## t\n\n- [Codex @ bank-alpha] 报价\n").contains("报价"));
        // 白名单是父目录：子项目的笔记要给，白名单外的不给
        let only = Scope::with(cfg("only", &["/w/work"]), Some("/w/work/app")).with_projects(&["/w/work/app", "/w/other/tool"]);
        assert!(only.sees_note_text("- [Claude Code @ app] x"), "白名单父目录下的子项目不该被误删");
        assert!(!only.sees_note_text("- [Claude Code @ tool] y"));
        // 同名项目有一个看不到就不给
        let dup = Scope::with(cfg("exclude", &["/w/secret"]), None).with_projects(&["/w/secret/app", "/w/open/app"]);
        assert!(!dup.sees_note_text("- [Codex @ app] z"));
        // 没登记过的名字：退回和配置的目录名比
        let bare = Scope::with(cfg("exclude", &["/w/secret"]), Some("/w/app"));
        assert!(!bare.sees_note_text("- [Codex @ secret] a") && bare.sees_note_text("- [Codex @ unknown] b"));
    }

    #[test]
    fn spaces_without_dirs_follow_the_scope_mode() {
        let conn = store::test_conn();
        super::super::space::save(&conn, None, "loose", None, &[]).unwrap();
        super::super::space::save(&conn, None, "app", None, &["/w/app".to_string()]).unwrap();
        let only = Scope::with(cfg("only", &["/w/app"]), Some("/w/app"));
        assert!(!only.sees_space(&conn, Some("loose")), "白名单下没登记目录的空间不给");
        assert!(only.sees_space(&conn, Some("app")) && only.sees_space(&conn, Some("global")));
        let ex = Scope::with(cfg("exclude", &["/w/secret"]), Some("/w/app"));
        assert!(ex.sees_space(&conn, Some("loose")));
    }

    #[test]
    fn scope_modes_and_no_project_callers() {
        let all = cfg("all", &[]);
        assert_eq!(access_with(&all, Some("/w/secret")), Access::All);
        let only = cfg("only", &["/w/app"]);
        assert_eq!(access_with(&only, Some("/w/app")), Access::Allowed);
        assert_eq!(access_with(&only, Some("/w/app/src")), Access::Allowed);
        assert_eq!(access_with(&only, Some("/w/application")), Access::Denied, "前缀相同不算");
        assert_eq!(access_with(&only, Some("/w/other")), Access::Denied);
        assert_eq!(access_with(&only, None), Access::NoProject);
        assert_eq!(access_with(&only, Some("/")), Access::NoProject);
        assert_eq!(access_with(&only, Some(&crate::config::get_home_dir().to_string_lossy())), Access::NoProject);
        assert_eq!(access_with(&only, Some("relative/dir")), Access::Denied, "拿不准就当不允许");
        let ex = cfg("exclude", &["/w/secret"]);
        assert_eq!(access_with(&ex, Some("/w/secret/x")), Access::Denied);
        assert_eq!(access_with(&ex, Some("/w/app")), Access::Allowed);

        // 写入：范围外拒绝；没有项目目录只写全局，显式 project 要在范围里
        let mut p = Some("/w/other".to_string());
        assert!(check_write_with(&only, Some("/w/other"), None, &mut p).is_err());
        let mut p = Some("/".to_string());
        check_write_with(&only, Some("/"), None, &mut p).unwrap();
        assert_eq!(p, None, "没有项目目录的调用方写成全局");
        let mut p = Some("/w/app".to_string());
        check_write_with(&only, None, Some("/w/app"), &mut p).unwrap();
        assert_eq!(p.as_deref(), Some("/w/app"));
        let mut p = Some("/w/other".to_string());
        assert!(check_write_with(&only, None, Some("/w/other"), &mut p).is_err());
        let mut p = Some("/w/app".to_string());
        assert!(check_write_with(&only, Some("/w/app"), Some("/w/other"), &mut p).is_err(), "允许范围里也不能显式写到范围外");

        // 检索：没有项目目录只给全局；传允许的 project 带上那个项目；范围外只给全局、不带历史和笔记
        assert_eq!(search_project_with(&only, None, None), (Some("global".into()), true));
        assert_eq!(search_project_with(&only, None, Some("/w/app")), (Some("/w/app".into()), true));
        assert_eq!(search_project_with(&only, Some("/w/other"), None), (Some("global".into()), false));
        assert_eq!(search_project_with(&only, Some("/w/app"), Some("all")), (Some("auto".into()), true));
        assert_eq!(search_project_with(&all, None, None), (None, true));
    }

    #[test]
    fn worktree_follows_main_repo() {
        let root = std::env::temp_dir().join(format!("mnemo-wt-{}", journal::new_id("t")));
        let main = root.join("repo");
        let wt = root.join("wt-feature");
        std::fs::create_dir_all(main.join(".git/worktrees/feature")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/feature").display())).unwrap();
        let only = cfg("only", &[&main.to_string_lossy()]);
        assert_eq!(access_with(&only, Some(&wt.to_string_lossy())), Access::Allowed);
        let ex = cfg("exclude", &[&main.to_string_lossy()]);
        assert_eq!(access_with(&ex, Some(&wt.to_string_lossy())), Access::Denied);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn levels() {
        assert_eq!(level(true, true, true), "A");
        assert_eq!(level(false, true, true), "B");
        assert_eq!(level(true, true, false), "C");
        assert_eq!(level(false, false, true), "D");
        assert_eq!(level(false, false, false), "E");
    }

    #[test]
    fn dsh_desktop_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        let t = McpTarget { agent: "dsh", path, detect: dir.path().into(), format: McpFormat::Dsh };
        install_target(&t, "other", "foreign").unwrap();
        assert!(install_target(&t, "other", "mnemo-mcp").is_err());
        install_target(&t, "mnemo", "mnemo-mcp").unwrap();
        install_target(&t, "mnemo", "mnemo-mcp").unwrap();
        assert!(uninstall_target(&t, "mnemo").unwrap());
        assert!(current_server(&t, "mnemo").unwrap().is_none());
        assert_eq!(current_server(&t, "other").unwrap().unwrap().0.as_deref(), Some("foreign"));
    }

    #[test]
    fn mcp_merge_keeps_others_backs_up_and_stops_on_conflict() {
        let dir = std::env::temp_dir().join(format!("mnemo-mcp-{}", journal::new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = "/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp";
        // JSON：保留别人的服务和其他键，第一次改前备份，重复执行结果相同
        let p = dir.join("claude.json");
        std::fs::write(&p, "{\n  \"theme\": \"dark\",\n  \"mcpServers\": { \"pencil\": { \"command\": \"npx\" } }\n}\n").unwrap();
        let t = McpTarget { agent: "claude", path: p.clone(), detect: dir.clone(), format: McpFormat::Json { typed: true } };
        install_target(&t, "mnemo", bin).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["pencil"]["command"], "npx");
        assert_eq!(v["mcpServers"]["mnemo"]["command"], bin);
        assert_eq!(v["mcpServers"]["mnemo"]["type"], "stdio");
        let bak = dir.join("claude.json.mnemo-bak");
        assert!(std::fs::read_to_string(&bak).unwrap().contains("pencil") && !std::fs::read_to_string(&bak).unwrap().contains("mnemo-mcp"));
        let before = std::fs::read_to_string(&p).unwrap();
        install_target(&t, "mnemo", bin).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before, "重复执行结果相同");
        // 同名、不是我们的：停下
        let err = install_target(&t, "pencil", bin).unwrap_err();
        assert!(err.contains("MCP 服务名"), "{err}");
        // 卸载只删我们的
        assert!(uninstall_target(&t, "mnemo").unwrap());
        assert!(!uninstall_target(&t, "pencil").unwrap(), "别人的不删");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v["mcpServers"]["mnemo"].is_null() && v["mcpServers"]["pencil"].is_object());
        // Codex TOML：保留其他表
        let c = dir.join("config.toml");
        std::fs::write(&c, "model = \"x\"\n\n[mcp_servers.figma]\nurl = \"https://figma\"\n").unwrap();
        let tc = McpTarget { agent: "codex", path: c.clone(), detect: dir.clone(), format: McpFormat::Codex };
        install_target(&tc, "mnemo", bin).unwrap();
        let txt = std::fs::read_to_string(&c).unwrap();
        assert!(txt.contains("model = \"x\"") && txt.contains("[mcp_servers.figma]") && txt.contains("[mcp_servers.mnemo]") && txt.contains(bin), "{txt}");
        assert!(uninstall_target(&tc, "mnemo").unwrap());
        assert!(!std::fs::read_to_string(&c).unwrap().contains("mnemo-mcp"));
        // OpenCode：mcp 键、command 是数组；空文件当作 {}
        let o = dir.join("opencode.json");
        std::fs::write(&o, "").unwrap();
        let to = McpTarget { agent: "opencode", path: o.clone(), detect: dir.clone(), format: McpFormat::OpenCode };
        install_target(&to, "mnemo", bin).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&o).unwrap()).unwrap();
        assert_eq!(v["mcp"]["mnemo"]["command"][0], bin);
        // 卸载后只剩空壳：接入前是空文件就还原成空文件
        assert!(uninstall_target(&to, "mnemo").unwrap());
        assert_eq!(std::fs::read_to_string(&o).unwrap(), "");
        // 接入前没有这个文件：卸载后删掉
        let fresh = dir.join("fresh.json");
        let tf = McpTarget { agent: "claude", path: fresh.clone(), detect: dir.clone(), format: McpFormat::Json { typed: true } };
        install_target(&tf, "mnemo", bin).unwrap();
        assert!(fresh.exists() && !dir.join("fresh.json.mnemo-bak").exists());
        assert!(uninstall_target(&tf, "mnemo").unwrap());
        assert!(!fresh.exists(), "智忆新建的配置文件卸载后删掉");
        // Codex 只有我们一项、接入前没有文件：同样删掉
        let cf = dir.join("fresh.toml");
        let tcf = McpTarget { agent: "codex", path: cf.clone(), detect: dir.clone(), format: McpFormat::Codex };
        install_target(&tcf, "mnemo", bin).unwrap();
        assert!(uninstall_target(&tcf, "mnemo").unwrap());
        assert!(!cf.exists());
        // 坏 JSON 不改
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{ not json").unwrap();
        let tb = McpTarget { agent: "kiro", path: bad.clone(), detect: dir.clone(), format: McpFormat::Json { typed: false } };
        assert!(install_target(&tb, "mnemo", bin).is_err());
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json");
        // 改服务名：旧名删掉、新名写上；新名撞上别人的服务就停下，旧名保留
        install_target(&t, "mnemo", bin).unwrap();
        rename_target(&t, "mnemo", "mnemo-memory", bin).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v["mcpServers"]["mnemo"].is_null() && v["mcpServers"]["mnemo-memory"]["command"] == bin);
        assert!(rename_target(&t, "mnemo-memory", "pencil", bin).is_err());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v["mcpServers"]["mnemo-memory"].is_object() && v["mcpServers"]["pencil"]["command"] == "npx");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn server_values_and_ownership() {
        assert_eq!(server_value(McpFormat::OpenCode, "/a/mnemo-mcp")["command"][0], "/a/mnemo-mcp");
        assert_eq!(server_value(McpFormat::Json { typed: true }, "/a/mnemo-mcp")["type"], "stdio");
        assert!(is_ours(Some("/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp")));
        assert!(is_ours(command_of(&json!({ "command": ["/x/mnemo-mcp"] })).as_deref()));
        assert!(!is_ours(Some("npx")));
    }
}
