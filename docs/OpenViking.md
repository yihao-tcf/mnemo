# Mnemo 与 OpenViking

## 连接与启用

打开设置中的索引页，找到 OpenViking。初始关闭同步。

- 本机快捷连接读取当前用户的 `~/.openviking/ovcli.conf`，只接受 `http://localhost:1933` 和 `http://127.0.0.1:1933` 及非空 `api_key`。
- 点击“添加配置”可连接自建开源服务。填写配置名称、服务根地址、用户 API Key、账号 ID 和用户 ID。使用默认身份时可留空 ID 让服务解析。远程地址须用 HTTPS，可带反向代理路径前缀，不要加 `/api/v1`。回环地址支持 HTTP。请求使用 X-API-Key，非空标识通过 X-OpenViking-Account 和 X-OpenViking-User 发送。无需管理密钥。
- 选择火山托管时预填 `https://api.vikingdb.cn-beijing.volces.com/openviking`，只发送 Bearer 用户密钥。该选项未做托管实测，兼容性以实际服务为准。
- “验证并保存”调用 fs/stat 解析个人目录，不写测试文档。验证只代表身份可读。后台写入还要求资源权限、向量和摘要模型可用。密钥保存在系统凭据库，不回填界面。客户端不跟随重定向，不走系统代理。服务端模型可能接收正文和查询。
- 暂停同步后可以切换连接、更新凭据。保存或切换后需手动开启同步。各连接保留各自的索引目录和同步记录，切回后重新比对，也会处理离线时删除的条目。切换前的服务保留旧副本。更换电脑后需重新配置凭据。避免用多个别名反复添加同一服务，包括同时用本机快捷连接和自定义连接，否则会生成独立副本。

在设置的索引页打开 OpenViking。首次开启会将所有空间的有效记忆和 Wiki 纳入队列。每个 Mnemo 数据库使用独立的 mnemo-UUID 资源目录，设置页显示实际路径。迁移前备份 Mnemo 数据目录和 Vault，关闭桌面端和写入中的 MCP 客户端后复制，以保留数据库和 Markdown 的一致版本。不要同时运行同一数据库的多个写入副本。

## 检索模式

打开同步后按连接选择，旧连接默认混合。关闭同步会恢复本地检索，重新开启会恢复该连接上次的选择。

- OpenViking 使用服务端向量模型，跳过 Mnemo 记忆向量补建、查询和本地向量查重。无需在索引页配置向量模型。断连时仍可关键词搜索。
- 混合检索同时使用已配置的索引模型，未配置时可单独靠 OpenViking。仅本地检索停止远端查询，但保留正文同步。若要停止上传，请关闭同步。
- 前两种模式会将 MCP 新增记忆的标题和描述发往服务查重，跳过敏感主题和密钥扫描命中项。仅将已同步、可见且服务得分至少 0.85 的结果列作候选。服务分数并非概率，模型不同可能误报或漏报。确认独立的记忆可用 force=true，不按语义自动合并。
- Hook 仍需单独授权。会话历史索引、Dreaming 生成模型另行配置。切换模式保留已有向量缓存。

## 读写与检索

- SQLite 负责记忆状态、版本、权限和图谱，Vault 保存 Wiki 文件。OpenViking 资源保存记忆标题、描述和正文或 Wiki 全文，不上传原始会话和整库。资源不是完整数据库备份。Agent 原生记忆不上传。重新同步时，旧版已同步且远端未修改的原生记忆索引副本会按既有清理规则移除，原始文件不变。密钥扫描命中的内容、敏感主题记忆、非活动或归档记忆不进入索引。扫描不能识别所有隐私信息。
- 新建 Wiki 页面可选择 UTF-8 Markdown 或 TXT 文件（最多 1 MiB），选择空间和目录并确认标题。导入为独立正文，后续编辑在 Wiki 内进行，原文件不会随之更新。
- 数据变更通过 SQLite 触发器与业务写入一同登记。后台按类别和本地 ID 的 SHA-256 定位固定资源，等待索引完成并回读核对。源数据变化时旧命中暂不参与检索。删除或归档后清理对应资源。
- v0.5.8 的 context 模式不支持 target_uri。记忆检索在 all 模式将定域 find 结果接入本地多路排序，沿用原有过滤和上下文预算。Wiki 按本地空间过滤与合并，阅读时校验远端副本，图谱、反链和版本仍来自本地。
- 断连后可继续本地工作。桌面端运行时自动重试，退出时未完成项保留。恢复后检查待处理数量。需要核对服务端丢失或被手工修改的资源时，在设置中点“重新核对”。远端独立修改会触发冲突。先另存双方内容，合并到本地后将对应远端文档恢复到上次同步版本或合并后的正文，再重新核对。服务端没有跨两次请求的原子比较写入保障，避免同步中手工编辑同一远端文档。
- 关闭开关停止后续同步和远端检索，保留远端资源，已发出的请求可能完成。需要回退时先关闭，保留本地数据目录和 Vault，重新启用可再次核对。不要把已同步数量当作实时在线状态。


## Windows x64 交付与验收

2026-12-15，Mnemo 1.0.0。安装包位于 `app/src-tauri/target/release/bundle/nsis/Mnemo_1.0.0_x64-setup.exe`。SHA-256 为 `8FDD432D4BA705476EE1C158A7F60E2BFA6E783CC38F6113F986040E2F7EAFDB`。直接运行需将 release 目录的 mnemo.exe 和 mnemo-mcp.exe 放在一起。需要 WebView2。

- 在 app 目录使用 pnpm build、pnpm tauri build --bundles nsis。本次为降低链接峰值设置 CARGO_BUILD_JOBS=2、CARGO_PROFILE_RELEASE_LTO=false、CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16。Windows 路径兼容修复覆盖工作树范围判断和会话来源通配。未修改浏览器扩展或增加 WebView 网络权限。
- 前端 TypeScript 和 Vite 通过，Vite 提示大分块。Oxlint 扫描 5 个改动文件，0 诊断。cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets 通过，lib test 有 47 条警告（含重复）。git diff --check 通过。
- PowerShell 7 执行 `./scripts/test-windows.ps1 -Live`，依赖 Windows SDK 的 mt.exe 和本机 ovcli.conf。脚本隔离数据目录，为测试程序嵌入公共控件清单。601 项单元测试通过，4 项默认跳过。另跑 6 项集成相关测试全部通过，内含上述跳过的 3 项真实 OpenViking 测试，余下 WSL2 Hermes 环境测试未跑。
- 实测本机 OpenViking v0.5.8，无凭据返回 401。桌面端经回环代理的 /proxy 前缀验证配置、写入、检索、回读、编辑和删除。代理返回 503 时查看本地副本并新增 Wiki，恢复后自动清空队列。两种文件导入、双向链接、缩放和点选节点通过。
- 解包运行 NSIS 内的主程序和 MCP，重启确认 3 项同步、0 待处理，检索命中 OpenViking，Wiki 保留两版本和一条出链，图谱两个节点。测试后归档测试记忆、删除测试页，待处理和已同步均归零，暂停并验证切换。未执行覆盖安装及卸载，未实测公网 HTTPS 自建服务或火山托管。初版钩子仅本地，后续版本可单独授权。桌面检索和 MCP 的 all 模式使用 OpenViking。

## Agent 接入、自动召回和 Dreaming

1. 在连接器中心按需给 Agent 安装 Mnemo MCP、使用说明和 Skill。说明和 Skill 指导调用，MCP 执行。已有原生 OpenViking 插件可用于独立资料，避免对同一事实重复写入、重复注入。不要手工编辑 Mnemo 的同步目录。
2. 需要自动注入时再安装 Mnemo 生命周期钩子。会话开始使用本地规则，结束回写只针对支持该事件的 Agent。设置 → 索引 → OpenViking 启用同步后，可独立允许提问钩子查询当前服务。默认关闭，暂停时停用，恢复同一连接保留选择，切换连接清除授权。所有使用该配置的钩子共用授权。符合条件的提问核心部分最多 500 字，会经过密钥扫描，仍可能含业务信息，服务可能再调用外部模型。
3. 提问查询为 OpenViking 预留 1.1 秒，失败继续使用本机候选。钩子总时限仍为 3 秒。仅匹配同步完成的本地 ID，继续应用项目范围、状态、覆盖率与长度限制。日志命中项 via 包含 openviking 表示该路参与。纯语义命中也可能因字面覆盖不足不注入。
4. Dreaming 在桌面进程调度。选择 Dreaming 或摘要模型，手动试跑后按需开启计划。检查时窗、冷却、键鼠空闲、会话静默、变更量、供电。Windows 通过当前会话 GetLastInputInfo 和 GetSystemPowerStatus 判断。模型工具搜索可走混合召回，审核、提议、回滚由 Mnemo 管理。实际落库的有效记忆和 Wiki 正文变化进入同一同步队列。外部 AI 可通过 Mnemo 的 dream_next / dream_act 协作。
5. 主动页依赖本地会话整理、工作事件、记忆和卡片。首次回扫需要本地活动。OpenViking 独有的原生记忆和资料不会自动进入这些流程。保留本地数据库与 Vault 备份。桌面退出时独立 MCP 写入可排队，重开桌面后同步。

## 连接器补充验收

连接器继续使用 Mnemo，OpenViking 提问召回按连接授权，修复 Windows Dreaming 空闲和供电检测。601 项常规及 6 项专项通过。隔离目录 MCP 写入、搜索、桌面授权、Codex 格式 Hook、安装包解包重启并命中 lexical 和 openviking、归档同步清零、主动页与计划配置已验证。未修改日常 Agent 配置，未跑真实模型整轮 Dreaming、定时触发或主动回扫。新版安装包与哈希见 mnemo-openviking.md。

## 三模式版本验收

2026-12-15 三模式交付。按连接保留选择，默认混合。OpenViking 模式免配 Mnemo 记忆向量模型，断线关键词兜底，MCP 查重只提示。重启复测曾自动导入 65 条原生记忆，其中部分同步至测试服务；已删除测试目录并确认 404，无法核实下游模型留存。修复后 65 条原生同步数为零，唯一有效测试记忆同步成功，真实 MCP 改写查重返回 openviking 且未新增。603 常规通过，4 忽略，8 专项含 3 真实联调通过，Clippy 47 警告。NSIS SHA256 317BFA805C1600E25AB6C8A903F9ACD907D6D12E8A884D2038B4A809B2ECAEB6。

## Qoder CN / WorkBuddy / DSH 接入验收（2026-12-16）

- 隔离 Qoder CN 与 Qoder 国际版：Qoder CN 使用 `~/.qoder-cn`（设置、会话、MCP、Hook、Skill、使用说明、规则），Qoder 国际版继续使用 `~/.qoder`，不再共用配置或会话来源。Qoder CN 1.1.107-hotfix.6 的配置与真实状态检查为 A 级（hook / mcp / skill / guide 全部最新）。
- WorkBuddy 5.13.1：`~/.workbuddy/mcp.json` 注册 Mnemo MCP（`MNEMO_CLIENT=workbuddy`），`settings.json` 安装生命周期 Hook，`skills/mnemo` 安装 Skill。修改 `mcp.json` 后 WorkBuddy 会把该服务列为待信任，需在“MCP 服务管理”点一次“信任”才会加载 MCP；Hook 不受信任状态影响。
- DSH Desktop Beta：官方 Claude 兼容钩子桥在沙箱内无法打开 `~/.mnemo/mnemo.db`，改为内置原生 Cordis 插件 `mnemo-dsh-bridge`，安装在 profile 的 `node_modules/mnemo-dsh-bridge/` 并在 `cordis.patch.yml` 登记条目，由插件在沙箱外调用 `mnemo-mcp recall-hook`。Skill 描述改为单行纯量，兼容 DSH 的 frontmatter 解析。
- 跨 Agent 只读记忆接续（虚构演练 “雾松纸鸢492”，回执 `MS-58397`，下一步“核对青灰色封签”）：
  - DSH：会话注入成功，会话日志含 `<mnemo-recall>` 与目标记忆；`recall_log` 记录启动注入 1248 字（6ms）和提问召回 461 字（542ms），`dsh-mcp-client` 的 memory_search / memory_get 均为 ok；界面回答与记忆一致。
  - WorkBuddy：会话启动注入 1248 字（12ms），提问召回 214 字（549/301ms），`workbuddy-executor-mcp` 的 memory_search / memory_get 均为 ok；界面回答与记忆一致。
  - Qoder CN：MCP 握手已连接（`mcp_connection` 记录 `qoderclicn 1.1.107-hotfix.6`，命令 `D:\Mnemo\mnemo-mcp.exe`），历史 `tool_call` 有真实 `qoderclicn` 的 memory_search / memory_get 成功记录；当前构建的 Hook 命令手工验证可输出 Claude 格式 JSON 并写入 `recall_log`。本轮 Qoder CN 桌面端提示“当前没有可用模型”（账号每日额度/积分耗尽，历史日志 403 Daily allowance exhausted、credits 为 0），未能完成当前构建下的真实模型对话复述；其内置 CLI 也未单独登录，故 Qoder CN 记为“配置、状态检测、MCP 握手与 Hook 入口已验证，模型整轮待账号恢复后复测”。
- 测试与构建：611 项单元测试通过、4 项忽略。最终 NSIS 安装包 `D:\Mnemo\Mnemo_1.0.0_x64-setup.exe`，16,626,582 字节，SHA256 `8fafed9188d5fe83a9b616d00ceee7c07a67bb1cdf0ddc75bb20ecde64887c32`；已部署 `D:\Mnemo\mnemo.exe`（34,116,096 字节，SHA256 `a7aa81bf50483a3ffea11b56c1804aef0295f890a57179b75bf2798c0695dd34`）和 `D:\Mnemo\mnemo-mcp.exe`（14,121,472 字节，SHA256 `44b9f67f190d4ea4939ad8cf48a6de013a4db5913db23a2eee1efb7d1466ce07`），旧版本备份为同目录 `.before-release-20261216-1506`。
