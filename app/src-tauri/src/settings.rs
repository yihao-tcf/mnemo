//! 智忆的设置，保存在 `~/.mnemo/settings.json`。
//!
//! 通用：界面语言、主题、开机自启、关闭时最小化到托盘；
//! 应用配置：各 Agent 的会话目录按 Agent id 存在 `agentDirs` 里（旧版本的 `claudeConfigDir` 等字段读入时并进来），
//! 记忆目录（`memoryDirs`）同样按 Agent id 存，没指定时由 Agent 目录推导。
//! 目录取值顺序：设置里指定的目录 → 环境变量 → 默认目录。
//! 检索（`retrieval`）：索引自动同步、分段与排序参数、MCP 服务（HTTP 端口、认证、工具默认返回内容）。
//! MCP 的认证 Token 不放这里，单独存在 `~/.mnemo/mcp-token`（见 `retrieval::service`）。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// 界面语言：zh / en；空表示跟随系统
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 主题：system / light / dark；空表示跟随系统
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// 开机自启（实际状态以系统登录项为准，见 commands::save_app_settings）
    pub launch_on_startup: bool,
    /// 关闭窗口时最小化到托盘，而不是退出
    pub minimize_to_tray_on_close: bool,
    /// 各 Agent 指定的目录：Agent id → 目录；没有的用默认（环境变量或默认路径）
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_dirs: BTreeMap<String, String>,
    /// 各 Agent 指定的记忆目录：Agent id → 目录；没有的按 Agent 目录推导（见 `agent_memory`）
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub memory_dirs: BTreeMap<String, String>,
    /// 旧版本字段，只读不写：读入时并进 `agent_dirs`
    #[serde(skip_serializing)]
    pub claude_config_dir: Option<String>,
    #[serde(skip_serializing)]
    pub codex_config_dir: Option<String>,
    #[serde(skip_serializing)]
    pub dsh_config_dir: Option<String>,
    /// 历史检索与 MCP
    pub retrieval: RetrievalSettings,
    /// 记忆：按天汇总、周报、模型分工、自动召回
    pub memory: MemorySettings,
    /// 诊断日志（设置 → 数据）
    pub diagnostics: crate::diag_log::DiagnosticsSettings,
    /// 用量统计：用量面板打开时扫描会话日志的间隔（毫秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_dashboard_refresh_interval_ms: Option<u64>,
    /// 用量统计：自动扫描会话日志（缺省开启；关闭后只在手动同步时扫描）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_auto_sync_enabled: Option<bool>,
    /// 用量统计：金额显示币种、汇率、请求日志列、趋势图样式等（结构见前端 `UsageDisplaySettings`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_display: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RetrievalSettings {
    /// 定时增量同步索引
    pub auto_sync: bool,
    /// 增量同步间隔（分钟）；MCP 进程启动时索引超过这么久没同步也会补一次
    pub sync_interval_minutes: u32,
    /// 智忆启动时同步一次
    pub sync_on_startup: bool,
    /// 相邻消息间隔超过这么多分钟，切成新的一段（改了要重建索引）
    pub gap_minutes: u32,
    /// 一段正文超过这么多字切出续段（改了要重建索引）
    pub part_chars: u32,
    /// 默认返回条数（界面和 MCP 没指定 top_k 时）
    pub default_top_k: u32,
    /// 同一个会话最多占结果前排几个位置
    pub per_session: u32,
    /// 时间衰减半衰期（天）
    pub half_life_days: f64,
    /// 本项目结果的加权倍数
    pub same_project_boost: f64,
    pub mcp: McpSettings,
    /// 记忆检索的各项优化（08 第七节），每项单独开关，用检索回放对比后决定默认值
    pub features: RetrievalFeatures,
    /// 用户加的中英术语对照：每行一组，用 | 分隔（如「钩子|hook」）
    pub glossary: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RetrievalFeatures {
    /// 时间路线：查询里的「昨天」「上周」「12 月」解析成日期窗口，作为一路加入融合
    pub time_route: bool,
    /// 实体路线：查询和记忆共享文件名、符号、项目名等实体
    pub entity_route: bool,
    /// 沿关联、观察依据、问题页引用扩展一跳（检索深度 mid / high 才做）
    pub expand: bool,
    /// 观察优先、依据折叠、同源折叠
    pub fold: bool,
    /// 规则重排前 30 名（短语、标题覆盖、实体重合、意图 × 类型、层级）
    pub rerank: bool,
    /// 中英术语扩展
    pub glossary: bool,
}

impl Default for RetrievalFeatures {
    fn default() -> Self {
        RetrievalFeatures { time_route: true, entity_route: true, expand: true, fold: true, rerank: true, glossary: true }
    }
}

impl Default for RetrievalSettings {
    fn default() -> Self {
        RetrievalSettings {
            auto_sync: true,
            sync_interval_minutes: 10,
            sync_on_startup: true,
            gap_minutes: 30,
            part_chars: 5000,
            default_top_k: 5,
            per_session: 2,
            half_life_days: 30.0,
            same_project_boost: 1.3,
            mcp: McpSettings::default(),
            features: RetrievalFeatures::default(),
            glossary: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpSettings {
    /// 开启 HTTP 方式的 MCP 服务（stdio 方式由 Agent 自己拉起 mnemo-mcp，不受这里影响）
    pub http_enabled: bool,
    pub port: u16,
    /// 允许局域网访问（监听 0.0.0.0）；开启时强制认证
    pub allow_lan: bool,
    /// 要求 `Authorization: Bearer <token>`
    pub auth_enabled: bool,
    /// 工具默认返回的工具调用细节：none / summary / full（调用时可用 tool_calls 参数覆盖）
    pub tool_calls_default: String,
}

impl Default for McpSettings {
    fn default() -> Self {
        McpSettings { http_enabled: false, port: 7821, allow_lan: false, auth_enabled: true, tool_calls_default: "none".into() }
    }
}

/// 选中的模型：模型服务 ID + 模型 ID
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelRef {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemorySettings {
    /// 后台每日汇总（已结束的日期）
    pub daily_enabled: bool,
    /// 回看多少天（含回填）：这些天里没有日摘要或会话有变化的日期会被汇总
    pub lookback_days: u32,
    /// 用户确认过回填估算的时间（没确认时只汇总昨天）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill_approved_at: Option<i64>,
    /// 参与汇总的 Agent；空 = 全部
    pub agents: Vec<String>,
    /// 当天少于这么多段的 Agent 不汇总
    pub min_segments: u32,
    /// 日汇总用的模型
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_model: Option<ModelRef>,
    /// 周报用的模型（不设置时用日汇总模型）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_model: Option<ModelRef>,
    /// 单次输入预算（字）
    pub max_input_chars: u32,
    /// 单次最大输出（Token）
    pub max_output_tokens: u32,
    /// 汇总时开启思考（默认关闭，省 Token）
    pub thinking: bool,
    /// 估算费用用的单价（元 / 百万 Token）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_output: Option<f64>,
    /// 模型服务的排序（设置 → 模型 左侧列表）
    pub provider_order: Vec<String>,
    pub recall: RecallSettings,
    /// 向量检索模型（模型分工；只能选标成「向量」的模型）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_model: Option<ModelRef>,
    /// Dreaming 用的模型（要支持工具调用；不设置时用日汇总模型）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dream_model: Option<ModelRef>,
    /// Vault 目录（Markdown 真身）；空 = `~/.mnemo/vault`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<String>,
    /// 会话静置多少分钟后，把它没处理过的片段增量提取进每日笔记
    pub extract_idle_minutes: u32,
    pub dream: DreamSettings,
    /// 工作报告（日报 / 周报 / 月报）
    pub report: ReportSettings,
    /// 「对话」助手用的模型（要支持工具调用；不设置时用日汇总模型）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant_model: Option<ModelRef>,
    /// 「对话」助手的思考：`off` 关闭、`on` 开启，或思考强度 minimal / low / medium / high / xhigh / max（对话输入框里切换）
    pub assistant_thinking: String,
    /// 本机 HTTP REST API（`127.0.0.1:<port>/v1/...`）
    pub rest: RestSettings,
    /// 自动清理（05）：每天一次软归档久未使用 / 已退休的记忆、删多余版本和过期的 Dreaming 备份。
    /// Dreaming「计划配置」和设置「记忆」里各有一个开关，改的都是它
    pub auto_hygiene: bool,
    /// 遗忘曲线（08 第八节）：和自动清理放在一起，Dreaming「计划配置」和设置「记忆」两个入口改的是同一份
    pub forgetting: ForgettingSettings,
    /// 一键接入（08 第九节）：MCP 服务名、目录范围、注入策略、受控推送
    pub connect: ConnectSettings,
    /// 主动层（09）：主动程度、定时推送、安静时段、各类卡片开关、新会话注入；在「主动 → 设置」里改
    pub proactive: ProactiveSettings,
    /// 在记忆中包含敏感话题（健康、宗教信仰、政治立场、性取向与性别认同、种族、犯罪记录、个人财务）：默认关，
    /// Agent / 模型 / Dreaming 写的这类记忆被拦下；人工写的、导入的、各 Agent 原生记忆不拦。设置 → 记忆
    pub sensitive_topics: bool,
    /// 新会话首轮注入四张身份卡片的精简版（默认开）；已经用文件方式（受控块 / 规则文件 / 工作区文件）同步了的 Agent 不重复注入。
    /// 设置 → 身份 → 跨 Agent 同步
    pub inject_profile: bool,
}

/// 主动层的配置（09 第六节第 2 小节）：Muse `PROACTIVE_PREFERENCES.md` 的可见版
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProactiveSettings {
    /// off / low / default / high。「关」连后台计算一起停（不只是不推送）
    pub level: String,
    /// 安静时段 [开始, 结束]（HH:MM，可跨午夜）：时段内不推送、不更新角标
    pub quiet_hours: Vec<String>,
    /// 定时推送事件
    pub pushes: Vec<PushEvent>,
    /// 「待你拍板」一出现就推到对话（默认关，只跟定时推送一起发）
    pub instant_ask: bool,
    /// 简报提示词（空 = 默认）
    pub brief_prompt: String,
    /// 各类卡片开关：kind → 开 / 关；没写的按开。「别再提醒这类」写成 false
    pub kinds: BTreeMap<String, bool>,
    /// 新开 Agent 会话时注入本项目的事
    pub inject: bool,
    /// 首页输入框下面显示注意力最大的几条
    pub home: bool,
    /// 对话页输入框上方的快捷问句（含回答末尾的追问）
    pub quick_prompts: bool,
    /// 首次回扫跑完的时间（跑过就不再出按钮上的「首次」提示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill_done_at: Option<i64>,
    /// 被自动降权后「恢复」的时间：kind → 毫秒；降权统计从这之后重新算
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub restored: BTreeMap<String, i64>,
}

/// 一个定时推送事件
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PushEvent {
    pub id: String,
    /// brief 每日简报 / needs_you「需要你」汇总 / long_weekly 长任务周回顾
    pub kind: String,
    /// HH:MM
    pub time: String,
    /// everyday / weekdays / monday
    pub days: String,
    /// 简报包含的部分：needs_you / yesterday / ideas / long_weekly
    pub include: Vec<String>,
    pub to: PushTo,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PushTo {
    /// 以「智忆主动」消息发到对话助手
    pub chat: bool,
    /// 系统通知（macOS）
    pub notify: bool,
}

impl Default for PushTo {
    fn default() -> Self {
        PushTo { chat: true, notify: false }
    }
}

impl Default for PushEvent {
    fn default() -> Self {
        PushEvent {
            id: "daily".into(),
            kind: "brief".into(),
            time: "08:30".into(),
            days: "everyday".into(),
            include: vec!["needs_you".into(), "yesterday".into(), "ideas".into(), "long_weekly".into()],
            to: PushTo::default(),
            enabled: true,
        }
    }
}

impl Default for ProactiveSettings {
    fn default() -> Self {
        ProactiveSettings {
            level: "default".into(),
            quiet_hours: vec!["21:30".into(), "08:30".into()],
            pushes: vec![PushEvent::default()],
            instant_ask: false,
            brief_prompt: String::new(),
            kinds: BTreeMap::new(),
            inject: true,
            home: true,
            quick_prompts: true,
            backfill_done_at: None,
            restored: BTreeMap::new(),
        }
    }
}

impl ProactiveSettings {
    pub fn sanitized(mut self) -> Self {
        let hm_ok = |v: &str| chrono::NaiveTime::parse_from_str(v, "%H:%M").is_ok();
        if !["off", "low", "default", "high"].contains(&self.level.as_str()) {
            self.level = "default".into();
        }
        if self.quiet_hours.len() != 2 || !self.quiet_hours.iter().all(|h| hm_ok(h)) {
            self.quiet_hours = vec!["21:30".into(), "08:30".into()];
        }
        let mut seen = std::collections::HashSet::new();
        self.pushes.retain(|p| matches!(p.kind.as_str(), "brief" | "needs_you" | "long_weekly"));
        for (i, p) in self.pushes.iter_mut().enumerate() {
            if p.id.trim().is_empty() || !seen.insert(p.id.clone()) {
                p.id = format!("push{}", i + 1);
                seen.insert(p.id.clone());
            }
            if !hm_ok(&p.time) {
                p.time = "08:30".into();
            }
            if !matches!(p.days.as_str(), "everyday" | "weekdays" | "monday") {
                p.days = "everyday".into();
            }
            p.include.retain(|x| matches!(x.as_str(), "needs_you" | "yesterday" | "ideas" | "long_weekly"));
        }
        self.pushes.truncate(8);
        self.brief_prompt = self.brief_prompt.trim().chars().take(1000).collect();
        self
    }

    /// 某类卡片开着没有（没写的按开）
    pub fn kind_on(&self, kind: &str) -> bool {
        self.kinds.get(kind).copied().unwrap_or(true)
    }
}

/// 一键接入的配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnectSettings {
    /// 写进各家 MCP 配置的服务名（默认 mnemo）；遇到同名、不是智忆写的服务时停下，让用户改这里。工具名不变
    pub mcp_name: String,
    /// 目录范围：`all` 全部目录 / `only` 只在指定目录 / `exclude` 排除指定目录
    pub scope: String,
    /// 范围里的目录（`~` 开头会展开）；worktree 跟主仓库一起判断
    pub dirs: Vec<String>,
    /// 每个 Agent 的注入策略（没设的用默认）
    pub inject: BTreeMap<String, InjectStrategy>,
    /// 受控推送（08 第十节第 4 项）：每个 Bot 单独开关，默认关
    pub push: BTreeMap<String, bool>,
}

impl Default for ConnectSettings {
    fn default() -> Self {
        ConnectSettings { mcp_name: "mnemo".into(), scope: "all".into(), dirs: Vec::new(), inject: BTreeMap::new(), push: BTreeMap::new() }
    }
}

/// 一个 Agent 的注入策略
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InjectStrategy {
    /// 会话开始：`off` 关 / `directory` 目录（问题页清单 + MEMORY.md 摘要，默认）/ `recall` 召回（本项目最常用的几条）
    pub start: String,
    /// 每次提问召回（默认开）
    pub prompt: bool,
}

impl Default for InjectStrategy {
    fn default() -> Self {
        InjectStrategy { start: "directory".into(), prompt: true }
    }
}

impl ConnectSettings {
    pub fn sanitized(mut self) -> Self {
        let name = self.mcp_name.trim().to_string();
        let ok = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        self.mcp_name = if ok { name } else { "mnemo".into() };
        if !matches!(self.scope.as_str(), "all" | "only" | "exclude") {
            self.scope = "all".into();
        }
        let mut dirs: Vec<String> = Vec::new();
        for d in &self.dirs {
            let d = d.trim().trim_end_matches('/').to_string();
            if !d.is_empty() && !dirs.contains(&d) {
                dirs.push(d);
            }
        }
        self.dirs = dirs;
        for v in self.inject.values_mut() {
            if !matches!(v.start.as_str(), "off" | "directory" | "recall") {
                v.start = "directory".into();
            }
        }
        self
    }

    pub fn strategy(&self, agent: &str) -> InjectStrategy {
        self.inject.get(agent).cloned().unwrap_or_default()
    }
}

/// 遗忘曲线：ACT-R 基础激活（优化式）+ 空闲项 + 重要度，冷的软归档、用到时自动恢复
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ForgettingSettings {
    /// 开（默认）；关掉退回 05 的「180 天没用」规则
    pub enabled: bool,
    /// 衰减速度 d：慢 0.3 / 标准 0.5 / 快 0.7
    pub decay: f64,
    /// 归档门槛（激活低于它、连续两次日检才归档），−3.0～−1.5
    pub archive_threshold: f64,
    /// 最短保留天数（存在不到这么多天的不归档），7～180
    pub min_age_days: u32,
    /// 召回计入使用：每种问法算多少（0～0.5），合计最多 2
    pub recall_weight: f64,
    /// 每空间上限（超过按激活从低到高归档，保护条目除外）
    pub space_cap_enabled: bool,
    pub space_cap: u32,
    /// 按使用习惯排序：检索的新近度因子改用激活换算
    pub rank_by_activation: bool,
}

impl Default for ForgettingSettings {
    fn default() -> Self {
        ForgettingSettings { enabled: true, decay: 0.5, archive_threshold: -2.0, min_age_days: 30, recall_weight: 0.25, space_cap_enabled: false, space_cap: 800, rank_by_activation: true }
    }
}

impl ForgettingSettings {
    /// 把用户填的值收到合理范围
    pub fn sanitized(mut self) -> Self {
        let fin = |v: f64, d: f64| if v.is_finite() { v } else { d };
        self.decay = fin(self.decay, 0.5).clamp(0.1, 0.9);
        self.archive_threshold = fin(self.archive_threshold, -2.0).clamp(-3.0, -1.5);
        self.min_age_days = self.min_age_days.clamp(7, 180);
        self.recall_weight = fin(self.recall_weight, 0.25).clamp(0.0, 0.5);
        self.space_cap = self.space_cap.clamp(50, 100_000);
        self
    }
}

/// 工作报告的留存与风格
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReportSettings {
    /// 生成的报告保留多少天；0 = 一直保留
    pub retention_days: u32,
    /// 默认风格（`minimal` / `standard` / `detailed` / `briefing` / `custom`）
    pub default_style: String,
    /// 自定义模板（Markdown 骨架，可用 `{{title}}` `{{period}}` `{{next}}`）
    pub custom_template: String,
}

impl Default for ReportSettings {
    fn default() -> Self {
        ReportSettings { retention_days: 30, default_style: "standard".into(), custom_template: String::new() }
    }
}

/// 闲时离线 Dreaming 的调度与预算
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DreamSettings {
    /// 满足空闲条件时自动运行
    pub enabled: bool,
    /// 全天满足空闲条件即可（不看时间窗）
    pub all_day: bool,
    /// 允许运行的时间窗（本地时间 HH:MM，可跨零点）
    pub window_start: String,
    pub window_end: String,
    /// 允许的星期（1 = 周一 … 7 = 周日）；空 = 每天
    pub weekdays: Vec<u8>,
    /// 键鼠无操作至少这么多分钟
    pub idle_minutes: u32,
    /// 所有 Agent 会话目录至少这么多分钟没有写入
    pub quiet_minutes: u32,
    /// 距上次成功 Dreaming 新增 / 变动的记忆至少这么多条才启动
    pub min_changes: u32,
    /// 距上次成功 Dreaming 至少间隔这么多小时才自动启动（0 = 不限）
    pub min_interval_hours: u32,
    /// 待并入观察或新标疑似过期的脏条目至少这么多条时也满足活动量门槛
    pub min_dirty: u32,
    /// 只在接电源时运行
    pub ac_only: bool,
    /// 自动运行时是否开启逐条读代码的模型核验（默认关闭，改用文件指纹与读时核验；外部 AI 体检不受此限制）
    pub auto_code_verify: bool,
    /// 兼容旧配置文件，不再使用
    pub max_steps: u32,
    /// 核验时每条记忆最多给模型几轮：每批的轮数预算 = 条数 × 这个数
    pub rounds_per_memory: u32,
    /// 每晚最多几轮模型请求，到了安全保存并暂停，下次空闲时接着跑；0 = 不限
    pub max_rounds: u32,
    /// 单次运行批处理请求安全丝（防异常死循环，0 = 不限）
    pub max_calls: u32,
    /// 只核验最近这么多天发生的记忆（按发生日期）；0 = 全部
    pub verify_recent_days: u32,
    /// 单次最多读取的会话数
    pub max_sessions: u32,
    /// 兼容旧配置文件和前端类型，不再生效
    pub daily_token_budget: u64,
    /// 兼容旧配置文件，不再按费用熔断
    #[serde(default, skip_serializing)]
    pub daily_cost_budget: Option<f64>,
}

impl Default for DreamSettings {
    fn default() -> Self {
        DreamSettings {
            enabled: false,
            all_day: false,
            window_start: "01:00".into(),
            window_end: "07:00".into(),
            weekdays: Vec::new(),
            idle_minutes: 20,
            quiet_minutes: 15,
            min_changes: 8,
            min_interval_hours: 12,
            min_dirty: 3,
            ac_only: true,
            auto_code_verify: false,
            max_steps: 40,
            rounds_per_memory: 4,
            max_rounds: 300,
            max_calls: 60,
            verify_recent_days: 14,
            max_sessions: 30,
            daily_token_budget: 400_000,
            daily_cost_budget: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RestSettings {
    pub enabled: bool,
    pub port: u16,
}

impl Default for RestSettings {
    fn default() -> Self {
        RestSettings { enabled: false, port: 7822 }
    }
}

impl Default for MemorySettings {
    fn default() -> Self {
        MemorySettings {
            daily_enabled: false,
            lookback_days: 7,
            backfill_approved_at: None,
            agents: Vec::new(),
            min_segments: 1,
            summary_model: None,
            report_model: None,
            max_input_chars: 60_000,
            max_output_tokens: 4096,
            thinking: false,
            price_input: None,
            price_cache_read: None,
            price_output: None,
            provider_order: Vec::new(),
            recall: RecallSettings::default(),
            vector_model: None,
            dream_model: None,
            vault_dir: None,
            extract_idle_minutes: 30,
            dream: DreamSettings::default(),
            report: ReportSettings::default(),
            assistant_model: None,
            assistant_thinking: "off".into(),
            rest: RestSettings::default(),
            auto_hygiene: true,
            forgetting: ForgettingSettings::default(),
            connect: ConnectSettings::default(),
            proactive: ProactiveSettings::default(),
            sensitive_topics: false,
            inject_profile: true,
        }
    }
}

/// 自动召回（UserPromptSubmit hook）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecallSettings {
    /// 最多注入几条
    pub top_k: u32,
    /// 最低相关度（提问里的关键词有多大比例出现在记忆里，0～1）
    pub min_coverage: f64,
    /// 注入内容的总长度上限（Token 估算：中文约 1 字 1 Token、英文约 4 字符 1 Token；键名沿用 max_chars，数值不变）
    pub max_chars: u32,
    /// 提问少于这么多字不召回
    pub min_prompt_chars: u32,
    /// 只召回本项目和全局的记忆
    pub project_only: bool,
    /// 也用本机向量模型（远程模型不用：hook 要快）
    pub use_vectors: bool,
}

impl Default for RecallSettings {
    fn default() -> Self {
        RecallSettings { top_k: 3, min_coverage: 0.34, max_chars: 1200, min_prompt_chars: 6, project_only: false, use_vectors: false }
    }
}

impl MemorySettings {
    fn sanitized(mut self) -> Self {
        self.lookback_days = self.lookback_days.clamp(1, 3650);
        self.min_segments = self.min_segments.clamp(1, 100);
        self.max_input_chars = self.max_input_chars.clamp(4000, 400_000);
        self.max_output_tokens = self.max_output_tokens.clamp(512, 65_536);
        self.recall.top_k = self.recall.top_k.clamp(1, 10);
        self.recall.min_coverage = if self.recall.min_coverage.is_finite() { self.recall.min_coverage.clamp(0.0, 1.0) } else { 0.34 };
        self.recall.max_chars = self.recall.max_chars.clamp(200, 8000);
        self.recall.min_prompt_chars = self.recall.min_prompt_chars.clamp(1, 200);
        self.forgetting = self.forgetting.clone().sanitized();
        self.connect = self.connect.clone().sanitized();
        self.proactive = self.proactive.clone().sanitized();
        for p in [&mut self.price_input, &mut self.price_cache_read, &mut self.price_output] {
            if p.is_some_and(|v| !v.is_finite() || v < 0.0) {
                *p = None;
            }
        }
        self.summary_model = self.summary_model.filter(|m| !m.provider_id.is_empty() && !m.model_id.is_empty());
        self.report_model = self.report_model.filter(|m| !m.provider_id.is_empty() && !m.model_id.is_empty());
        self.vector_model = self.vector_model.filter(|m| !m.provider_id.is_empty() && !m.model_id.is_empty());
        self.dream_model = self.dream_model.filter(|m| !m.provider_id.is_empty() && !m.model_id.is_empty());
        self.assistant_model = self.assistant_model.filter(|m| !m.provider_id.is_empty() && !m.model_id.is_empty());
        if !["off", "on", "minimal", "low", "medium", "high", "xhigh", "max"].contains(&self.assistant_thinking.as_str()) {
            self.assistant_thinking = "off".into();
        }
        self.vault_dir = self.vault_dir.map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
        self.extract_idle_minutes = self.extract_idle_minutes.clamp(5, 24 * 60);
        let d = &mut self.dream;
        let hm_ok = |v: &str| chrono::NaiveTime::parse_from_str(v, "%H:%M").is_ok();
        if !hm_ok(&d.window_start) {
            d.window_start = "01:00".into();
        }
        if !hm_ok(&d.window_end) {
            d.window_end = "07:00".into();
        }
        d.weekdays.retain(|w| (1..=7).contains(w));
        d.weekdays.sort_unstable();
        d.weekdays.dedup();
        d.idle_minutes = d.idle_minutes.clamp(1, 24 * 60);
        d.quiet_minutes = d.quiet_minutes.clamp(1, 24 * 60);
        d.min_changes = d.min_changes.clamp(1, 10_000);
        d.min_interval_hours = d.min_interval_hours.min(720);
        d.min_dirty = d.min_dirty.clamp(1, 1000);
        d.max_steps = d.max_steps.clamp(4, 400);
        d.rounds_per_memory = d.rounds_per_memory.clamp(1, 20);
        d.max_rounds = if d.max_rounds == 0 { 0 } else { d.max_rounds.clamp(20, 100_000) };
        d.max_calls = if d.max_calls == 0 { 0 } else { d.max_calls.clamp(5, 10_000) };
        d.verify_recent_days = d.verify_recent_days.min(3650);
        d.max_sessions = d.max_sessions.clamp(1, 100);
        d.daily_token_budget = d.daily_token_budget.clamp(10_000, 50_000_000);
        d.daily_cost_budget = None;
        self.rest.port = if self.rest.port < 1024 { RestSettings::default().port } else { self.rest.port };
        if !matches!(self.report.default_style.as_str(), "minimal" | "standard" | "detailed" | "briefing" | "custom") {
            self.report.default_style = "standard".into();
        }
        self.report.retention_days = self.report.retention_days.min(3650);
        self
    }
}

impl RetrievalSettings {
    /// 把用户填的值收到合理范围
    fn sanitized(mut self) -> Self {
        self.sync_interval_minutes = self.sync_interval_minutes.clamp(1, 24 * 60);
        self.gap_minutes = self.gap_minutes.clamp(5, 24 * 60);
        self.part_chars = self.part_chars.clamp(1000, 50_000);
        self.default_top_k = self.default_top_k.clamp(1, 50);
        self.per_session = self.per_session.clamp(1, 50);
        self.half_life_days = if self.half_life_days.is_finite() { self.half_life_days.clamp(1.0, 3650.0) } else { 30.0 };
        self.same_project_boost = if self.same_project_boost.is_finite() { self.same_project_boost.clamp(1.0, 3.0) } else { 1.3 };
        if self.mcp.port < 1024 {
            self.mcp.port = McpSettings::default().port;
        }
        if self.mcp.allow_lan {
            self.mcp.auth_enabled = true;
        }
        if !matches!(self.mcp.tool_calls_default.as_str(), "none" | "summary" | "full") {
            self.mcp.tool_calls_default = "none".into();
        }
        self.glossary = self.glossary.iter().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).take(500).collect();
        self
    }
}

impl AppSettings {
    /// 把旧版本的三个目录字段并进 `agent_dirs`（`agent_dirs` 里已有的优先）
    fn migrate(mut self) -> Self {
        for (id, legacy) in [
            ("claude", self.claude_config_dir.take()),
            ("codex", self.codex_config_dir.take()),
            ("dsh", self.dsh_config_dir.take()),
        ] {
            if let Some(dir) = sanitize(legacy) {
                self.agent_dirs.entry(id.to_string()).or_insert(dir);
            }
        }
        self
    }
}

/// 会话模块读取的运行时开关
pub struct Settings {
    pub session_content_search_enabled: bool,
    pub session_auto_sync_enabled: bool,
}

pub fn get_settings() -> Settings {
    Settings {
        session_content_search_enabled: true,
        session_auto_sync_enabled: load().session_auto_sync_enabled.unwrap_or(true),
    }
}

fn settings_path() -> PathBuf {
    crate::config::get_app_config_dir().join("settings.json")
}

/// 设置文件的修改时间 + 大小：别的进程（智忆本体）改了设置，常驻的 `mnemo-mcp` 下次读时能发现
type FileStamp = Option<(std::time::SystemTime, u64)>;

fn file_stamp() -> FileStamp {
    let meta = std::fs::metadata(settings_path()).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn read_file() -> AppSettings {
    let path = settings_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return AppSettings::default(),
        Err(e) => {
            log::warn!("读取设置文件 {} 失败：{e}", path.display());
            return AppSettings::default();
        }
    };
    let parsed = match serde_json::from_str::<AppSettings>(&text) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("解析设置文件 {} 失败（回退默认）：{e}", path.display());
            return AppSettings::default();
        }
    };
    let mut s = parsed.migrate();
    s.retrieval = s.retrieval.sanitized();
    s.memory = s.memory.sanitized();
    s.diagnostics = s.diagnostics.sanitized();
    s
}

static SETTINGS: LazyLock<RwLock<(AppSettings, FileStamp)>> = LazyLock::new(|| {
    let stamp = file_stamp();
    RwLock::new((read_file(), stamp))
});

pub fn load() -> AppSettings {
    let stamp = file_stamp();
    if let Ok(guard) = SETTINGS.read() {
        if guard.1 == stamp {
            return guard.0.clone();
        }
    }
    // 文件变了（或被删了）：重读
    let fresh = read_file();
    if let Ok(mut guard) = SETTINGS.write() {
        *guard = (fresh.clone(), stamp);
    }
    fresh
}

/// 去掉首尾空白，空串视为「用默认」
fn sanitize(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

pub fn save(next: AppSettings) -> Result<AppSettings, String> {
    let next = AppSettings {
        language: sanitize(next.language).filter(|v| matches!(v.as_str(), "zh" | "en")),
        theme: sanitize(next.theme).filter(|v| matches!(v.as_str(), "system" | "light" | "dark")),
        agent_dirs: next
            .agent_dirs
            .into_iter()
            .filter_map(|(id, dir)| Some((id.trim().to_string(), sanitize(Some(dir))?)))
            .filter(|(id, _)| !id.is_empty())
            .collect(),
        memory_dirs: next
            .memory_dirs
            .into_iter()
            .filter_map(|(id, dir)| Some((id.trim().to_string(), sanitize(Some(dir))?)))
            .filter(|(id, _)| !id.is_empty())
            .collect(),
        retrieval: next.retrieval.clone().sanitized(),
        memory: next.memory.clone().sanitized(),
        diagnostics: next.diagnostics.clone().sanitized(),
        ..next
    }
    .migrate();
    let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
    crate::config::atomic_write(&settings_path(), text.as_bytes()).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = SETTINGS.write() {
        *guard = (next.clone(), file_stamp());
    }
    crate::diag_log::apply();
    Ok(next)
}

/// `~` 开头的路径展开到用户主目录
pub fn expand_home(value: &str) -> PathBuf {
    if value == "~" {
        return crate::config::get_home_dir();
    }
    if let Some(rest) = value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) {
        return crate::config::get_home_dir().join(rest);
    }
    PathBuf::from(value)
}

/// 用户在设置里指定的目录（没指定返回 None）
pub fn override_dir(agent_id: &str) -> Option<PathBuf> {
    load().agent_dirs.get(agent_id).map(|value| expand_home(value))
}

/// 用户在设置里指定的记忆目录（没指定返回 None）
pub fn memory_override_dir(agent_id: &str) -> Option<PathBuf> {
    load().memory_dirs.get(agent_id).map(|value| expand_home(value))
}


// ========== MCP / Skill 管理（移植自 cc-switch）==========
// 这几项不放 settings.json（前端整份保存设置时会丢掉不认识的字段），存在用量库的 `settings` 表里。

/// Qoder CLI 的版本：国际版（`~/.qoder`、`qodercli`）或国内版（`~/.qoder-cn`、`qoderclicn`）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum QoderEdition {
    #[default]
    Global,
    Cn,
}

/// WorkBuddy 桌面端的版本：国际版（`~/.workbuddy-ai`）或国内版（`~/.workbuddy`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WorkBuddyEdition {
    #[serde(alias = "ai")]
    Global,
    #[default]
    Cn,
}

/// 用户在设置里为该应用指定的配置目录（智忆的「应用配置」按 Agent id 存）
pub fn get_override_dir(app: &crate::app_config::AppType) -> Option<PathBuf> {
    override_dir(app.as_str())
}

/// 两个版本使用独立目录。
pub fn get_qoder_override_dir(edition: QoderEdition) -> Option<PathBuf> {
    override_dir(match edition { QoderEdition::Global => "qoder", QoderEdition::Cn => "qoder_cn" })
}

/// WorkBuddy 指定的目录只对当前版本生效（智忆只有一个 WorkBuddy 目录设置）
pub fn get_workbuddy_override_dir(_edition: WorkBuddyEdition) -> Option<PathBuf> {
    override_dir("workbuddy")
}

fn db_setting<T: serde::de::DeserializeOwned + Default>(key: &str) -> T {
    crate::database::global()
        .ok()
        .and_then(|db| db.get_setting(key).ok().flatten())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn set_db_setting<T: Serialize>(key: &str, value: &T) -> Result<(), crate::error::AppError> {
    let raw = serde_json::to_string(value).map_err(|source| crate::error::AppError::JsonSerialize { source })?;
    crate::database::global()?.set_setting(key, &raw)
}

/// Skill 同步到各应用的方式（软链接 / 复制 / 自动）
pub fn get_skill_sync_method() -> crate::services::skill::SyncMethod {
    db_setting("skill_sync_method")
}

pub fn set_skill_sync_method(method: crate::services::skill::SyncMethod) -> Result<(), crate::error::AppError> {
    set_db_setting("skill_sync_method", &method)
}

/// Skill 的存放位置（智忆数据目录下的 `skills/`，或 `~/.agents/skills/`）
pub fn get_skill_storage_location() -> crate::services::skill::SkillStorageLocation {
    db_setting("skill_storage_location")
}

pub fn set_skill_storage_location(
    location: crate::services::skill::SkillStorageLocation,
) -> Result<(), crate::error::AppError> {
    set_db_setting("skill_storage_location", &location)
}

/// Hermes 配置备份保留份数（cc-switch 默认 10）
pub fn effective_backup_retain_count() -> usize {
    10
}

/// ZCode 指定的目录
pub fn get_zcode_override_dir() -> Option<PathBuf> {
    override_dir("zcode")
}

/// 设置里写的目录：`~` 开头的展开到用户主目录
pub(crate) fn resolve_override_path(raw: &str) -> PathBuf {
    expand_home(raw)
}

/// cc-switch 的设置会缓存在内存里；智忆的设置每次都读最新的，这里不用做事
pub fn reload_settings() -> Result<(), crate::error::AppError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_home_and_keeps_absolute_paths() {
        let home = crate::config::get_home_dir();
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/.claude"), home.join(".claude"));
        assert_eq!(expand_home("/opt/claude"), PathBuf::from("/opt/claude"));
    }

    #[test]
    fn legacy_dir_fields_migrate_into_agent_dirs() {
        let old: AppSettings =
            serde_json::from_str(r#"{"claudeConfigDir":"/a","agentDirs":{"codex":"/c"},"dshConfigDir":" "}"#).unwrap();
        let s = old.migrate();
        assert_eq!(s.agent_dirs.get("claude").map(String::as_str), Some("/a"));
        assert_eq!(s.agent_dirs.get("codex").map(String::as_str), Some("/c"));
        assert!(!s.agent_dirs.contains_key("dsh"));
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("claudeConfigDir"));
    }

    #[test]
    fn retrieval_settings_are_clamped_and_lan_forces_auth() {
        let old: AppSettings = serde_json::from_str(r#"{"language":"zh"}"#).unwrap();
        assert_eq!(old.retrieval, RetrievalSettings::default(), "旧设置文件没有 retrieval，用默认值");
        let mut r = RetrievalSettings { sync_interval_minutes: 0, part_chars: 10, half_life_days: f64::NAN, ..Default::default() };
        r.mcp = McpSettings { allow_lan: true, auth_enabled: false, port: 80, tool_calls_default: "everything".into(), ..Default::default() };
        let r = r.sanitized();
        assert_eq!(r.sync_interval_minutes, 1);
        assert_eq!(r.part_chars, 1000);
        assert_eq!(r.half_life_days, 30.0);
        assert!(r.mcp.auth_enabled, "允许局域网必须认证");
        assert_eq!(r.mcp.port, McpSettings::default().port);
        assert_eq!(r.mcp.tool_calls_default, "none");
    }

    #[test]
    fn blank_values_mean_default() {
        assert_eq!(sanitize(Some("  ".into())), None);
        assert_eq!(sanitize(Some(" /a ".into())).as_deref(), Some("/a"));
    }
}
