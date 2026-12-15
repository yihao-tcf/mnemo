# 智忆 Mnemo · 桌面端

Tauri 2（Rust + React + TypeScript）跨平台桌面应用。第一阶段做「会话记录」和「Agent 记忆」：读取本机各 Agent 的会话，以及它们自己写下的记忆文件。**只读**，不修改任何原始记录。

界面布局参考 iTerminal：

- **顶栏**：后退 / 前进（⌘[ / ⌘]）、收起侧栏（⌘B），右边是当前页面的标题与操作（会话阅读页的标题和按钮就在这里）。
- **左侧图标栏**（参考 Muse）：最上面是头像，点开右侧身份面板（「动态」= 某天每日笔记里的记录；「身份」= 名字和四张身份卡片，点卡片后面板挪到左边、右边阅读 / 编辑这份文件）；中间上下居中排开全部菜单：首页、对话、记忆、历史会话、笔记日历、Dreaming 中心；最下面是设置（⌘,）。检索测试在设置 → 索引，MCP 调用记录在设置 → 连接器中心。
- **首页**：顶部一个输入框（回车进入「对话」）；下面是会话 / 项目 / 有效记忆 / 待复核 / 与事实不符 / Wiki 页面数字卡片，用量统计，各 Agent 与会话最多的项目，最近的会话。
- **对话**：智忆助手（单一对话，可切新话题、清空记录）：通过本机 MCP 查记忆和历史会话，看动态、整体状态和 Dreaming 状态，回答流式输出、可停止，工具调用可展开看输入和结果；生成日报 / 周报 / 月报在后台进行，完成后在报告列表里看；回答里的页面、记忆、会话、报告是高亮链接，点了跳转；接近模型上下文上限时自动压缩较早的消息。
- **笔记日历**：顶部「日历 | 报告」切换；报告可选日报 / 周报 / 月报 / 自定义时间段和极简 / 标准 / 详细 / 汇报 / 自定义模板风格（带预览），在后台生成（列表里显示进度，完成时提示），结果是 Markdown，可复制、导出，默认保留 30 天（可改）。
- **Agent 记忆**：Claude Code、Codex、Qoder、WorkBuddy、千问办公、Hermes 自己写下的记忆（只看不标注）。左侧树 Agent → 全局 / 项目 → 记忆文件；右侧是属性（类型、关键词、更新时间、文件）和 Markdown 正文，Hermes / 千问办公用 `§` 分隔的文件逐条显示；Claude 记忆可一键打开写下它的会话。
- **对话 / 轨迹**：会话页顶栏标题前可切换。轨迹视图的样式、配色与文案取自 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 的 Trajectory 组件（MIT）：时间概览 + 按轮次、按步分组的事件记录表（输入 / 输出 Token、耗时）+ 事件详情（概述、参数、结果、输出、思考、用量、计时）。
- **二级侧栏**（可收起）：会话树默认全部收起、只显示到 Agent 这一层，顶部有「全部收起」按钮；Agent → 项目（空间图标）→ 工作目录（文件夹图标，项目下有多个时才出现）→ 会话 → 子 Agent，单行显示、悬停看完整内容；设置页是分区目录。
- **内容区**：会话阅读页照搬 cc-switch。
- **设置**（保存在 `~/.mnemo/settings.json`）：通用 —— 界面语言（简体中文 / English / 跟随系统）、明暗主题、开机自启、关闭时最小化到托盘（同 cc-switch「通用」）；应用配置 —— 各 Agent 的会话目录（同 cc-switch「应用配置 → 配置目录」），支持记忆的 Agent 另有「记忆目录」（不指定时由 Agent 目录推导）。

## 运行

需要 Rust 1.95（Homebrew 安装的 rustup 不会自动加入 PATH）和 pnpm：

```sh
export PATH="$(brew --prefix rustup)/bin:$PATH"
pnpm install
pnpm tauri dev                          # 开发模式
pnpm tauri build                        # 打包安装包
pnpm tauri build --debug --bundles app  # 只打调试版 .app
```

本机连不上 crates.io，`src-tauri/.cargo/config.toml` 配置了清华 TUNA 镜像，只影响本项目。

后端测试与真实数据扫描：

```sh
cd src-tauri
cargo test
cargo run --release --example scan   # 打印本机会话统计
```

### 在浏览器里预览界面

不启动桌面应用也能用真实数据看界面：

```sh
cd src-tauri && cargo run --example devbridge   # 只读后端，监听 127.0.0.1:1421
pnpm dev                                        # 另开终端，打开 http://localhost:1420
```

`src/dev/tauriShim.ts` 只在 vite 开发模式、且不在 Tauri 里时生效，把命令转发给 devbridge。复制、保存、打开终端这类操作在浏览器预览里不可用。

要用测试数据、不碰真实的 `~/.mnemo`：用 `.claude/launch.json` 里的 `mnemo-devbridge-e2e`（`HOME=/tmp/mnemo-ui-e2e`、不用钥匙串，端口 1431）配 `mnemo-web-e2e`（端口 1430）。前者直接跑编译好的程序，先在 `src-tauri` 里 `cargo build --example devbridge --bin mnemo-mcp`。

## 目录

| 路径 | 内容 |
| --- | --- |
| `src-tauri/src/session_manager/` | 会话读取与解析、恢复会话的终端调用，移植自 cc-switch |
| `src-tauri/src/agent_memory.rs` | Agent 记忆：各 Agent 记忆目录的扫描、解析（YAML 头、`§` 条目）与读取校验（智忆新增） |
| `src-tauri/src/workspace.rs` | 项目归并：工作目录 → git 仓库 / worktree → 项目（智忆新增） |
| `src-tauri/src/usage.rs` | 会话 Token 汇总（智忆新增，口径同 cc-switch 用量统计） |
| `src-tauri/src/settings.rs` | 设置：语言、主题、开机自启、托盘，以及各 Agent 自定义目录（设置 → 环境变量 → 默认） |
| `src-tauri/src/shell.rs` | 托盘图标、关闭时最小化到托盘、开机自启 |
| `src-tauri/src/commands.rs` | 前端可调用的命令 |
| `src-tauri/src/{config,codex_config,dsh_config,error}.rs` | 兼容垫片，对齐 cc-switch 同名函数 |
| `src/components/sessions/reader/` | 会话阅读页，原样取自 cc-switch |
| `src/components/sessions/SessionTree.tsx` | 左侧会话树（智忆） |
| `src/components/shell/{TopBar,IconRail,PlannedPage}.tsx` | 顶栏、图标栏、规划中的页面 |
| `src/components/settings/` | 设置页；`SettingsLayout`、`DirectorySettings` 取自 cc-switch |
| `src/components/memory/` | Agent 记忆页：记忆树 `MemoryTree`、阅读页 `MemoryReader` |
| `src/components/trace/` | 轨迹视图（数据投影 `traceModel.ts` + 界面 `TraceView.tsx`） |
| `src/components/dashboard/` | 首页（检索框、最近记忆、统计） |
| `src/components/ui/`、`src/lib/`、`src/styles/ccswitch.css`、`tailwind.config.cjs` | cc-switch 的设计 token 与基础组件 |
| `src-tauri/src/memory/` | 记忆大脑（04）：记忆库 `store`、检索 `recall`、每日笔记 `daily`、Vault 双向同步 `vault`、空间 `space`、双链 Wiki `wiki`、身份与规则同步 `profile`、Dreaming `dream`、HTTP API `rest`、命令行 `cli`、Hook `hook`、MCP 工具 `mcp_tools`、追溯 `explain`（memory_explain）、后台活动 `activity`（动态里的后台记录）、笔记索引 `notes_index`（每日笔记 / Wiki 段落进检索）；前端统一走 `memory_call`（`api.rs`） |
| `src/components/{daily,wiki,profile,dream}/` | 笔记日历、双链 Wiki、身份面板与「设置 → 身份」、Dreaming 中心 |
| `src/components/brain/` | 上面几页共用的小组件（徽标、Diff、Markdown 编辑器）和轮询 hook |
| `src/components/{connectors,settings/VaultSettings.tsx}` | 设置里的连接器中心（HTTP API、命令行）和 Vault 与空间 |
| `src/i18n/` | cc-switch 的中英文文案子集（`zh.json` / `en.json`）+ 智忆自己的文案 `mnemo.ts`、`memories.ts`、`brain.ts`（04 各页） |

## 与 cc-switch 的关系

后端 `session_manager/` 和前端 `reader/`、`ui/` 等移植自 [cc-switch](https://github.com/farion1231/cc-switch)（MIT，参考版本 `fe99cae`，许可证见 `src-tauri/src/session_manager/LICENSE-cc-switch`）。改动：

- 只保留 Claude Code、Codex、DeepSeek Harness 三个解析器，其余 Agent 需要时从上游对应版本取回。
- 删除会话：后端去掉；阅读页「更多」菜单里的「删除…」换成「下载原始记录」。
- 页头（`AppPageHeader`）在有统一顶栏时投射进顶栏，返回按钮由顶栏的「后退」代替。
- `SessionMeta` 新增 `parentSessionId`、`relation`、`agentRole`；Codex 子 Agent 会话不再被跳过，而是挂到父会话下。
- 页头的 Token 总数：cc-switch 读自己的用量数据库，智忆直接汇总会话记录（Claude 按 API 响应 id 去重）。
- `lib/api` 只保留会话接口；`AppGlyph` 只内置三家图标；金额只按美元显示。
- 未使用的上游代码保留原样（`#[allow(dead_code)]`），方便以后和上游对比同步。

## 已知限制

- Claude Code 的子 Agent 记录（`<会话>/subagents/agent-*.jsonl`）还没接入：本机没有样例数据，格式未验证。
- Token 用量缓存在 `~/.mnemo/usage-cache.db`（同 cc-switch 不每次实时重算）：每个会话文件只读一次，之后按读到的位置接着读新增内容；第一次统计要把全部记录读一遍，之后启动直接用缓存。Agent 已清理掉的会话，历史用量仍保留，在用量明细里显示为「已清理的会话」。删掉这个文件即可重建。
- 不做文件监听，刷新方式同 cc-switch：会话列表、阅读页、记忆读取后 30 秒内视为最新，之后切回窗口时自动重新读取；也可以点「重新扫描」/「重新读取」。重新扫描后，正在看的会话有新消息会自动重读。
- 不归档原件：Claude Code 默认 30 天删除旧会话，归档在后续阶段做。
- 轨迹里模型输出的耗时按相邻记录的时间差估算（会话记录里没有逐次请求的计时），详情的「计时」页会注明来源。
- 云端账号未接入。
- 恢复会话固定用 macOS 的「终端」App；其他平台只复制恢复命令。
