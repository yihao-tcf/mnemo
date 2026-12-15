# 01 Agent 会话来源扩展（计划）

> 状态：**第一批已完成**（2026-11-24）。调研日期 2026-11-24，参照 cc-switch `fe99cae`。
>
> 已接入：OpenCode、OpenClaw、Hermes、Antigravity、WorkBuddy（移植上游）；千问办公、Qoder CLI（智忆新写）；
> ZCode（给它发起的 Claude Code / Codex 会话打来源标记，树里归到 ZCode 下）。设置 → 应用配置可为每个 Agent 改目录。
> 未做：其余上游 Agent（Gemini CLI、Grok Build、Pi、Oh My Pi、MiniMax、Kimi、Copilot）、WorkBuddy 按 `workbuddy.db` 补强（第四节）、
> 自定义来源、Qoder IDE（提问和回答加密存储）、QoderWork（本地只有内部摘要请求）。

## 一、目标

1. CC Switch「应用」页里的 Agent，智忆都能读会话。
2. 另外支持 WorkBuddy、Trae、ZCode、豆包。
3. 自动识别本机装了哪些 Agent；识别不到的，允许自定义添加。
4. macOS 和 Windows 都要能用。

## 二、现状

| 项 | 内容 |
| --- | --- |
| 智忆已支持 | Claude Code、Codex、DeepSeek Harness（3 个） |
| 上游 cc-switch 已支持 | 16 个，见下表；会话解析在 `src-tauri/src/session_manager/providers/`，MIT 许可 |
| 智忆的移植方式 | 照搬上游 `session_manager`，智忆只读，不提供删除 |
| 目录设置 | 设置 → 应用配置，已能为 3 个 Agent 指定目录 |

## 三、来源清单

### 1. 上游已有、智忆待移植

目录解析都在上游各自的 `*_config` 模块里（含环境变量覆盖），移植时一起带过来，以上游为准。

| Agent | 上游 id | 会话存放（默认） | 格式 |
| --- | --- | --- | --- |
| Gemini CLI | `gemini` | `~/.gemini/tmp/<项目>/chats/` | JSON |
| OpenCode | `opencode` | XDG 数据目录下的 `opencode/` | JSON / SQLite |
| OpenClaw | `openclaw` | `<openclaw>/agents/<agent>/sessions/` + `sessions.json` | JSONL |
| Hermes | `hermes` | `<hermes>/state.db` + `sessions/` | SQLite + JSONL |
| Grok Build | `grokbuild` | `<grok>/sessions/`、`archived_sessions/` | JSONL |
| Pi | `pi` | `<pi agent>/sessions/`（`PI_CODING_AGENT_SESSION_DIR` 可覆盖） | JSONL |
| Oh My Pi | `omp` | 同 Pi 的会话目录规则 | JSONL |
| MiniMax Code | `mcode` | `<mcode>/v2/sqlite/runtime-state.sqlite` | SQLite |
| Kimi Code | `kimi` | `<kimi>/sessions/<工作区>/…/wire.jsonl` | JSONL |
| Antigravity CLI | `agy` | `<agy>/brain/`、IDE 的 `brain/` | JSONL |
| GitHub Copilot CLI | `copilot` | `<copilot>/session-state/<会话>/events.jsonl` | JSONL |
| WorkBuddy | `workbuddy` | `~/.workbuddy/projects/**/*.jsonl` | JSONL |

Claude Desktop 在上游显示为「未接入」，暂不处理。

### 2. 用户点名的四个

| Agent | 本机存放 | 结论 |
| --- | --- | --- |
| **WorkBuddy** | `~/.workbuddy/projects/**/*.jsonl`；索引库 `~/.workbuddy/workbuddy.db` | ✅ 移植上游，再按第四节补强 |
| **ZCode** | `~/Library/Application Support/ai.z.zcode/zcode.db`（`sessions` 表：`agent_id`、`title`、`claude_code_session_id`） | ✅ 但不需要新解析器，见下 |
| **Trae**（TRAE SOLO CN） | `~/Library/Application Support/TRAE SOLO CN/ModularData/ai-agent/database.db` | ❌ 文件头不是 SQLite，已加密 |
| **豆包** | `~/Library/Application Support/Doubao/sdk_storage/<id>/messages.db` | ❌ 同样加密 |

**ZCode** 是个外壳：内置 Claude Code、Codex、Gemini CLI、OpenCode（`~/.zcode/agents/`），真正的会话记录落在各自的默认目录（如 `~/.claude/projects/`）。所以 ZCode 支持 = 读 `zcode.db`，给这些会话打上「来自 ZCode」的标记并用它的标题，不重复计数。

**Trae、豆包**：本地没有可读的明文记录，暂停。之后如果官方提供导出功能，或找到明文来源，再评估。不做破解密钥之类的事。

### 3. 顺带可加：千问办公（QwenWork）

本机已安装，格式有完整的公开说明（见第七节）。

| 项 | macOS | Windows |
| --- | --- | --- |
| 事件流 | `~/.qwenworkcn/projects/**/*.jsonl` | `%USERPROFILE%\.qwenworkcn\projects\**\*.jsonl` |
| 权威库 | `~/Library/Application Support/QwenWorkCN/data/agents.db` | `%APPDATA%\QwenWorkCN\data\agents.db` |

要点：以 `agents.db` 为准（会话、标题、按 `sequence` 排好的消息）；项目 JSONL 里有只给模型看的注入内容，**不能**拿来兜底当对话。

## 四、WorkBuddy 补强点

上游 `workbuddy.rs` 只读 JSONL。按 migrate-doubao-assets 的规则补上：

| 规则 | 说明 |
| --- | --- |
| 以 `workbuddy.db` 为索引 | 只读库里未删除的会话；库里没有的 JSONL 不展示 |
| 标题 | `custom_title` → `title` → `aiTitle` 事件 → 第一条可见用户消息 |
| 项目归属 | `sessions.is_playground = 0` 才算项目会话；项目名取 `cwd` 的末级目录 |
| 用户消息 | 优先 `content[].providerData.content`（原始输入）；否则只取顶层 `<user_query>`；再否则去掉 `<system-reminder>` 后的文本 |
| 过滤 | `providerData.isMeta = true` 的用户消息是内部通知，不算用户发言 |
| 助手消息 | 只有带顶层 `message` 字段的 `output_text` 才是最终回答，其余是过程播报 |

## 五、方案设计

### 1. Agent 注册表

每个 Agent 一条记录，后端统一管理：

| 字段 | 说明 |
| --- | --- |
| `id`、显示名、图标 | 和上游一致 |
| 候选目录 | 按平台分别列出：macOS `~/.xxx`、`~/Library/Application Support/…`；Windows `%USERPROFILE%`、`%APPDATA%`、`%LOCALAPPDATA%` |
| 环境变量 | 如 `CLAUDE_CONFIG_DIR`、`CODEX_HOME`，优先于候选目录 |
| 解析器 | 指向 `providers/` 里的实现 |

### 2. 自动识别

- 启动和「重新扫描」时，逐个检查候选目录是否存在、里面有没有会话文件。
- 设置 → 应用配置里列出全部 Agent：识别状态、实际读取的目录、会话数；每个可以手动改目录、开关显示（参照 CC Switch「应用」页的「显示」开关）。

### 3. 自定义添加

用户选一个目录，再选格式。常见格式只有几类，很多工具彼此复用：

| 格式族 | 代表 |
| --- | --- |
| Claude 风格 JSONL | Claude Code 及其衍生工具 |
| Codex rollout | Codex |
| `input_text` / `output_text` 消息流 | WorkBuddy、千问办公 |

自定义来源用对应格式族的解析器读；读不出来时明确提示「格式不匹配」，不猜。

### 4. 跨平台与只读

- 路径一律从系统目录 API 取（home、`APPDATA` 等），不写死分隔符。
- SQLite 一律只读打开。对方 App 正在运行、只读打不开时，复制一份数据库和 WAL 到临时目录再读，读完立即删除（千问办公的做法）。
- 永远不修改、不删除来源数据。

### 5. 对已有功能的影响

| 功能 | 需要跟着改 |
| --- | --- |
| 左侧树、筛选 | Agent 列表从写死的 3 个改成读注册表 |
| 工作台 Token 用量 | `usage_overview.rs` 按 Agent 补用量提取（上游 `session_usage_*.rs` 可参照） |
| 设置 → 应用配置 | 改成全部 Agent 的列表 |
| 图标 | 从上游带过来 |

## 六、分期

| 期 | 内容 | 产出 |
| --- | --- | --- |
| 1 | 移植上游 12 个 Agent 的解析器和目录配置 | 树里能看到这些 Agent 的会话 |
| 2 | WorkBuddy 补强；新增千问办公 | 标题、删除状态、可见消息与原 App 一致 |
| 3 | ZCode：读 `zcode.db` 打标记 | 能区分哪些会话来自 ZCode |
| 4 | 注册表、自动识别、自定义添加、设置页 | 用户能看到识别结果、能自己加目录 |
| 5 | 工作台用量覆盖新 Agent | Token 统计包含全部来源 |
| — | Trae、豆包 | 暂停，等可读来源 |

每期都要在 macOS 上实测；Windows 至少用单元测试覆盖路径解析，有条件时实机验证。

## 七、参考

| 来源 | 用途 | 注意 |
| --- | --- | --- |
| cc-switch（github.com/farion1231/cc-switch） | 解析器、目录配置、用量提取 | MIT，可移植 |
| migrate-doubao-assets（github.com/Xcoder-xx/migrate-doubao-assets）的 `references/import-sessions.md` | WorkBuddy、千问办公的存储格式与可见消息规则 | 仓库**没有许可证**，只参考格式说明，不复制代码 |

## 八、待确认

- Windows 上 WorkBuddy、ZCode、Trae、豆包的实际目录（本次只在 macOS 上看过）。
- ZCode 里的 Codex、Gemini 会话能否和对应原生会话一一对上（目前只确认了 Claude Code 通过 `claude_code_session_id` 关联）。
- 是否要支持 Claude Desktop（上游也未接入）。
