# 10 Dreaming 重构方案：规则优先、单次批处理、读时核验与人工裁决闭环

> 状态：**Phase 1 / 2 / 3 全部已实现并验证（2026-12-11）**（按用户偏好不展示单次人民币账单）。
>
> 承接与取代范围：承接 [04](04-超级记忆大脑架构.md)、[05](05-记忆演化与夜间整理补强.md)、[08](08-记忆引擎对标补强.md) 的四层记忆、观察结论、问题页 Wiki、ACT-R 遗忘、检索回放与整批回滚机制；**取代** 04/07/08 中的「夜间自动 V1 模型逐条读代码核验」及「非探索阶段多轮 `agent_loop`」执行范式。不推翻现有核心表结构，不动 `INDEX_VERSION`。

---

## 一、背景、实证问题与四条设计铁律

### 1.1 现状实证数据与源码根因

2026-12-11 真实运行 `dr_20261211_0101_c77a`（`deepseek-v4-pro`）实测：输入 `10,213,188` Token（缓存命中 `9,199,744`）+ 输出 `260,715` Token，共 500+ 轮，实扣 **18.9 元**（空闲时段约 9.5 元），核验 75 条记忆仅查出 1 条错。汇总 4 次历史运行（12-07～12-11），累计模型核验 594 条仅检出 21 条不符（检出率 **3.5%**）。

源码审计定位出 6 个结构性问题：

| # | 问题 | 源码位置 | 影响 |
|---|---|---|---|
| 1 | 夜间 V1 逐条读代码核验 | `dream.rs:1894-1942` | 占 ~80% 输入成本、检出率 3.5%；且强绑代码/Git，非代码工作区失效 |
| 2 | 非探索阶段套多轮 `agent_loop` | `dream.rs:2237, 2627, 3115` | `consolidate`/`wiki`/`promote` 输入已在本地齐备，却逐次调工具重传整包历史，呈 `O(K²)` 膨胀 |
| 3 | 前缀缓存击穿与缺失 | `dream.rs:1367-1404`、`llm.rs` | `fold_history` 原地修改旧消息导致 KV Cache 全段失效；Anthropic 协议缺 `cache_control` |
| 4 | 删 V1 会饿死 `MEMORY.md` 晋升 | `dream.rs:3028`、`usage.rs:530` | 准入要求 `verified && trust>=0.75` 或 `promotable(endorsed>=1)`，新观察默认 `unverified` |
| 5 | 触发门禁与中途熔断漏洞 | `dream.rs:311-330, 3551` | `\|\| notes > 0` 使 `min_changes` 形同虚设；`checkpoint()` 中途不检时间窗/活跃度/费用；`cost()` 未拆缓存价 |
| 6 | 冲突去重、Scope 与通用指纹缺口 | `dream.rs:848, 1022`、`anchor.rs` | `raise_conflict` 无去重且拒绝后不进账本；未接 `connector::Scope`；V0 无通用文件指纹变更检测 |

### 1.2 四条不可动摇的设计铁律

1. **离线不背调代码，过期走三层闭环**：离线 Dreaming 绝不逐条读源码/外部源做背调；过期判定依靠「**零成本规则与工作区文件指纹** + **增量新旧事实冲突消解** + **读时按需核验（JIT）**」。
2. **规则能做完的不进 LLM，进 LLM 的不用多轮 Tool Loop**：输入在本地已确定的归纳、消解、Wiki 补丁、常驻层重写一律改为**单次结构化 JSON 输出（Single-shot Batch）**，把 Token 复杂度从 `O(K²)` 压回 `O(K)`。
3. **整理用便宜快模型**：离线整合属于归类、比对与摘要改写，不与主力推理模型抢预算；默认走轻量快模型（如 `flash` / `mini` 档），且关闭思维链（thinking）。
4. **真实活动量触发 + 中途时间窗/死循环护栏**：按真实增量门槛积极触发（默认间隔 ≥ 12h 且新增 ≥ 8 条或脏条目 ≥ 3 条），不设单次费用上限，运行中途强检时间窗、空闲态与请求次数安全丝（防异常死循环），跑完输出精确成本账单；单次整理目标 **1–3 分钟、0.05–0.30 元**。
5. **（安全兜底）不确定矛盾一律留给人裁决**：凡涉及人工记忆/原生只读记忆正面冲突、时间先后无法判别、或模型低置信度无法断定的矛盾，绝不擅自覆盖或标错，统一生成结构化 `memory_conflict` 裁决卡由人工一锤定音。

---

## 二、理论依据与业界标杆映射

本方案的每一项关键机制均对应经第三方复现的学术论文或 2025–2026 主流工程实践：

| 来源（论文 / 产品） | 核心实证结论 | 本方案吸收的机制 |
|---|---|---|
| **LightMem**（Fang et al., ZJU/NUS, `arXiv:2510.18866`, ICLR 2026） | 感官过滤 → 主题汇聚 → 离线睡眠批更新；在 LongMemEval / LoCoMo 上 QA 提升 7.7%–10.9%，**总 Token 降最高 38×（在线 117×），API 调用降 30×（在线 159×）** | 取消非探索阶段多轮循环，改用规则预筛 + 离线单次批量结构化更新 |
| **SimpleMem**（Liu et al., UNC/UCB, `arXiv:2601.02553`, ICML 2026） | CLS 互补学习理论 + 语义无损压缩 + 异步递归整合；LoCoMo F1 提升 ~26.4%，推理期 Token 降 **~30×** | 事实 → 观察 → Wiki/常驻层分层抽象；ACT-R 渐冷事实趁冷前递归整合进观察 |
| **Sleep-time Compute**（Lin et al., Letta & UC Berkeley, `arXiv:2504.13171`） | 离线预计算使测试期算力降 **~5×**、多查询均摊成本降 **~2.5×**；官方实践强调后台整理应使用便宜模型 | 整理只服务高频/稳定知识面（观察、问题页、`MEMORY.md`），默认轻量快模型 |
| **Hindsight**（Latimer et al., Vectorize, `arXiv:2512.12818`） | 四层记忆网络 + Observations 证据计数与演变式改写；LongMemEval 达 **91.4%**，前置轻量分诊挡掉 ~40% 整合调用 | 保留并强化四层架构、观察证据数 `proof_count`、规则分诊挡掉无变化项 |
| **Zep / Graphiti**（`arXiv:2501.13956`） | 双时态模型（`valid_time` / `transaction_time`）+ 新事实对旧边置 `invalid_at`；LongMemEval 提升最高 **18.5%**、延迟降 **90%** | 过期靠**增量新旧事实比对**置 `valid_to` + `superseded_by`，历史保留可溯源 |
| **TrustMem**（Yang et al., Samsung AI, `arXiv:2606.25161`） | 外部记忆写/改/删存在遗漏、篡改、幻觉三大转移错误，需要转移级校验（coverage / preservation / faithfulness） | Rust 端强约束转移校验器 + 检索回放自检（`replay.rs`）+ 整批快照回滚 |
| **SleepGate**（Xie, `arXiv:2603.14517`） | 冲突感知时间标记 + 遗忘门 + 周期睡眠微循环，将旧记忆前摄干扰从 `O(n)` 压至 `O(log n)` | 冲突标 `superseded` 立即移出默认检索 + ACT-R 渐冷归档，消除检索噪音 |
| **Claude Code Auto Dream**（2026） | `Orient → Gather → Consolidate → Prune`；**不读源码**；双门槛触发（≥24h 且 ≥5 会话）；`MEMORY.md` ≤ 200 行 | 双门槛活动量触发；不读代码；常驻快照严控 200 行路由索引 |
| **OpenClaw Dreaming**（2026-04） | `Light → REM → Deep` 三阶段隔离写权限；**6 信号定量打分**达标才晋升 `MEMORY.md` | 用规则定量打分 + 观察证据数决定 `MEMORY.md` 晋升，彻底解耦 `verified` |
| **Anthropic Managed Agents Dreams**（2026-04） | 读旧库 + 批量会话快照，异步产出新状态，原输入只读不可变 | 只读对待外部原生记忆；所有写操作先落 `dream_*_backup` 快照，支持原子回滚 |

---

## 三、总体架构与核心流程图

### 3.1 端到端 Dreaming V2 总流程图

```mermaid
flowchart TD
    Trigger["调度器轮询 (每 2 分钟)"] --> Gate{"双门槛门禁检查\n1. 已启用 & 接电源 & 空闲 & 在时间窗\n2. 距上次成功 >= 12h\n3. 新增/变动 >= 8 或 pending/stale >= 3\n(移除 daily_note 恒真漏洞)"}
    Gate -- 未满足 --> Sleep["继续等待"]
    Gate -- 满足 / 手动触发 --> Baseline["记录检索回放基线\n(replay::baseline, 零 Token)"]

    Baseline --> S1["Stage 1: Pulse 零 Token 规则层\n1. Scope 过滤白名单/排除目录\n2. 全行业工作区文件指纹 V0 扫描 -> 仅标 stale\n3. 到期退役 (valid_until) + 相对日期绝对化\n4. ACT-R 遗忘分档 + 冷却事实入池\n5. 规则分诊: 同义去重 / 直接挂观察证据\n6. 冲突预筛: 同实体新旧差异 / 纠正词会话"]

    S1 --> DirtyCheck{"脏任务包为空?"}
    DirtyCheck -- 是 --> SkipLLM["零模型调用结束\n直接进入收尾与清理"]
    DirtyCheck -- 否 --> Guard1{"Checkpoint 硬护栏\n时间窗 / 键鼠空闲 / 防死循环次数"}

    Guard1 -- 超限/离窗 --> Pause["安全保存断点并暂停\n下次窗口内续跑"]
    Guard1 -- 通过 --> S2["Stage 2: Consolidate 单次 Batch JSON\n(便宜快模型, 关闭 thinking, 无 agent_loop)\n每 15-25 项打包 -> 1 次请求输出 actions[]\n- observe_create / observe_refine\n- contradict_supersede (明确新推翻旧)\n- retire / set_valid_until\n- raise_conflict (无法确定 -> 人工裁决)"]

    S2 --> RustCheck["Rust 强校验与事务落库\n- 保护 human / agent_native 只读\n- 校验 <=25% 改动配额与否决账本\n- 冲突按规范化 pair_key 去重\n- 写 dream_memory_backup 快照"]

    RustCheck --> Guard2{"Checkpoint 硬护栏"}
    Guard2 -- 超限/离窗 --> Pause
    Guard2 -- 通过 --> S3["Stage 3: Synthesize 增量综合\n1. Wiki: 仅对 change_set 非空页, 单页单次 JSON Patch\n2. Promote: 定量打分算 Top-K 签名\n   签名未变 -> 跳过; 有变 -> 1 次重写 MEMORY.md\n3. 契约提议: 攒满 >=3 条新 feedback 或 >=7 天才跑 1 次"]

    S3 --> Replay["检索回放终检 (replay::finish)\n对比整理前后 Top-5 命中率"]
    Replay --> Worse{"命中率下降 >=10%\n或丢失 >=3 题?"}
    Worse -- 是 --> Warn["标红告警 + 提示一键整批回滚"]
    Worse -- 否 --> Done["标记 completed + 写精确费用账单\n触发 hygiene 与主动层收尾"]

    SkipLLM --> Done
    Warn --> Done

    Done -. 留存待决冲突 .-> Human["人工裁决队列 (Proposals 页)\n四选一: 以A为准 / 以B为准 / 两者并存 / 均过时"]
    Done -. stale 标记 .-> JIT["Stage 4: 在线 JIT 读时核验\nAgent 召回 stale 记忆时顺手核对\n调用 memory_annotate 闭环反馈"]
    Human -. 裁决结果反哺 .-> S1
    JIT -. 标注结果反哺 .-> S1
```

### 3.2 矛盾识别与「自动消解 vs 人工裁决」决策流程图

```mermaid
flowchart TD
    Pair["冲突候选对 (Old, New)\n来源: 同实体数值/路径/否定差异\n或同观察下新事实与旧结论相左"] --> Dedupe{"检查 conflict_key = sort(idA, idB)\n是否已有 pending 或已判「并存/忽略」?"}
    Dedupe -- 已有且双方未修改 --> Skip["跳过, 绝不重复打扰"]
    Dedupe -- 新冲突或内容已变 --> OwnerCheck{"是否涉及人工记忆\n(owner = human)?"}

    OwnerCheck -- 是 --> ForceHuman["强制升级人工裁决\n绝不自动推翻人工记忆"]
    OwnerCheck -- 否 --> NativeCheck{"落选候选是否为原生只读\n(owner = agent_native)?"}

    NativeCheck -- 是, 且旧结论证据明确 --> MarkNative["原生文件只读不改\n两种安全路径:\n- 置信度高(>=0.85): 仅本地标 stale 指向新记忆\n- 拿不准(<0.85): 升级人工裁决"]
    NativeCheck -- 否, 均为 mnemo 记忆 --> ModelJudge["Stage 2 Batch 模型结构化判别\n输出: verdict + confidence + conflict_point"]

    ModelJudge --> Branch{"判别结果与置信度"}
    Branch -- "verdict = supersede\n且 confidence >= 0.85\n且 New 日期明确更新\n且有明确演变/推翻依据" --> AutoResolve["自动消解 (可整批回滚)\n1. Old 置 status=superseded, valid_to=now\n2. 写入或更新 Observation 正文演变链\n3. Old 仍保留为 history 立场依据可溯源"]

    Branch -- "verdict = coexist\n且 confidence >= 0.85\n(明显属于不同子场景/环境)" --> AutoCoexist["各自保留或合并进观察\n写明各自适用条件"]

    Branch -- "verdict = uncertain\n或 confidence < 0.85\n或同日/无明确先后\n或涉及核心架构/偏好边界" --> ForceHuman

    ForceHuman --> Card["生成 memory_conflict 裁决卡\n展示: 冲突焦点 / 双方日期与来源\n引用证据摘录 / 推荐选项(若有)"]

    Card --> Decision{"用户人工裁决"}
    Decision -- "选 A 有效 (或选 B 有效)" --> PickOne["当选者: verify_status=verified,\nlast_confirmed_at=now, review=confirmed\n落选者: mnemo 标 superseded;\nagent_native 本地标 fact_mismatch\n关联观察标 observation_pending"]
    Decision -- "两者都有效 (不同场景)" --> KeepBoth["双方标 last_confirmed_at=now\n写入 conflict_dismissed(pair_key, content_hashes)\n今后内容不变永不复提"]
    Decision -- "两者都已过时" --> DropBoth["双方软归档或标 fact_mismatch\n关联 Wiki 页下次刷新移除对应论断"]
```

### 3.3 记忆生命周期与过期核验状态机

```mermaid
stateDiagram-v2
    [*] --> Active_Unverified: 写入 / 每小时提取 / 导入（记录初始文件指纹）

    Active_Unverified --> Active_Stale: Pulse V0 检出文件缺失、行号越界或指纹变化
    Active_Verified --> Active_Stale: Pulse V0 检出引用文件指纹变化（仅降排序权重 -0.1）

    Active_Stale --> Active_Unverified: V0 锚点恢复（文件回归）
    Active_Stale --> Active_Verified: 在线 JIT 核实 accurate / 人工确认 / 冲突裁决当选
    Active_Unverified --> Active_Verified: 在线 JIT 核实 accurate / 人工确认 / 外部 AI 体检通过

    Active_Stale --> Fact_Mismatch: 在线 JIT 核实不符 / 人工判错 / 外部 AI 实证不符
    Active_Unverified --> Fact_Mismatch: 人工判错 / 冲突裁决落选（agent_native）

    Active_Unverified --> Superseded: Consolidate 高置信度新推翻旧 / 规则去重 / 人工裁决落选
    Active_Verified --> Superseded: Consolidate 明确新版本替代 / 人工裁决落选

    Active_Unverified --> Archived_Cold: ACT-R 连续 2 次判冷 / valid_until 到期
    Archived_Cold --> Active_Unverified: memory_get 取用或采用（自动恢复）

    Active_Unverified --> Observation_Evidence: 挂入观察（support / weaken）
    Superseded --> Observation_Evidence: 保留为历史依据（stance = history）
```

### 3.4 在线 JIT 读时核验与外部 AI 批包体检时序图

```mermaid
sequenceDiagram
    participant User as 用户 / 宿主 Agent
    participant MCP as mnemo-mcp (检索与标注)
    participant DB as Mnemo SQLite + Vault
    participant ExtAI as 外部 AI (可选深度体检)

    Note over User,DB: 路径 A：日常在线 JIT 读时核验（零额外 API 费）
    User->>MCP: memory_search(queries)
    MCP->>DB: 检索命中记忆 m_abc (verify_status=stale)
    DB-->>MCP: 返回摘要 + 核验提示("引用文件 config.yaml 于 12-11 修改")
    MCP-->>User: 返回结果 + jit_hint("采用前顺手核对并调用 memory_annotate")
    User->>User: 利用手头已打开的工作区顺手核对事实
    alt 仍成立
        User->>MCP: memory_annotate(m_abc, accurate, note="核对最新文件仍一致")
        MCP->>DB: verify_status=verified, 刷新当前文件指纹快照
    else 已过时或错误
        User->>MCP: memory_annotate(m_abc, outdated/inaccurate) + memory_write(新结论)
        MCP->>DB: 旧记忆降权/取代, 新记忆入库并触发下次增量整理
    end

    Note over User,ExtAI: 路径 B：手动触发外部 AI 深度代码体检（批包模式）
    User->>DB: 点击「邀请其他 AI 体检」(选择空间/仅 stale)
    ExtAI->>MCP: dream_batch_pull(dream_id)
    MCP-->>ExtAI: 一次下发整批待体检数据包 (最多 20-30 条 + 锚点提示)
    ExtAI->>ExtAI: 用自身本地 Read/Grep/Git 工具并行核验全批
    ExtAI->>MCP: dream_batch_submit(dream_id, actions[])
    MCP->>DB: Rust 校验 -> 写快照 -> 批量落库 -> 返回下一批或 done
```

---

## 四、各模块详细设计

### 4.1 调度门禁、中途熔断与精确成本核算

#### 1) 真实活动量双门槛（彻底修复 `|| notes > 0` 漏洞）
删除 `dream.rs:3551` 中 `|| notes > 0`（每小时整理天天改 `daily_note`，导致门槛形同虚设）。自动调度必须**同时满足**以下 6 道门禁：

| 门禁 | 条件 | 默认值 | 说明 |
|---|---|---|---|
| `enabled` | `dream.enabled == true` | `false` | 自动开关 |
| `window` | 当前时间在允许窗口与星期内 | `01:00 - 07:00` | 避开 DeepSeek 工作日高峰（09–12 / 14–18） |
| `idle_quiet` | 键鼠空闲 ≥ N 分钟 **且** 会话目录静默 ≥ M 分钟 | `20 min` / `15 min` | 不打扰正常使用 |
| `power` | 接电源（可关） | `ac_only = true` | 保护笔记本续航 |
| `cooldown` | 距上次 `completed` 自动运行 ≥ H 小时 | `12 h` | 积极响应，同时防短时间内重复触发 |
| `activity` | 上次成功以来**满足任一**：① 新增/内容改动的有效记忆 ≥ `min_changes`；② `observation_pending` + 新标 `stale` ≥ `min_dirty` | `8 条` / `3 条` | 积极消化新记忆与指纹变更，不因每日笔记空转 |

> **说明**：Stage 1 的零 Token `Pulse`（文件指纹扫描、到期退役、ACT-R 日检）极便宜且耗时仅百毫秒级，可跟随现有 `hygiene` 每日 04:00 独立跑一次（不调模型、不消耗配额）；只有进入 Stage 2/3 调用模型时才要求跨过全部 6 道门禁。

#### 2) 中途 `checkpoint()` 硬护栏（防拖进高峰、防打扰、防死循环；不设费用上限）
沿用既有决定（`m_80c4de3cd2`）：**不设单次运行费用或 Token 上限**，跑完给出精确分时段人民币汇总即可。将原 `checkpoint()` 升级为在**每一次模型请求前**执行三重检查：
1. **暂停 / 取消信号**（保留现有逻辑）。
2. **时间窗与空闲重检（仅自动运行 `idle_schedule`）**：若已离开 `window_start..window_end` 或进入用户配置的「高峰避让时段」，或键鼠空闲回落到 `< 2 分钟`（用户回来干活了），立即返回 `Stop::WindowClosed`，保存已完成批次与断点、标记 `paused`，待下次空闲窗口自动续跑。
3. **防死循环请求次数安全丝**：`max_calls: u32`（默认 `60` 次单次 Batch 请求，0 = 不限；正常一次整理仅 5–12 次，仅用于兜底异常死循环）。

#### 3) 精确分时段含缓存计费
修复 `dream.rs:306` 的 `cost()`：
- 拆分三项计量：`cache_miss_in = tokens_in.saturating_sub(tokens_cache)`、`cache_read = tokens_cache`、`tokens_out`。
- 费用公式：`cost = (cache_miss_in * price_in + cache_read * price_cache_read + tokens_out * price_out) / 1_000_000.0`。
- 若模型配置了 `peak_multiplier`（如 DeepSeek 高峰 2.0×）与高峰时段，按实际调用时间戳分段累加，彻底消除界面费用与官方账单差一个数量级的问题。

#### 4) 补齐 `connector::Scope` 边界
Stage 1 扫描记忆与文件指纹、Stage 2 整理、Stage 3 刷新 Wiki 与 `MEMORY.md` 均统一调用 `connector::dir_allowed_with`：排除目录及白名单外的空间和项目目录不参与自动整理、不读其磁盘文件。

---

### 4.2 Stage 1 · Pulse（零 Token 全行业规则层）

目标：**把 70%–85% 机械性工作在毫秒级、零 Token 内干完，并精确圈出需要语义判断的最小“脏集合”**。

#### 1) 全行业通用 V0：工作区文件存在性 + 文件指纹（mtime / size / 轻量哈希）
遵循「面向全行业，不绑死代码与 Git」原则，升级 [anchor.rs](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/anchor.rs)：
- **通用文件锚点（全行业生效）**：凡记忆正文/标题中引用了空间关联目录下的任何文件（`.md`、`.txt`、`.docx`、`.xlsx`、`.pdf`、`.csv`、`.yaml`、`.json`、`.sql`、源码等），在首次写入/核验时，向 `anchors_json` 写入该文件的指纹快照：
  `{ "path": "docs/报价方案.md", "mtime": 1796800000, "size": 14820, "sha16": "a3f9..." }`（>2MB 二进制文件只记 `mtime + size`，避免读盘开销）。
- **变更检测规则**：
  - 文件消失 / `文件:行号` 超出行数 / `docs/…` 章节标题消失 / `daily/日期.md` 缺失 → 标 `verify_status = 'stale'`，note 写明具体缺失项。
  - 文件仍在，但指纹 `(mtime, size)` 变化（且文本文件 `sha16` 变化）→ **标 `verify_status = 'stale'`**，note 写明：`引用的 <path> 在 YYYY-MM-DD 后已有改动，采用前请核对`（只降检索排序 `effective_trust - 0.1`，不改原 `trust`，不标 `fact_mismatch`，不对 `human` / `user` / `feedback` 自动降级）。
- **代码/Git 仅作可选增强**：仅当空间目录存在 `.git` 时补充 `git log -M --name-status` 的改名追踪（把 `旧路径 → 新路径` 写进 note）；符号 `rg` 仅作可选低权重 hint，不再作为进入模型核验的门槛。

#### 2) 零成本规则整理与分诊
沿用并整合现有零 Token 规则：
- **时效退役**：`valid_until < today` 直接软归档 `expired`（保留保底/人工保护）。
- **相对日期绝对化**：正则将「昨天 / 上周三 / 下周一」按 `occurred_on` 转为 `YYYY-MM-DD（原词）`。
- **ACT-R 遗忘与冷却入池**：调用 `forget::activation`；进入 `Cooling`（渐冷）档且尚未并入任何观察的活跃事实，按每空间上限（默认 30 条）纳入本次 Consolidate 候选，趁冷下去前收拢进观察，替代原每 7 天硬拉 400 条的全量轮转。
- **规则分诊（[observe.rs:364](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/observe.rs#L364)）**：
  - 同义重复（相似度 ≥ `DEDUP_SAME` 且 `same_conclusion`）→ 直接 `supersede` 合并（不调模型）；
  - 与现有观察某条支持依据同结论 → 直接 `add_evidence` 挂上（带回声检测 `is_echo_for`，不调模型）；
  - 无候选观察、无相似同伴、无冲突信号 → `Skip`（不调模型）；
  - 其余进入 Stage 2 的「脏任务包」。

#### 3) 冲突预筛（零 Token 圈出疑似矛盾对）
以下三类高信号配对打包送进 Stage 2（按空间隔离）：
1. **新旧事实数值/路径/否定差异**：`observe::superseded_by_newer` 命中（同空间、同类型或共享 ≥2 实体、日期较晚且数字/路径/否定词不同）。
2. **观察待并入冲突**：新事实登记在 `observation_pending` 下，但未命中“直接同结论挂上”规则（可能是补充、削弱或推翻该观察）。
3. **跨来源/跨 Agent 同主题分歧**：不同 `owner`（如 `human` vs `mnemo` / `agent_native`）或不同 Agent 在相近主题（相似度 ≥ 0.55 或实体重合 ≥ 2）下出现断言差异。

---

### 4.3 Stage 2 · Consolidate（Single-shot Batch JSON 观察整合与矛盾消解）

#### 核心改造：用「单次批量结构化请求」彻底取代多轮 `agent_loop`
- **取消 `fact_check` 自动阶段**：不再给模型下发 `project_rg_search` / `project_read_snippet` / `project_git_log`。
- **单批单次调用**：每个空间将脏任务包按 **每批 15–25 项（估算输入 ≤ 12,000 Token）** 切分，调用 `llm::complete`（关闭 thinking，支持 JSON Mode / 严格 JSON 围栏），**1 轮请求**返回整批决策数组，不再循环回传对话历史。
- **输入压缩**：每项仅送 `id / owner / kind / occurred_on / trust / title / description / body(<=300字)` + 命中的候选观察/同伴/疑似冲突对摘要 + 本空间最近 90 天否决账本（上限 20 条）。

#### 输出 JSON 协议设计
模型只返回固定结构的 JSON（严禁闲聊废话）：

```json
{
  "summary": "合成 2 条观察，更新 3 条观察，自动取代 2 条过时事实，升级 1 处人工冲突",
  "actions": [
    {
      "op": "observe_create",
      "memory_ids": ["m_1111111111", "m_2222222222"],
      "title": "Dreaming 核验策略",
      "text": "当前结论：离线不读代码，改用文件指纹+读时核验。\n演变：2026-12-03 曾采用全量代码核验（m_1111111111）→ 2026-12-11 改为指纹加读时核验（m_2222222222）。"
    },
    {
      "op": "observe_refine",
      "obs_id": "m_3333333333",
      "change": "contradict",
      "add_ids": ["m_4444444444"],
      "overturned_ids": ["m_5555555555"],
      "confidence": 0.92,
      "text": "当前结论：...\n演变：..."
    },
    {
      "op": "contradict_supersede",
      "old_id": "m_6666666666",
      "new_id": "m_7777777777",
      "confidence": 0.91,
      "reason": "2026-12-11 新结论将默认端口从 7821 改为 7822，明确覆盖 2026-11-01 旧记录"
    },
    {
      "op": "raise_conflict",
      "memory_ids": ["m_8888888888", "m_9999999999"],
      "title": "重试策略上限存在分歧",
      "conflict_point": "m_8888888888 称重试上限 3 次，m_9999999999 称无限重试；两者同日记录且无明确覆盖说明",
      "recommended_id": null,
      "reason": "无法从文本与时间先后确定哪条有效，请人工确认"
    },
    {
      "op": "retire",
      "memory_id": "m_aaaaaaaaaa",
      "reason": "临时迁移脚本结论，内容已被观察 m_3333333333 覆盖"
    },
    {
      "op": "set_valid_until",
      "memory_id": "m_bbbbbbbbbb",
      "date": "2026-12-31",
      "reason": "明确标注为 12 月底发布前临时配置"
    }
  ]
}
```

#### Rust 端强校验与容错（借鉴 TrustMem 转移校验）
执行每个 `action` 前，Rust 端做 7 项硬校验（单条不合法只跳过该条并记录 `dream_step`，不拖垮整批）：
1. **ID 存在与空间隔离**：所有引用的 `memory_id` 必须存在于本次送入的任务包中且属于当前空间（防幻觉编造 ID）。
2. **只读红线**：`human` 记忆不可被自动 `supersede` / `retire` / `overturn`；任何试图推翻 `human` 的 `contradict_supersede` 或 `observe_refine(overturned_ids)` 由 Rust **自动降级改写为 `raise_conflict` 人工裁决卡**（不报错丢弃，而是安全转人）。
3. **置信度护栏**：凡 `contradict_supersede` 或 `observe_refine(change=contradict)` 的 `confidence < 0.85`，或者 `new.occurred_on <= old.occurred_on`（没有明确时间演进先后），Rust 端**自动降级为 `raise_conflict`** 交给人裁决！
4. **原生记忆只读**：`agent_native` 绝不改原文件；高置信度落选仅本地标 `stale` 并写明新记忆 ID，低置信度则升 `raise_conflict`。
5. **改动配额**：单空间单次改动不超过活跃库存的 25%（`CONSOLIDATE_MAX_SHARE`），保护条目（`is_protected`）不可退休。
6. **否决账本与冲突去重**：命中否决账本或已存在同 `pair_key` 冲突的动作直接拦截。
7. **JSON 解析失败兜底**：若整批 JSON 解析失败（如轻量模型输出截断），将批次对半拆开重试最多 1 次（沿用 [daily.rs](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/daily.rs) 已验证成功的折半策略）。

---

### 4.4 冲突升级与人工裁决闭环（核心新增设计）

当矛盾确定不了或程序无权擅自决定时，通过这套完整闭环让人工用最小点击成本（3 秒一票）完成裁决，并自动驱动下游更新。

#### 1) 三档裁决边界矩阵

| 矛盾场景 | 处理方式 | 理由 |
|---|---|---|
| 同 `mnemo` 来源，新事实日期明确晚于旧事实、同一主题数值/方案明确变更、`confidence >= 0.85` | **自动消解**（旧标 `superseded`，写进观察演变，可回滚） | 明确状态演化，无需打扰人 |
| 明显适用不同环境/场景（如“测试环境用 A，生产环境用 B”）、`confidence >= 0.85` | **自动并存**（在观察中写清各自条件） | 非真矛盾 |
| ① 任一方是 `owner = human`；② 双方同日或时间无法判断先后；③ `confidence < 0.85` 或 `verdict = uncertain`；④ 跨 Agent 原生记忆与智忆记忆正面矛盾且拿不准；⑤ 两条用户偏好/规范（`user`/`feedback`）互相打架 | **强制升级 `memory_conflict` 留给人工确认** | 宁可多问一次，绝不错误覆盖真实知识 |

#### 2) 去重与防骚扰机制（修复现有两处缺陷）
- **规范化冲突键**：对 `memory_ids` 升序排序后拼接作为 `target_path_or_id`（例如 `m_1111111111,m_2222222222`），并在生成前查 `dream_proposal`：
  - 若同一规范化键已有 `status = 'pending'` → **不重复创建**（若新运行补充了更好的 `conflict_point`，仅更新原因不新增卡片）。
  - 若同一规范化键已被用户裁过「两者都有效（非冲突）」或「拒绝忽略」，在 `dream_proposal.diff_or_options_json` 中记下当时双方的 `content_hash` 快照；只要双方内容哈希都没变，**以后 Dreaming 永久静默，不再反复弹窗**。

#### 3) 人工裁决卡片与 4 种裁决动作
复用并微调现有 [Proposals.tsx](file:///Users/liz/my-project/mnemo/app/src/components/dream/Proposals.tsx) 的 `memory_conflict` 卡片，展示：
- 冲突一句话焦点（`conflict_point`）+ 双方记忆卡片（标题、正文摘录、发生日期 `occurred_on`、来源标签、可点击跳原文）。
- **四个单选裁决动作**（原仅支持选 A / 选 B，新增后两项）：
  1. **以「记忆 A」为准**（`action: "keep", id: A`）：A 置 `verify_status = verified` + `last_confirmed_at = now` + `review = confirmed`；B 若为 `mnemo` 置 `superseded_by = A` + `valid_to = now`，若为 `agent_native` 仅在本地置 `verify_status = fact_mismatch` 并附注「人工裁决以 A 为准」。
  2. **以「记忆 B」为准**（对称逻辑）。
  3. **两者都有效（场景不同，不冲突）**（`action: "coexist"`）：双方均更新 `last_confirmed_at = now`；记录双方 `content_hash` 进免扰记录，后续不再对此对弹冲突。
  4. **两者都已过时/无效**（`action: "retire_all"`）：`mnemo` 记忆软归档 `archived_at = now, archive_reason = "human_conflict_retire"`，`agent_native` 本地标 `fact_mismatch`。
- **下游自动级联**：只要发生裁决（选 A / 选 B / 均过时），自动执行：
  - 若落选记忆属于某个观察，将其 `observation_evidence` 立场追加一行 `history`，并对该观察登记 `observation_pending`；
  - 关联 Wiki 页因引用记忆版本更新，会在下次 Synthesize 自动进入 `change_set` 删掉旧论断，无需人工去翻 Wiki。

---

### 4.5 Stage 3 · Synthesize（增量 Wiki 补丁 + 定量打分晋升 `MEMORY.md`）

#### 1) Wiki 问题页：单页单次 JSON Patch（取消 80 轮循环）
- **精准触发**：沿用 `wiki::change_set`，仅处理「引用记忆发生变化（被取代/标错/人工裁决/新标 `stale`）」或「新合成了相关观察」的页面；无变化页面零调用。
- **单页单次请求**：不再把 4 页塞进 `WIKI_ROUNDS = 80` 的多轮循环，而是**每页 1 次 `llm::complete`（便宜模型）**，输入「当前页全文 + 小节列表 + 本页变化集」，输出 JSON 补丁：
  ```json
  {
    "edits": [{ "heading": "检索排序", "text": "更新后的节正文 [来源: m_xxx]", "sources": ["m_xxx"], "reason": "..." }],
    "adds": [{ "heading": "新增小节", "text": "...", "sources": ["m_yyy"] }],
    "removes": [{ "claim": "页面中被推翻的原句", "reason": "m_zzz 已被人工裁决废止" }],
    "question": null
  }
  ```
- **Rust 端安全合入**：继续复用 `wiki::edit_section` / `add_section` / `remove_claim`——Dreaming 块内直接落盘加备份，碰到人工写的小节自动转 `wiki_edit` 待确认提议。新建问题页门槛不变（同主题未覆盖的活跃观察 ≥ 3 条才建）。

#### 2) `MEMORY.md` 晋升重构：定量打分门禁 + 签名去重（修复删 V1 饿死 Bug）
借鉴 OpenClaw 6 信号打分与 Hindsight 观察证据数，将 [dream.rs:3028](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/dream.rs#L3028) 的准入逻辑改为**零 Token 定量晋升评分**（彻底解耦 `verify_status == "verified"`）：

候选过滤前提：`status == 'active' && archived_at.is_none() && verify_status != 'fact_mismatch' && verify_status != 'stale'` 且 ACT-R 处于 `Active` 档。满足以下**任一通道**即进入候选池，并按综合分排序取 Top-40：

| 晋升通道 | 零 Token 准入条件 | 解决什么问题 |
|---|---|---|
| **A. 观察直通** | `layer == 'observation'` 且独立证据数 `proof_count >= 2` | 刚由多条事实收敛出的稳定观察可直接进常驻层，不再被 `unverified` 卡死 |
| **B. 人工/高可信直通** | `owner == 'human'` 或 `review == 'confirmed'` 或 `verify_status == 'verified' && trust >= 0.75` | 保留人工确认与 JIT 核实记忆的高优先级 |
| **C. 使用热度晋升** | 定量综合分 `Score >= 0.65`（参考 OpenClaw：`0.30*trust + 0.25*norm(used+2*adopted) + 0.20*norm(distinct_queries) + 0.15*norm(recall_days) + 0.10*recency`，且 `recall_count >= 2`） | 不再死卡 `endorsed >= 1`，被多天多问法反复用到的实用记忆也能自然浮出 |

- **候选集签名去重（极省 Token）**：按空间计算 Top-40 候选的 `(memory_id, updated_at)` 哈希签名，存入 `memory_meta("promote_sig:{space}")`。**如果签名与上次一致，且现有 `MEMORY.md` 里无引用失效，直接跳过，0 次模型调用！**
- **单次请求重写**：签名有变时，按空间独立发起 **1 次** `llm::complete`（严控 ≤ 200 行路由快照，每条带 `[来源: m_xxx]`），Rust 校验 `allowed_sources` 后写盘并快照。
- **契约进化提议（`USER / SOUL / AGENTS.md`）低频节流**：与 `MEMORY.md` 解耦，改为单独条件触发——**距上次契约审查 ≥ 7 天，且新增未审查 `feedback / user` 记忆 ≥ 3 条**时，才发起 1 次独立请求生成 Diff 提议（平时绝不把 1 万字契约全文天天送给模型）。

---

### 4.6 Stage 4 · JIT 读时核验 & 外部 AI 批包体检

#### 1) 在线 JIT 读时核验（替代夜间 V1 代码背调）
充分利用现有 [recall.rs:722-736](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/recall.rs#L722-L736) 的 `stale_reason`：
- 当某条记忆被 Stage 1 文件指纹标为 `stale`，在 `memory_search` 返回结果中带出明确动作引导：
  `stale_hint: "引用的 <path> 在 YYYY-MM-DD 有修改；若本轮任务用到此记忆，请顺手核对后调用 memory_annotate(accurate 或 outdated)"`。
- `memory_annotate` 收到 `accurate` 时：将 `verify_status` 置为 `verified`、`last_confirmed_at = now`，并**同步刷新该记忆 `anchors_json` 里的最新文件指纹**（下次 V0 不再重复标 `stale`）。
- 收到 `inaccurate` / `outdated` 时：记录 `verify_note` 并降权/归档；若是人工记忆冲突则自动生成 `memory_conflict` 待人确认。

#### 2) 外部 AI 深度体检改造（保留入口，效率提升 10×）
当用户确实想对某个代码库做一次全量/针对 `stale` 记忆的深度代码背调时，点击 Dreaming 页「邀请外部 AI 体检」：
- 将 [dream_external.rs](file:///Users/liz/my-project/mnemo/app/src-tauri/src/memory/dream_external.rs) 扩展为支持**批包模式**（兼容旧 `dream_next`/`dream_act`）：
  - 1 次拉取某空间 20 条待体检记忆 + 对应锚点文件提示；
  - 外部 AI（Claude Code / Codex / Antigravity）用自身内置高速 `Read`/`Grep`/`Git` 并行查完，**1 次提交整批结论数组**（`mark_verified` / `mark_fact_mismatch` / `raise_conflict`）；
  - Rust 侧照常走快照、回滚与回放，不耗用户自配 API 额度。

---

### 4.7 自测、审计与整批回滚（保留既有护城河）

- **检索回放守门（`replay.rs`）**：Dreaming 开始前跑 `baseline`，结束后跑 `finish`。命中率下降 ≥ 10% 或丢失 ≥ 3 题立即标红提示回滚（曾靠此机制及时拦下 `m_9d04425c83` 的检索退化）。
- **整批快照回滚**：Stage 1/2/3 对记忆、观察依据、Wiki、常驻文件的每一次改动仍全部写入 `dream_memory_backup` / `dream_file_backup` / `observation_evidence.dream_id` / `wiki_page_version.by`，支持一键原子回滚；已产生的人工 `memory_conflict` 未处理项随回滚作废，已由人工裁决过的不受回滚冲刷。
- **Anthropic 缓存补强**：在 `llm.rs` 补齐 `cache_control: {"type": "ephemeral"}`（对 system prompt 和静态上下文块打断点），并对任何剩余多轮对话（如对话助手）禁止原地修改已发历史消息，避免破坏 KV Prefix Cache。

---

## 五、数据模型与代码改动清单（最小增量，向后兼容）

不需要破坏性建表，也不动 `INDEX_VERSION`，仅需以下轻量扩展：

| 文件 / 表 | 改动内容 | 兼容性 |
|---|---|---|
| `settings.rs` (`DreamSettings`) | 新增 `min_interval_hours: u32`（默认 12）、`min_dirty: u32`（默认 3）、`max_calls: u32`（默认 60，仅防死循环）、`peak_avoid_windows`（可选）；`min_changes` 默认调为 8；默认关闭自动 V1 模型代码核验 `auto_code_verify: false`；**不增设费用上限** | `#[serde(default)]` 全兼容旧配置 |
| `memory_item.anchors_json` | 在既有 JSON 结构中为文件锚点补充 `mtime / size / sha16` 字段 | 纯 JSON 扩展，无 DDL 变更 |
| `dream_proposal` | 复用现有表：`memory_conflict` 规范化 `target_path_or_id = sort(ids)` 用于去重；`diff_or_options_json` 补 `conflictPoint`、`contentHashes` 和 4 个裁决 `options`（`keep` / `coexist` / `retire_all`） | 零 DDL 变更 |
| `memory_meta` | 新增 `promote_sig:{space}`（常驻层候选集签名）与 `profile_review_at`（契约审查水位） | 复用既有 KV 表 |
| `anchor.rs` | 增加通用工作区文件指纹采集与比对；接入 `connector::Scope`；`memory_annotate(accurate)` 时提供刷新指纹函数 | 无破坏性改动 |
| `dream.rs` | 修复 `gates()` 去 `\|\| notes > 0`；升级 `checkpoint()` 中途检查时间窗/空闲/防死循环次数；修复 `cost()` 拆分 `tokens_cache`；将 `consolidate`/`wiki_phase`/`promote` 切为 Single-shot Batch JSON + Rust 校验器；实现 3 通道定量晋升与冲突降级/去重/4 动作裁决 | 保留 `PHASES` 历史状态展示兼容 |
| `llm.rs` | 为 Anthropic 请求补 `cache_control` 断点；校验 `complete()` JSON 模式与截断检测 | 向下兼容所有 Provider |
| `Proposals.tsx` / `DreamPage.tsx` | 冲突卡片展示 `conflictPoint` 与「两者并存」「均已过时」选项；Dreaming 设置页展示真实双门槛与分时段精确账单（不设费用上限） | 不新增一级菜单 |

---

## 六、成本测算与第三方可复核验收标准

### 6.1 Token 与费用数量级对比（对标 2026-12-11 同体量 75 条增量）

| 指标 | 旧方案（V1 + 多轮 `agent_loop` + `v4-pro`） | 新方案 V2（Pulse + Batch JSON + 轻量快模型） | 变化 |
|---|---|---|---|
| 模型调用次数 | 500+ 轮（V1 占 356 轮） | **5 – 12 次**（Consolidate 2–4 + Wiki 2–6 + Promote 1–2） | **↓ ~98%** |
| 输入 Token | `10,213,188` | **60,000 – 150,000**（线性 `O(K)`，无历史重传） | **↓ ~98.5%** |
| 输出 Token | `260,715` | **10,000 – 25,000**（纯结构化 JSON） | **↓ ~90%** |
| 单次耗时 | 40 分钟～数小时 | **1 – 3 分钟** | **↓ ~95%** |
| 单次实付成本 | 18.9 元（空闲约 9.5 元） | **0.05 – 0.30 元**（月均约 **2 – 5 元**） | **↓ >97%** |

### 6.2 第三方可机检复核的 6 条验收红线

1. **回放命中率红线**：在同一真实库副本上分别跑旧/新方案后执行 `replay.rs`，新方案 Top-5 命中率不得低于旧方案，且丢失题数 `< 3`。
2. **成本与调用数红线**：对 75 条级增量运行完整 Dreaming V2，`dream_run` 实录 `tokens_in <= 200,000`、总调用次数 `<= 20`、按官方价核算成本 `<= 0.50 元`。
3. **中途时间窗与安全丝红线**：单测/模拟运行中人为将当前时钟移出 `window_end` 或达到 `max_calls`，验证在**下一次模型请求前**立即安全暂停，已落库批可续跑、可回滚。
4. **矛盾人工兜底红线**：构造 4 组冲突用例（`human` vs `mnemo`、同日无先后矛盾、低置信度 `<0.85`、重复再跑），验证前 3 组全部生成 `memory_conflict` 不自动覆盖，第 4 组不重复生成卡片；分别测试 4 种人工裁决后，验证 `coexist` 永久免扰、`keep` 触发落选 `superseded` 与观察 `pending`。
5. **非代码全行业验证红线**：构建无 `.git` 的纯文档空间（含 `.md`/`.yaml` 文件），原地修改文件内容后跑 Stage 1，验证零 Token 检出指纹变更标 `stale`；调用 `memory_search` 返回 `stale_hint`；调用 `memory_annotate(accurate)` 后指纹更新、再跑 Stage 1 不再标 `stale`。
6. **晋升不饿死红线**：全程关闭 V1 核验，合成一条 `proof_count >= 2` 的新观察并跑 Stage 3，验证其成功晋升至空间 `MEMORY.md`；再空跑一次 Stage 3，验证因 `promote_sig` 未变实现 **0 次模型调用**。

---

## 七、分期落地路线图

- **Phase 1 — 止血、安全护栏与人工裁决闭环（优先，风险最小）**
  - 默认停用自动 V1 模型读代码核验；补 `connector::Scope`；
  - 修复 `|| notes > 0` 门禁漏洞，落地 12h + 活动量（新增 ≥ 8 或脏条目 ≥ 3）双门槛；
  - `checkpoint()` 增加中途时间窗/空闲/防死循环次数检查（不设费用上限），修复 `cost()` 缓存与高峰分时段计价；
  - 改造 `promote` 3 通道定量晋升与 `promote_sig` 去重，防止 `MEMORY.md` 饿死；
  - 落地通用工作区文件指纹 V0 与 `memory_annotate` 指纹刷新；
  - 补齐 `memory_conflict` 规范化键去重、低置信度/人工记忆强制降级转人、`coexist` / `retire_all` 四动作裁决与下游级联。
- **Phase 2 — 执行范式升级（效率 10× 质变）**
  - 将 `consolidate`、`wiki_phase`、`promote` 从 `agent_loop` 全面重构为 **Single-shot Batch JSON + Rust 强校验器 + 折半重试**；
  - 契约提议（`USER/SOUL/AGENTS.md`）独立为 ≥7 天且 ≥3 条新 `feedback` 低频触发；
  - `llm.rs` 补齐 Anthropic `cache_control` 断点。
- **Phase 3 — 外部 AI 批包体检与可观测面板（已完成）**
  - 升级 `dream_external.rs` 支持批包模式（`mode = "batch_json"`，`dream_act` 通过 `result` 一次提交整批 JSON；代码核验保留 `mode = "tools"`）；
  - 前端 Dreaming 页展示零 Token 拦截率（含分阶段明细）、模型调用与批包次数、缓存命中率与待裁决冲突快捷引导入口（按用户要求不展示单次人民币账单）。
