//! MCP / Skill 管理用到的应用类型与数据结构（移植自 cc-switch `app_config.rs`，MIT）。
//! 只保留 MCP、Skill 用到的部分；供应商、提示词等结构不在智忆里。
use serde::{Deserialize, Serialize};
use std::str::FromStr;

use crate::error::AppError;

/// 「启用到了哪些应用」的一组开关（Claude Desktop、OpenClaw 不参与）。
///
/// MCP 和 Skill 各生成一个同样的结构体；分成两个具名类型只是为了让 serde 的
/// 报错（`expected struct McpApps`）保持原样。
macro_rules! app_flags {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
        pub struct $name {
            #[serde(default)]
            pub mcode: bool,
            #[serde(default)]
            pub kimi: bool,
            #[serde(default)]
            pub dsh: bool,
            #[serde(default)]
            pub workbuddy: bool,
            #[serde(default)]
            pub agy: bool,
            #[serde(default)]
            pub copilot: bool,
            #[serde(default)]
            pub codebuddy: bool,
            #[serde(default)]
            pub zcode: bool,
            #[serde(default)]
            pub qoder: bool,
            #[serde(default)]
            pub claude: bool,
            #[serde(default)]
            pub codex: bool,
            #[serde(default)]
            pub gemini: bool,
            #[serde(default)]
            pub grokbuild: bool,
            #[serde(default)]
            pub opencode: bool,
            #[serde(default)]
            pub hermes: bool,
            #[serde(default)]
            pub pi: bool,
            #[serde(default)]
            pub omp: bool,
        }

        impl $name {
            /// [`Self::enabled_apps`] 的顺序：同步、移除都按它走，不要随意调整
            const ORDER: [AppType; 17] = [
                AppType::Claude,
                AppType::Codex,
                AppType::Gemini,
                AppType::GrokBuild,
                AppType::OpenCode,
                AppType::Agy,
                AppType::Copilot,
                AppType::Dsh,
                AppType::Kimi,
                AppType::WorkBuddy,
                AppType::Codebuddy,
                AppType::Mcode,
                AppType::Hermes,
                AppType::Pi,
                AppType::Omp,
                AppType::ZCode,
                AppType::Qoder,
            ];

            fn slot(&mut self, app: &AppType) -> Option<&mut bool> {
                match app {
                    AppType::Claude => Some(&mut self.claude),
                    AppType::Codex => Some(&mut self.codex),
                    AppType::Gemini => Some(&mut self.gemini),
                    AppType::GrokBuild => Some(&mut self.grokbuild),
                    AppType::OpenCode => Some(&mut self.opencode),
                    AppType::Hermes => Some(&mut self.hermes),
                    AppType::Mcode => Some(&mut self.mcode),
                    AppType::Kimi => Some(&mut self.kimi),
                    AppType::Dsh => Some(&mut self.dsh),
                    AppType::Pi => Some(&mut self.pi),
                    AppType::Omp => Some(&mut self.omp),
                    AppType::Agy => Some(&mut self.agy),
                    AppType::Copilot => Some(&mut self.copilot),
                    AppType::WorkBuddy => Some(&mut self.workbuddy),
                    AppType::Codebuddy => Some(&mut self.codebuddy),
                    AppType::ZCode => Some(&mut self.zcode),
                    AppType::Qoder => Some(&mut self.qoder),
                    AppType::OpenClaw | AppType::ClaudeDesktop => None,
                }
            }

            /// 检查指定应用是否启用
            pub fn is_enabled_for(&self, app: &AppType) -> bool {
                // 只维护一张 `slot` 映射表；读取时复制 17 个 bool 换取不写第二张表
                self.clone().slot(app).is_some_and(|enabled| *enabled)
            }

            /// 设置指定应用的启用状态（Claude Desktop、OpenClaw 忽略）
            pub fn set_enabled_for(&mut self, app: &AppType, enabled: bool) {
                if let Some(slot) = self.slot(app) {
                    *slot = enabled;
                }
            }

            /// 获取所有启用的应用列表
            pub fn enabled_apps(&self) -> Vec<AppType> {
                Self::ORDER
                    .into_iter()
                    .filter(|app| self.is_enabled_for(app))
                    .collect()
            }

            /// 检查是否所有应用都未启用
            pub fn is_empty(&self) -> bool {
                self.enabled_apps().is_empty()
            }

            /// 仅启用指定应用（其他应用设为禁用）
            pub fn only(app: &AppType) -> Self {
                let mut apps = Self::default();
                apps.set_enabled_for(app, true);
                apps
            }
        }
    };
}

app_flags!(
    /// MCP 服务器应用状态（标记应用到哪些客户端）
    McpApps
);
app_flags!(
    /// Skill 应用启用状态（标记 Skill 应用到哪些客户端）
    SkillApps
);

/// 已安装的 Skill（v3.10.0+ 统一结构）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledSkill {
    /// 唯一标识符（格式："owner/repo:directory" 或 "local:directory"）
    pub id: String,
    /// 显示名称
    pub name: String,
    /// 描述
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 安装目录名（在 SSOT 目录中的子目录名）
    pub directory: String,
    /// 仓库所在主机；缺省即 `github.com`，GitLab 仓库记实例的主机名
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_host: Option<String>,
    /// 仓库所有者（GitHub 用户/组织，或 GitLab 分组路径）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_owner: Option<String>,
    /// 仓库名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_name: Option<String>,
    /// 仓库分支
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_branch: Option<String>,
    /// README URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readme_url: Option<String>,
    /// 应用启用状态
    pub apps: SkillApps,
    /// 安装时间（Unix 时间戳）
    pub installed_at: i64,
    /// 内容哈希（SHA-256，用于更新检测）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// 最近更新时间（Unix 时间戳，0 = 从未更新）
    #[serde(default)]
    pub updated_at: i64,
}

/// 未管理的 Skill（在应用目录中发现但未被 CC Switch 管理）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnmanagedSkill {
    /// 目录名
    pub directory: String,
    /// 显示名称（从 SKILL.md 解析）
    pub name: String,
    /// 描述
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 在哪些应用目录中发现（如 ["claude", "codex"]）
    pub found_in: Vec<String>,
    /// 发现路径（首个匹配的完整路径）
    pub path: String,
}

/// MCP 服务器定义（v3.7.0 统一结构）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub server: serde_json::Value,
    pub apps: McpApps,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}


/// 应用类型。不走 serde：输出用 [`AppType::as_str`]，解析只走 [`FromStr`]（唯一的别名表）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AppType {
    Claude,
    ClaudeDesktop,
    Codex,
    Gemini,
    GrokBuild,
    OpenCode,
    OpenClaw,
    Hermes,
    Pi,
    Mcode,
    Kimi,
    Dsh,
    Agy,
    Omp,
    Copilot,
    WorkBuddy,
    Codebuddy,
    ZCode,
    Qoder,
}

/// 一个应用支持哪些功能。每个应用都在 [`AppType::spec`] 里写全每一项，新增应用时漏写
/// 就编译不过。前端 `src/config/appSpecs.ts` 的 `APP_SPECS` 有同样的几项，
/// `tests/config/appSpecs.json` 由这里的测试生成，前端测试拿它比对两边。
impl AppType {
    pub fn as_str(&self) -> &str {
        match self {
            AppType::Claude => "claude",
            AppType::ClaudeDesktop => "claude-desktop",
            AppType::Codex => "codex",
            AppType::Gemini => "gemini",
            AppType::GrokBuild => "grokbuild",
            AppType::OpenCode => "opencode",
            AppType::OpenClaw => "openclaw",
            AppType::Hermes => "hermes",
            AppType::Pi => "pi",
            AppType::Mcode => "mcode",
            AppType::Kimi => "kimi",
            AppType::Dsh => "dsh",
            AppType::Agy => "agy",
            AppType::Omp => "omp",
            AppType::Copilot => "copilot",
            AppType::WorkBuddy => "workbuddy",
            AppType::Codebuddy => "codebuddy",
            AppType::ZCode => "zcode",
            AppType::Qoder => "qoder",
        }
    }

    /// 应用全称（产品名，不翻译）。Claude 与 Claude Desktop、Pi 与 Oh My Pi
    /// 必须能区分，用户可见的错误文案和托盘菜单都用它，不要另建映射。
    pub fn display_name(&self) -> &'static str {
        match self {
            AppType::Claude => "Claude Code",
            AppType::ClaudeDesktop => "Claude Desktop",
            AppType::Codex => "Codex",
            AppType::Gemini => "Gemini CLI",
            AppType::GrokBuild => "Grok Build",
            AppType::OpenCode => "OpenCode",
            AppType::OpenClaw => "OpenClaw",
            AppType::Hermes => "Hermes",
            AppType::Pi => "Pi",
            AppType::Mcode => "MiniMax Code",
            AppType::Kimi => "Kimi Code",
            AppType::Dsh => "DeepSeek Harness",
            AppType::WorkBuddy => "WorkBuddy",
            AppType::Agy => "Antigravity",
            AppType::Omp => "Oh My Pi",
            AppType::Copilot => "Copilot CLI",
            AppType::Codebuddy => "CodeBuddy",
            AppType::ZCode => "ZCode",
            AppType::Qoder => "Qoder CLI",
        }
    }

    /// 所有应用，按默认顺序
    pub const ALL: [AppType; 19] = [
        AppType::Claude,
        AppType::ClaudeDesktop,
        AppType::Codex,
        AppType::Gemini,
        AppType::GrokBuild,
        AppType::OpenCode,
        AppType::OpenClaw,
        AppType::Hermes,
        AppType::Pi,
        AppType::Mcode,
        AppType::Kimi,
        AppType::Dsh,
        AppType::Agy,
        AppType::Omp,
        AppType::Copilot,
        AppType::WorkBuddy,
        AppType::Codebuddy,
        AppType::ZCode,
        AppType::Qoder,
    ];

    pub fn all() -> impl Iterator<Item = AppType> {
        Self::ALL.into_iter()
    }

    /// 按设置里的 `appOrder` 排好的全部应用（与前端 `orderAppIds` 同一规则）：保存的 ID
    /// 依次在前，不认识的和重复的忽略；没保存的应用插在默认顺序里它前一个应用之后，
    /// 前面都没有就放最前。
    pub fn ordered(saved: Option<&[String]>) -> Vec<AppType> {
        let mut ordered: Vec<AppType> = Vec::with_capacity(Self::ALL.len());
        for id in saved.unwrap_or_default() {
            if let Some(app) = Self::ALL.iter().find(|app| app.as_str() == id) {
                if !ordered.contains(app) {
                    ordered.push(app.clone());
                }
            }
        }
        for (index, app) in Self::ALL.iter().enumerate() {
            if ordered.contains(app) {
                continue;
            }
            let at = Self::ALL[..index]
                .iter()
                .rev()
                .find_map(|prev| ordered.iter().position(|o| o == prev))
                .map_or(0, |pos| pos + 1);
            ordered.insert(at, app.clone());
        }
        ordered
    }
}


impl std::fmt::Display for AppType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AppType {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_lowercase();
        match normalized.as_str() {
            "claude" => Ok(AppType::Claude),
            "claude-desktop" | "claude_desktop" | "claudedesktop" => Ok(AppType::ClaudeDesktop),
            "codex" => Ok(AppType::Codex),
            "gemini" => Ok(AppType::Gemini),
            "grokbuild" | "grok-build" | "grok_build" | "grok" => Ok(AppType::GrokBuild),
            "opencode" => Ok(AppType::OpenCode),
            "openclaw" => Ok(AppType::OpenClaw),
            "hermes" => Ok(AppType::Hermes),
            "pi" => Ok(AppType::Pi),
            "mcode" => Ok(AppType::Mcode),
            "kimi" | "kimi-code" => Ok(AppType::Kimi),
            "dsh" | "deepseek-harness" => Ok(AppType::Dsh),
            "agy" | "antigravity" | "antigravity-cli" => Ok(AppType::Agy),
            "omp" | "oh-my-pi" | "oh_my_pi" | "ohmypi" => Ok(AppType::Omp),
            "copilot" | "copilot-cli" | "github-copilot" | "github-copilot-cli" => {
                Ok(AppType::Copilot)
            }
            "workbuddy" | "work-buddy" | "work_buddy" => Ok(AppType::WorkBuddy),
            "codebuddy" | "codebuddy-code" | "codebuddy_code" => Ok(AppType::Codebuddy),
            "zcode" | "z-code" | "z_code" => Ok(AppType::ZCode),
            "qoder" | "qoder-cli" | "qodercli" => Ok(AppType::Qoder),
            other => Err(AppError::localized(
                "unsupported_app",
                format!("不支持的应用标识: '{other}'。可选值: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder。"),
                format!("Unsupported app id: '{other}'. Allowed: claude, claude-desktop, codex, gemini, grokbuild, opencode, openclaw, hermes, pi, mcode, kimi, dsh, agy, omp, copilot, workbuddy, codebuddy, zcode, qoder."),
            )),
        }
    }
}

use std::collections::HashMap;

/// MCP 配置：单客户端维度（v3.6.x 及以前，保留用于向后兼容）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct McpConfig {
    /// 以 id 为键的服务器定义（宽松 JSON 对象，包含 enabled/source 等 UI 辅助字段）
    #[serde(default)]
    pub servers: HashMap<String, serde_json::Value>,
}

impl McpConfig {
    /// 检查配置是否为空
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }
}

/// MCP 根配置（v3.7.0 新旧结构并存）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRoot {
    /// 统一的 MCP 服务器存储（v3.7.0+）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub servers: Option<HashMap<String, McpServer>>,

    /// 旧的分应用存储（v3.6.x 及以前，保留用于迁移）
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub claude: McpConfig,
    #[serde(
        rename = "claude-desktop",
        alias = "claudeDesktop",
        alias = "claude_desktop",
        default,
        skip_serializing_if = "McpConfig::is_empty"
    )]
    pub claude_desktop: McpConfig,
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub codex: McpConfig,
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub gemini: McpConfig,
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub grokbuild: McpConfig,
    /// OpenCode MCP 配置（v4.0.0+，实际使用 opencode.json）
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub opencode: McpConfig,
    /// OpenClaw MCP 配置（v4.1.0+，实际使用 openclaw.json）
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub openclaw: McpConfig,
    /// Hermes MCP 配置（实际使用 config.yaml）
    #[serde(default, skip_serializing_if = "McpConfig::is_empty")]
    pub hermes: McpConfig,
}

impl Default for McpRoot {
    fn default() -> Self {
        Self {
            // v3.7.0+ 默认使用新的统一结构（空 HashMap）
            servers: Some(HashMap::new()),
            // 旧结构保持空，仅用于反序列化旧配置时的迁移
            claude: McpConfig::default(),
            claude_desktop: McpConfig::default(),
            codex: McpConfig::default(),
            gemini: McpConfig::default(),
            grokbuild: McpConfig::default(),
            opencode: McpConfig::default(),
            openclaw: McpConfig::default(),
            hermes: McpConfig::default(),
        }
    }
}

/// cc-switch 的多应用配置在智忆里只剩 `mcp` 一项：各应用的 `import_from_*` 先导入到这里，
/// 再由 `McpService::import_from_app` 合并进数据库。
#[derive(Debug, Clone, Default)]
pub struct MultiAppConfig {
    pub mcp: McpRoot,
}
