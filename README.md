<div align="center">

**简体中文** · [English](README.en.md)

# 智忆 Mnemo

**个人 Agent 记忆管理：本机所有 AI Agent 共用的一个记忆大脑**

把 Claude Code、Codex、Cursor、Antigravity、Kimi、Qoder 等 Agent 的会话和它们自己写下的记忆统一收进来，
整理成可检索、可核验、可回滚的记忆，再通过钩子和 MCP 喂回给下一个 Agent，让它接着上一次的结论干活。

`Tauri 2` · `Rust` · `React + TypeScript` · `SQLite + Markdown` · `MCP`

[上手指南](docs/上手指南.md) · [MIT 许可证](LICENSE) · [核心功能](#核心功能) · [架构](#核心架构) · [记忆存储](#记忆存储管理) · [接入方式](#接入-agent-的四种方式) · [从源码构建](#从源码构建)

![首页](docs/assets/screenshots/01-home.png)

</div>

> 本项目是个人开源项目，仅供学习与技术交流，按现状提供、不做任何担保。使用前请阅读[免责声明](#免责声明)。
>
> 文中截图都来自虚构的演示数据（演示用户 Alex，项目 acme-shop / fiber-monitor / blog-site），不含真实会话。

---

## 为什么做这个

每个 Agent 都有自己的记忆，但彼此不通：

- Claude Code 昨天定下的方案，今天换 Codex 就要重新讲一遍；
- 会话一多就找不到「上次是怎么解决的」，Claude Code 默认 30 天还会删掉旧会话；
- Agent 自己写的记忆没人核对，过时了、写错了照样被一遍遍注入；
- 同一套个人偏好和规则，要在 CLAUDE.md、AGENTS.md、GEMINI.md 里各维护一份。

智忆的做法是：**本机中立、只读原始记录、所有结论可追溯到原话**。它不替代任何 Agent，只在旁边做一个大家共用的记忆层。

## 核心功能

| 模块 | 能做什么 |
| --- | --- |
| **历史会话** | 只读扫描 30+ 种 Agent 的会话文件，按 Agent → 项目 → 工作目录 → 会话 → 子 Agent 归档；阅读页、轨迹视图、Token 与费用统计，一键在终端恢复会话 |
| **记忆** | 三个视图：Agent 原始记忆（各家自己写的记忆文件）、全部记忆（智忆的结构化记忆库）、双链 Wiki（按问题组织的知识页 + 图谱） |
| **每日笔记** | 每小时把新会话增量整理成当天笔记并提取记忆；可一次性导入安装前的历史会话；日报 / 周报 / 月报在后台生成 |
| **Dreaming** | 闲时离线整理：扫描 → 核验 → 整合观察 → 编修 Wiki → 刷新常驻层，五个阶段每一步留痕、整批可回滚 |
| **主动** | 从各 Agent 的对话里自动归出「事」：到哪了、下一步、卡在哪、等你拍板的问题；每天 8:30 推送简报 |
| **对话** | 内置智忆助手，通过本机 MCP 查记忆和历史会话、生成报告，回答里的记忆 / 会话 / 页面可点击跳转 |
| **身份与规则** | USER / IDENTITY / SOUL / AGENTS 四张卡片，一处编辑，受控同步到各 Agent 的原生规则文件 |
| **连接器中心** | 一键给检测到的 Agent 装好钩子、MCP、技能、使用说明；目录范围控制哪些项目对外可见；调用记录可审计 |
| **MCP / Skills 管理** | 统一管理各 Agent 的 MCP 服务器和 Skills（移植自 cc-switch） |

### 主动：从对话里自动归出来的「事」

不用手动建待办。智忆按项目把各 Agent 的会话归成一件件事，标出进度、下一步和等你回答的问题；点开能看到时间线，每一格都能跳回原始会话，还能「在原 Agent 里继续」或复制接力提示词交给别的 Agent。

![主动 · 事](docs/assets/screenshots/02-proactive.png)

![事的详情与时间线](docs/assets/screenshots/03-proactive-detail.png)

### 历史会话：只读归档，支持对话与轨迹两种视图

![会话阅读页](docs/assets/screenshots/04-session-reader.png)

轨迹视图按轮次和步骤展开输入、模型、工具三条时间线：

![轨迹视图](docs/assets/screenshots/05-trace.png)

### 记忆：结构化、带来源、可核验

每条记忆都有类型、层级、来源、可信度、活跃度和修改历史，可以标「确认无误 / 过时 / 错误」，也可以写一条新的取代它。

![全部记忆](docs/assets/screenshots/07-all-memory.png)

Agent 自己写下的原生记忆（如 Claude Code 的 `memory/*.md`）原样只读展示，同时自动导入记忆库参与检索：

![Agent 原始记忆](docs/assets/screenshots/06-agent-memory.png)

### 双链 Wiki：按问题组织的知识页

每页回答一个问题（例如「大促时库存扣减如何保证不超卖？」），页与页之间用 `[[双链]]` 连接，按项目空间聚类成图谱。Wiki 由 Dreaming 根据记忆合成，人工改过的段落会标「人工修订」，之后不会被覆盖。

![Wiki 图谱](docs/assets/screenshots/08-wiki-graph.png)

### 每日笔记：每天做了什么一目了然

![笔记日历](docs/assets/screenshots/09-daily-calendar.png)

### 身份与规则：一处编辑，各 Agent 同步

![身份卡片](docs/assets/screenshots/10-identity.png)

### 连接器中心：一键接入 Agent

![一键接入](docs/assets/screenshots/11-connector.png)

### Dreaming：闲时离线整理

时间窗、键鼠空闲、会话静默、接电源、增量门槛同时满足才自动运行，也可以手动「立即执行」或邀请其他 AI 通过 MCP 来做。

![Dreaming 计划配置](docs/assets/screenshots/12-dreaming.png)

## 快速开始

> 完整步骤、截图和常见问题见 **[上手指南](docs/上手指南.md)**。

1. **安装**：把 `Mnemo_1.0.0_aarch64.dmg` 里的 `Mnemo.app` 拖进「应用程序」。安装包只做了 ad-hoc 签名，第一次打开前先执行：
   ```bash
   xattr -cr /Applications/Mnemo.app
   ```
2. **打开等一分钟**：自动只读扫描各 Agent 的会话，并导入它们自带的记忆。
3. **配模型**：设置 → 模型，添加一个模型服务（Anthropic / OpenAI 兼容 / Ollama），在「模型分工」里选日汇总模型和 Dreaming 模型。
4. **导入历史**：笔记日历 → 整理设置，打开后台整理，再用「导入历史会话」选天数（先看 Token 估算再确认）。
5. **接入 Agent**：设置 → 连接器中心 → 接入 Agent →「全部接入」，然后**重开**各 Agent 的会话。

## 核心架构

<p align="center"><img src="docs/assets/architecture.svg" alt="智忆核心架构" width="100%"></p>

几个关键取舍：

- **只读原始记录**：会话文件和 Agent 原生记忆只读不改；写回 Agent 配置时只改 `<!-- mnemo:managed -->` 区块，块外手写内容逐字节保留，关闭同步后原样还原。
- **检索不调用大模型**：召回靠 BM25 + 规则打分（可选本地或远程向量模型），钩子注入在毫秒级完成；大模型只用在每日整理、Dreaming、报告和对话助手上，而且都是可选的。
- **记忆有两个来源，走同一条合并路径**：Agent 任务收尾时通过 MCP 写入，后台从会话里提取；都经过同一个门禁（敏感信息扫描 → 去重 → ADD / UPDATE / SUPERSEDE / NOOP）。
- **确定性触发**：会话开始和每次提问由宿主程序的钩子触发召回，不依赖模型自己想起来调工具。

## 记忆存储管理

### 存储形态：Markdown 真身 + SQLite 索引

<p align="center"><img src="docs/assets/storage.svg" alt="存储形态：Markdown 真身 + SQLite 索引" width="100%"></p>

- 智忆写文件前先在 `vault_file` 记下内容哈希，监听到哈希一致就知道是自己写的，避免死循环；
- 在外部编辑器里改了文件：每日笔记重新解析人工内容，身份 / 规则重新下发受控块，Wiki 更新索引并标记「人工修订」；
- 启动时全量比对一次哈希，补上智忆没运行期间的外部修改；Vault 目录可以在设置里换（会全量重新解析）。

### 记忆的分层与生命周期

<p align="center"><img src="docs/assets/memory-lifecycle.svg" alt="记忆的分层与生命周期" width="100%"></p>

- **可信度与状态**：每条记忆带来源（`writer`）、可信度、核验状态（已核验 / 与事实不符 / 疑似过期）和取代链；人工标注优先于模型判断；
- **Dreaming 五阶段**：`scan`（不调模型，收集增量并跑零 Token 的规则核验）→ `fact_check`（只读代码 / Git / 会话核验增量）→ `consolidate`（整合成观察，一次最多改动 25%）→ `wiki`（编修问题页）→ `promote`（刷新 MEMORY.md，生成身份卡片的待确认 Diff）；
- **安全边界**：Dreaming 的只读工具限定在空间对应的项目目录内，敏感文件拒读，发往远程模型前先脱敏；不执行任意命令，不改业务代码和 Agent 原生文件；每一步都写审计，改前先快照，整批可回滚；
- **目录范围**：可以排除私人项目或只放行白名单，MCP / HTTP / 命令行 / 钩子 / 主动层的每个出口都按同一套范围过滤。

## 接入 Agent 的四种方式

| 方式 | 说明 |
| --- | --- |
| **生命周期钩子** | 会话开始时注入空间规则、身份契约和使用提示；每次提问按问题检索并注入相关记忆的索引行（默认最多 3 条、约 1200 Token） |
| **MCP 服务** | `mnemo-mcp` 随 App 一起打包，支持 stdio 和 HTTP（带 Token 认证、可选局域网） |
| **命令行** | `/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp search / get / explain / write / annotate / note / wiki` |
| **本地 HTTP API** | 默认关闭，端口 7822，供不支持 MCP 的工具调用 |

### MCP 工具

| 工具 | 用途 |
| --- | --- |
| `memory_search` | 检索记忆，同时返回相关笔记 / Wiki 段落和历史会话片段；支持多种问法、Token 预算、时点查询 |
| `memory_get` | 读取记忆正文与依据 |
| `memory_explain` | 追溯一条记忆（或笔记行）的来源、可信度与取代链 |
| `memory_write` | 写入 / 更新 / 取代记忆（多条一起写，自动查重） |
| `memory_annotate` | 标注记忆准确 / 错误 / 过时 |
| `memory_index` | 列出记忆索引 |
| `wiki_read` | 按主题或问题读 Wiki 问题页 |
| `history_session_search` | 关键词检索历史会话原文 |
| `history_session_inspect` | 查看某段会话的细节 |
| `daily_append` | 追加到今天的每日笔记 |
| `dream_next` / `dream_act` | 让外部 AI 代替智忆跑 Dreaming |

### 支持的 Agent

会话读取：Claude Code、Codex、DeepSeek Harness、OpenCode、Antigravity、Qoder、WorkBuddy、千问办公、Kimi Code、Cursor、Kiro、Octop、ZCode、Copilot、Pi、Hermes、OpenClaw、Qwen Code 等，也可以在设置里自定义会话来源。

一键接入（钩子 / MCP / 技能 / 说明）：连接器中心列出 30+ 个 Agent（含 Gemini CLI 这类只接钩子和 MCP、会话暂不读取的），按本机检测结果显示；各家配置文件的位置和格式见 [`hook.rs`](app/src-tauri/src/memory/hook.rs) 与 [`connector.rs`](app/src-tauri/src/memory/connector.rs)。

> 加密存储的 Agent（Trae、豆包、Qoder IDE）读不到会话；Muse 的数据在云端虚拟机上，需要另配镜像。

## 目录结构

```text
mnemo/
├─ app/                          桌面端（Tauri 2）
│  ├─ src/                       前端：React + TypeScript + Tailwind
│  │  ├─ components/             各页面：sessions、memory、daily、wiki、proactive、dream、profile、connectors …
│  │  ├─ i18n/                   中英文文案
│  │  └─ lib/api/                前端接口层
│  ├─ src-tauri/
│  │  ├─ src/session_manager/    会话读取与解析（各 Agent 的 provider，移植自 cc-switch）
│  │  ├─ src/agent_memory.rs     Agent 原生记忆扫描与解析
│  │  ├─ src/retrieval/          检索：分段索引、BM25、向量、MCP HTTP 服务
│  │  ├─ src/memory/             记忆大脑：store、recall、daily、vault、wiki、dream、hook、connector、
│  │  │                          mcp_tools、forget、gate、sensitive、proactive、report、assistant …
│  │  ├─ src/bin/                mnemo-mcp（MCP 服务 / 召回钩子 / 命令行）
│  │  └─ tests/ examples/        集成测试、devbridge（浏览器预览后端）、scan、locomo_eval
│  └─ scripts/build-mac.sh       打 macOS 安装包
├─ docs/
│  ├─ 上手指南.md                 新用户上手
│  ├─ plans/                     各阶段设计文档（01–10）
│  ├─ assets/                    README 架构图与截图
│  └─ prototype/                 早期交互原型文档
├─ prototype/                    早期单文件 HTML 原型
└─ bench/                        检索评测
```

## 从源码构建

依赖：Rust 1.95、Node.js 20+、pnpm。

```bash
cd app
pnpm install
```

```bash
pnpm tauri dev
```

打 macOS 安装包（会先编 release 版 `mnemo-mcp` 并作为 sidecar 打进 App）：

```bash
./scripts/build-mac.sh
```

后端测试：

```bash
cd app/src-tauri && cargo test
```

不启动桌面端、在浏览器里用演示数据看界面：

```bash
cd app/src-tauri && HOME=/tmp/mnemo-demo MNEMO_NO_KEYCHAIN=1 cargo run --example devbridge
```

```bash
cd app && pnpm dev
```

注意：

- 主程序必须走 `pnpm tauri build`（`build-mac.sh` 已包含），只跑 `cargo build` 再打包会漏嵌前端，装完白屏；
- 本机调试 `mnemo-mcp` 或钩子时先设 `HOME=/tmp/...`，避免写进真实记忆库；
- `src-tauri/.cargo/config.toml` 配了清华 TUNA 镜像，只影响本项目。

## 隐私与安全

- **全部数据留在本机**：`~/.mnemo/`，没有云端账号，没有遥测；
- **只读**：不修改、不删除任何 Agent 的会话文件；
- **写入门禁**：私钥、Token、口令等敏感内容在截断前扫描，命中整条拒绝；默认不记健康、信仰、财务等敏感个人话题（可在设置里打开）；
- **模型调用可选**：不配模型也能用会话归档、检索、钩子召回和 MCP；配了模型时，发往远程的内容先脱敏；
- **可回滚**：接入时第一次改某个配置文件前备份为 `.mnemo-bak`，断开时只删接入清单里记着的项；Dreaming 改动整批可回滚。

## 已知限制

- 目前只提供 macOS Apple 芯片安装包；Intel 需用 `build-mac.sh x86_64-apple-darwin` 自行打包，Windows 还没有安装包；
- 安装包是 ad-hoc 签名、未公证：首次打开要 `xattr -cr`，每次重装 macOS 会再次弹钥匙串授权；
- 装好后每日整理、Dreaming、Agent 接入默认都是关闭的，需要按[上手指南](docs/上手指南.md)手动打开；
- 换新版本后，已经开着的 Agent 会话仍在用旧的 `mnemo-mcp`，要重开会话才能用上新工具。

## 致谢

- 会话读取与阅读页移植自 [cc-switch](https://github.com/farion1231/cc-switch)（MIT），许可证见 `app/src-tauri/src/session_manager/LICENSE-cc-switch`；
- 轨迹视图的样式取自 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 的 Trajectory 组件（MIT）。

## 免责声明

使用本软件，即表示你已阅读并同意以下内容：

1. **项目性质**：智忆是个人开源项目，仅供学习与技术交流，按「现状」提供，不做任何明示或暗示的担保，包括可用性、准确性和适用于特定用途（详见 [MIT 许可证](LICENSE)）。作者不对使用本软件造成的任何直接或间接损失负责。
2. **与第三方无关**：本项目与 Anthropic、OpenAI、Cursor、Google 等文中提到的任何公司或产品都没有关联，也没有得到它们的认可或支持。文中出现的产品名称和商标归各自所有者。
3. **数据由你负责**：智忆只在你自己的电脑上读取各 Agent 已经生成的本地文件，数据存放在本机 `~/.mnemo/`。作者不收集、不上传，也无法访问你的任何数据。请只在你有权访问的设备和数据上使用，并遵守各 Agent 和相关服务的用户协议。
4. **模型服务由你负责**：模型服务是你自己配置的。配置后，相关内容会按你的设置发往对应的服务商。发送前会做脱敏，但规则不能保证识别出所有敏感信息。由此产生的费用、数据处理，以及你与服务商之间的协议关系，都由你自行承担。
5. **生成内容仅供参考**：记忆、笔记、Wiki、报告和 Dreaming 结果可能由大模型生成，可能不准确或已经过时。依赖这些内容做决定之前，请自行核对。
6. **配置改动**：接入 Agent 时会改动对方的配置文件（钩子、MCP、规则文件的受控区块）。第一次改动前会自动备份为 `.mnemo-bak`，但仍建议你先自行备份重要配置。
7. **禁止用途**：请勿将本项目用于违反法律法规或侵犯他人权益的用途，例如读取不属于你的设备、账号或数据。

## 许可证

[MIT](LICENSE)
