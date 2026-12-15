# 第二轮审计清单核实（2026-12-04，只核实，未改代码）

核实范围：`app/src-tauri/src/`、`app/src/`，以当前代码为准。行号对应当前文件，后续改动后可能会偏移。
- `hook.rs` 已被另一个会话重写过（7 家 Agent、会话启动钩子、`store::session_primed`），P0-7 按重写后的代码核实。
- P2-4（⌘W）由另一个会话处理，不在本文范围内。
- 已定的决策：Dreaming 不查预算、没有上限，最后给出总结即可。

> 注：P0-1、P0-4、P1-5a、P1-7（加重）、P1-8c 是上一轮修复引出的回归，修的时候要一起回看上一轮的对应改动。

## 总表

| # | 问题 | 结论 | 依据 | 改法 | 回归风险 / 牵连 |
|---|---|---|---|---|---|
| P0-1 | 每日整理截断后不再拆批 | **存在**（上一轮引入） | `daily.rs:757-759` 的 `is_truncated` 只认「没有按 JSON」和「没有返回内容」。`llm.rs:599` 的 `complete` 在截断时报的是「…被截断了」，`daily.rs:716-721` 走不到 split | `is_truncated` 加上 `e.contains("被截断")`。更稳的做法是让 `complete` 返回带类型的错误，或者导出一个常量供两边共用 | `complete` 还有两个调用方：`profile.rs:840`（初始化）和 `report.rs:236`（报告）。它们只往上抛错误，不受影响。拆批会让 `daily_run` 多出几条 `split` 记录，界面上已经支持 |
| P0-2 | 「密码：abandon…」只检出 11 个助记词 | **存在** | `text.rs:342-361`：先按 `SECRET_RULES` 替换，密码规则的值在空格处停止（`text.rs:205`），只替换掉第一个词 abandon；之后 `mnemonic_spans` 只剩 11 个词，低于 `MNEMONIC_MIN=12`（`text.rs:214`） | 在 `secret_scan` 和 `redact` 里，先对**原文**跑 `mnemonic_spans` 并替换成 `[已隐藏:助记词]`，再跑 `SECRET_RULES` | 替换顺序变了，`blocked` 和 `replaced` 里条目的先后会变，现有测试只断言数量，不受影响。`redact` 也要同样调整，不然发给模型的文本和入库的文本不一致 |
| P0-3 | 先截断后扫描密钥 | **部分存在** | `store.rs:486-487`、`522-524`：先 `validate`（`store.rs:417-424`：title 120、desc 300、body 8000，desc 为空时取 body 首行 200 字），再 `guard_secrets`。私钥规则已允许没有 END（`text.rs:191`），只要 BEGIN 在保留部分里就能拦住。但 API Key、令牌、助记词正好跨在截断边界时，留下的前半段可能不够规则要求的长度或词数，原文的前半段会照样入库 | 把 `guard_secrets` 挪到截断之前，用 `cleaned` 再交给 `validate` 截断。`validate` 里的必填校验不受影响 | 两个行为变化：① 正文第 8000 字之后才出现的私钥或助记词，原来随截断一起丢掉、保存成功，改后会**拒绝保存**；② `hidden` 计数会包含被截掉部分的命中，弹窗提示的数字会变大。另外 `gate::insert` 自己调用了 `validate`（`gate.rs:125`），之后 `store::insert` 又会 validate 一次，两处要一起改 |
| P0-4 | 界面上显示原始 key `brain.dream.chat.stepsOmitted` | **存在**（上一轮引入） | `DreamPage.tsx:344` 中 `k = "brain.dream.chat"`，`:369` 用的是 `${k}.stepsOmitted`，而 i18n 里定义在 `brain.ts:421/1019` 的 `brain.dream.stepsOmitted` | 把 `:369` 写成完整的 `t("brain.dream.stepsOmitted", …)`，或者把文案移到 `dream.chat` 下面 | 只影响这一处文案。另外 `RunDetail`（`:512`）里查看历史运行的视图没有显示省略提示，可以顺手补上 |
| P0-5 | Dreaming 仍有费用熔断，配置后自动调度会反复启停 | **存在** | `dream.rs:286-289`：`checkpoint` 在 `cost_before + 本次 > cost_budget` 时返回 `Stop::Budget`。`:1716` 从 `settings.daily_cost_budget` 读取上限，`:1804` 在 Budget 时把状态改成 paused。`gates()`（`:1931-1952`）不检查费用；`last_success` 只认 completed，所以「变动数」门禁一直满足。`start_scheduler`（`:2146-2166`）每 120 秒新建一次运行，第一个 checkpoint 就暂停，每次都留下一条 paused 的 `dream_run` | 按决策：删除 `cost_budget` 字段、`checkpoint` 里的费用判断、`DreamPage.tsx:801` 的设置项、i18n 里的 `costBudget*` 以及 `brain.ts:229`。`settings.rs:232` 的字段保留 `#[serde(default)]` 并且只读不用（或标为 `skip_serializing`），这样旧配置文件能正常反序列化。结束总结里展示 Token 和估算费用（`cost_today_before` 和单价已经有了） | ① `max_steps` 的步数上限也会返回 `Stop::Budget`，要不要一起去掉需要拍板（决策说「没有上限」，但步数上限能防止死循环，建议保留）；② 测试 `resumable_statuses_and_cost_before`（`dream.rs:2327-2329`）断言了费用熔断，要改成只断言 `cost_before` 的累计；③ `settings.rs:360` 的清洗逻辑一起删掉 |
| P0-6a | 标题分词为空时，空集恒为子集 | **部分存在** | `gate.rs:62-66`；`token_set` 会过滤掉单字和停用词（`text.rs:144-146`、`:34-41`），标题全由单字或停用词组成时结果为空集，`is_subset` 恒为真。实际判为同一结论还需要 Jaccard ≥ `DEDUP_SAME` 且 `same_facts` 成立，触发面很窄 | 任一方为空集时返回 false，或者退回比较原始标题是否相等 | 极少数真重复的短标题不再算佐证，会新建条目，之后由 Dreaming 合并。风险低 |
| P0-6b | 「并非」被当成非否定；「级别」「是否」里的单字被误计为否定 | **存在** | `gate.rs:73` 的排除表里有「并非」，导致「Redis 并非必填」和「Redis 必填」的否定计数都为 0。`:75` 对「别」「否」逐字计数，「级别」「是否」也会被计入。当只有一方含这些词时，计数不等，`same_facts` 判为不同，否决账本漏拦（被否的结论能被重新写回） | 从排除表里移除「并非」，把「级别、是否、否则、别人、区别、类别、分别、特别」加进排除表。更好的做法是改成按词判断否定，而不是逐字计数 | 排除表变了会影响已有记忆的佐证判断，但只作用于之后的写入，不改历史数据。需要补测试：「并非」和「级别」各写正反例 |
| P0-6c | `space_id` 还没解析时 `refuted_scope_ok` 会误杀 | **部分存在** | `gate.rs:91-100`；`gate::insert` 在 `store::insert` 之前调用 `refuted_match`，而 `space_id` 要到 `store.rs:489` 才从 `project_dir` 解析出来，所以 gate 判断时 `item.space_id` 总是 None。走 `(Some(_), None)` 分支时，如果被否条目的 `project_dir` 为空（只挂了空间、没挂项目），`project_ok` 恒为真，就会挡住**其他项目**的写入。被否条目同时有 `project_dir` 时，按目录比较，不会误杀 | 在 `gate::insert` 和 `daily::merge_candidates` 里调用 `refuted_match` 之前，先用 `space::space_of_dir` 补上 `item.space_id` | `space_of_dir` 找不到空间时会**新建空间**（`space.rs:117-124`）。被否决、最后没写入的条目也会建出空间，所以 gate 里要改用 `space_of_existing`（只查不建），没查到就保持 None，走现有分支。store 里还会再解析一次，结果一致 |
| P0-6d | `refuted_match` 只取前 10 个候选 | **存在**（设计局限） | `gate.rs:108-113`：`similar_in(…, 10, true)` 包含所有状态，有效记忆排在前面时，被否的结论会被挤出前 10 | 单独查被否的集合，例如 `similar_in` 加一个只查 `status='rejected' OR verify_status='fact_mismatch'` 的过滤条件，再取前 10 | 多一次 FTS 查询，开销很小。需要确认 `similar_in` 的 SQL 能加这个过滤条件 |
| P0-7 | 只有引导头的空壳 `<mnemo-recall>` | **存在** | `hook.rs:320-346`：`hits` 不为空就先写引导头，第 1 条超过 `max_chars` 时 `injected=0`。`:281-292` 在 `extras` 为空时照样拼出 context，记为 `ok`，备注还写成「只注入了规则…」，与实际不符。记为 `ok` 后，`store::session_primed`（`store.rs:1015-1023`）会把这个会话当成已经注入过 | 让 `render_hits` 只在第一条放得下时才写引导头；`injected==0 && extras.is_empty()` 时记为 `empty`，备注「第一条超过注入上限」，返回 None | `injected==0` 但有 extras（规则、纠偏）时保持现状。已有测试 `truncated_hits_are_not_logged` 要确认不受影响。也可以考虑第一条超长时截断它的描述硬塞进去，但那属于行为扩展，这次不建议 |
| P1-1 | 崩溃后留下的 `running` 没有清理 | **存在** | 启动流程 `mod.rs:54-90` 里没有任何清理 `dream_run` 的逻辑。重启后 `status()` 中 `current()` 为 None，`last` 却是 running；`DreamPage.tsx:255-259` 仍显示转圈的「运行中」，`:526` 的 `canRollback` 不包含 running，所以不显示回滚按钮。续跑按钮上一轮已经支持 running | 在 `start_background` 里（`current()` 为空时）执行 `UPDATE dream_run SET status='failed', error='程序退出时中断', ended_at=COALESCE(ended_at, started_at) WHERE status='running'` | ① **devbridge 和桌面版同时运行、共用一个数据库时**，后启动的一方会把另一方正在跑的运行误标为 failed。需要加进程锁，或者在 `dream_run` 里记录 pid 和心跳，只清理心跳过期的；② 标为 failed 后可以续跑（`resumable` 已包含 failed），也可以回滚 |
| P1-2a | 同一次运行两次提议同一文件，回滚会复活自己的旧提议 | **存在** | `dream.rs:400-407`：恢复条件只有 `resolve_note = replaced_by:<本次>`，没有排除 `dream_id = 本次` | SQL 里加 `AND dream_id != ?2` | 只缩小恢复范围，风险低 |
| P1-2b | 新提议已被批准或拒绝，回滚时旧提议仍会被复活 | **存在** | 同上。`NOT EXISTS` 只检查有没有 pending 的提议；新提议已经 approved 或 rejected 时，旧提议照样恢复成 pending | 加一个条件：本次运行在同一 target 上没有 `status IN ('approved','rejected')` 的提议 | 批准过的提议已经改写了文件，旧提议本来就会因为 baseHash 不符而无法批准，不复活反而更干净。需要补测试 |
| P1-3a | `purge_dream_backups` 没有事务 | **存在**（影响小） | `hygiene.rs:221-225`：三条语句分开执行，中途崩溃会出现「备份已删、`backup_purged_at` 仍为空」，界面还会显示回滚按钮，但回滚什么都恢复不了 | 每个 id 的三条语句包进 `conn.unchecked_transaction()` | `run_at` 外层没有事务（已查），嵌套没有问题 |
| P1-3b | `RUNNING` 标志没有 Drop guard | **存在**（需要 panic 才会触发） | `hygiene.rs:272-276`：release 配置里没有 `panic = "abort"`（`Cargo.toml:49-53`），`run_at` 一旦 panic，`RUNNING` 永远为 true，之后手动清理（`api.rs:151`）一直报「正在进行」 | 用 RAII guard 在 Drop 时复位 | 无 |
| P1-4a | `parse_openai` 不处理没闭合的 `<think>` | **部分存在** | `llm.rs:466-474` 只在找到 `</think>` 时剥离。最常见的没闭合场景是输出被截断，而 `complete` 在截断时已经报错（`:599`），这段文本不会被用到。没截断却没闭合，属于模型异常 | 没闭合时把整段算作 reasoning，正文留空（和流式的 `finish`，`llm.rs:901` 保持一致） | 正文为空时，daily 会走「没有返回内容」分支，现在会拆批或报错，符合预期 |
| P1-4b | 对话助手在工具参数截断后仍然调用工具 | **存在** | `assistant.rs:577-597` 没有检查 `turn.truncated`，参数 JSON 截断后得到 `{"_raw": …}`（`llm.rs:910`）照样调用。助手的工具都是只读的，后果是一次白调用，模型收到「出错」后再重试 | 参照 `dream.rs:986` 的做法：`turn.truncated && !calls.is_empty()` 时不调用工具，追加一句「上一条被截断了，请写短一些再调用」，然后继续循环 | 截断提示 `TRUNCATED_NOTE` 已经拼进 `turn.text`（`llm.rs:1015`），要避免它和 `said` 重复出现 |
| P1-5a | `profileCards` 的 `pendingProposals` 包含 `memory_edit` | **部分存在**（上一轮引入，但前端没用到） | `profile.rs:495` 只排除了 `memory_conflict`。前端 `IdentityCards.tsx:74` 用 `profileCards`，但没读这个字段（全仓库只有 `App.tsx:576` 和 `DreamPage.tsx:64` 读 `pendingProposals`，读的都是 dream 的 status） | 改成 `target_kind NOT IN ('memory_conflict','memory_edit')`，或者删掉这个无人使用的字段 | 无 |
| P1-5b | `remembered()` 漏掉 `rest:%` | **存在** | `activity.rs:430` 只认 `IN ('cli','rest')`，REST 写入的 actor 实际是 `rest:<client>` | 加上 `OR v.actor LIKE 'rest:%'` | 「记下」区块会多出 REST 来源的条目，`who()` 已经能显示（`activity.rs:35-38`） |
| P1-5c | `trigger_label` 漏掉 `idle_schedule` | **存在**（只影响文案） | `activity.rs:48-57`，自动调度的 trigger 是 `idle_schedule`（`dream.rs:2158`），落入默认分支显示「自动」 | 加上 `"idle_schedule" \| "idle" => "空闲时自动"` | 无 |
| P1-5d | `explain` 的 `actor_label` 漏掉 `rest:*` | **存在**（只影响文案） | `explain.rs:66` 只有 `"rest"`，`rest:n8n` 会原样显示 | 加上 `strip_prefix("rest:")`，显示「HTTP API（client）」，与 `activity::who` 保持一致 | 无 |
| P1-6a | 中文密码正则误伤正常说明 | **存在** | `text.rs:205`：值只排除空白、引号和标点，「修改密码：先验证旧密码再更新」「数据库密码：从环境变量读取」都会被打码。人工保存时会因此多弹一次确认 | 中文关键词（密码、口令）后面的值要求以 ASCII 开头且不含汉字，例如 `[!-~&&[^…]][!-~]{3,}` | 真实密码含汉字的情况会漏检，这种情况极少，可以接受。需要补正反例测试；`redact` 共用同一套规则，发给模型的文本同步受影响 |
| P1-6b | 全大写、逐词首字母大写的助记词漏检 | **存在** | `text.rs:253-259`：首字母大写只能作为一串的开头，每遇到一个首字母大写的词都会先 flush；全大写的词不算英文单词 | 整串统一判断：按 lowercase 或 Title 或 UPPER 中任一种大小写一致地成串都算，混合大小写仍然按开头规则处理 | 12 个连续的 BIP39 词全部 Title Case 的英文句子很罕见，误报风险低。需要补测试 |
| P1-7 | 向量检索先截后滤，`limit: 2000` | **存在**（上一轮加重） | `recall.rs:138-140` 先 `take(100)`，过滤要等 RRF 之后。`:390` 中 `memory_vectors` 用 `status: all + archived: include + limit 2000`（上一轮为了能查到归档记忆放开了状态），大库里失效和归档的条目会挤掉较早的有效记忆 | `memory_vectors` 接收 `include_inactive/include_archived`，在 SQL 里先过滤再取 id，去掉 2000 的上限（只查 `memory_id` 和文本哈希所需的列）；`take(100)` 放在过滤之后 | 大库每次检索都要对全部向量做 cosine（现在 `by_hash` 本来就加载了全部向量，额外开销主要是 list 查询）。`embed_pending`（`:401`）同样有 2000 上限，要一起改，否则老条目永远补不上向量 |
| P1-8a | scan 和 consolidate 的 `LIMIT 400` | **部分存在** | scan（`dream.rs:1076`）：未核验的条目每轮核验掉 400 条后会轮到更早的，并不是永远进不来。`since` 取的是成功运行的 `ended_at`（`:1039`），核验后刷新的 `updated_at` 早于它，不会挤占窗口，这一点审计说法不成立。但某次运行期间变动超过 400 条时，第 401 条之后「已核验但有变动」的条目会被永久跳过。consolidate（`:1515`）：空间超过 400 条时，更早的条目永远进不了聚类，整合时改写又会刷新 `updated_at`，窗口总在同一批条目上循环。**这一部分存在** | scan 改成按 `updated_at` 升序分页，或者记录游标；consolidate 改成按 `consolidated_at`（新增列，或复用 meta）升序轮转取 400 条 | 动 SQL 和元数据。consolidate 改成轮转后每次处理的簇会变化，回放评估的基线也会跟着波动 |
| P1-8b | `wiki_phase` 只处理有变动的空间，也没有删重复页的工具 | **部分存在** | `dream.rs:1207-1212` 只遍历 `scan.by_space`。没有变动的空间里，人工改过、已经落后的页面不会被刷新。`wiki_tools`（`:938-945`）里没有删除或合并页面的工具 | 把「有 stale 页面的空间」也加进遍历；新增 `wiki_merge_pages` 或 `wiki_delete_page`，走提议流程，不直接删除 | 新增删除能力要走提议和备份，否则回滚不了，改动面较大，建议单独排期 |
| P1-8c | 人工修好 stale 页面后 `updated_at` 不更新 | **存在**（上一轮引入） | `wiki.rs:141-143`：分支 `human && sources 未变` 时沿用旧时间，人工改正文修好落后内容后仍显示 stale | 删掉这个分支，只保留「hash 没变时沿用旧时间」 | 人工只改了个错别字，也会把 stale 抹掉。可以接受：人工编辑本身就是一次确认 |
| P1-9 | 人工确认保留的密钥，之后被非人工的 save 打码 | **存在** | `store.rs:444-447` 只看 `owner` 和 `actor`。智忆自有的记忆被人工确认保留密钥后，Dreaming 核验（`dream.rs:756`，actor 为 `dream:`）一次 `save` 就会静默打码 | `memory_item` 新增 `secrets_allowed` 列（带迁移），人工确认时置 1，`guard_secrets` 看到就跳过 | 发给模型前另有 `redact`，不会因此泄露给模型。迁移要加进 `ensure_schema`；导出、导入、同步要带上这个字段 |
| P2-1 | 回放结果没渲染 `beforeTop`，`afterTop` 写死了顿号 | **存在** | `DreamPage.tsx:437`，用的是 `join("、")` | 前 5 名改成列表渲染，分隔符放进 i18n | 无 |
| P2-2a | `absorb` 合并口径不对 | **存在** | `usage.rs:317-323`：`distinct_queries` 直接相加（同一种问法在新旧条目上会重复计数，偏多），`recall_days` 取 max（偏少） | 按 `superseded_by` 链收集所有 id，对 `memory_usage_query` 和日期表做 `COUNT(DISTINCT …)` | 影响降权门槛（`RECALLED_UNUSED_MIN`）和常驻层门槛，数值会变，个别条目的排序随之变化 |
| P2-2b | `recent_distinct_queries` 没有沿取代链继承 | **存在** | `usage.rs:438-441` 只查本条 id；promote 用它判断高频偏好（`dream.rs:1588`） | 用同一个链收集逻辑 | 同上 |
| P2-3 | `propose_memory_edit` 没有否决兜底 | **存在** | `dream.rs:1404-1429` 没有调用 `rejected_same`（`:697`）。被拒的修改提议在下一次 consolidate 时可能原样再提一次 | 在生成提议前调用 `rejected_same(&ctx.conn, &id, &before, &after)`（它按 `target_path_or_id` 查找，这里的 target 是 memory_id，可以直接复用） | 无 |
| P2-5a | 英文 `replay.removed` 漏了 outdated | **存在** | `brain.ts:1059` | 补上 `/ outdated` | 无 |
| P2-5b | 只改了提议的运行没有回滚按钮 | **存在** | `DreamPage.tsx:526` 要求有记忆或文件变动 | 加上 `\|\| d.proposals.length > 0` | 后端 `rollback_with` 不要求有备份，可以执行（会作废 pending 提议、恢复被替换的提议），但要先修好 P1-2 |
| P2-5c | 流式回复恰好是 `<think>` 的严格前缀，以及没闭合的 `<think>` | **部分存在** | `llm.rs:811-831`：回复只有 `<th` 时 `on_text` 从未被调用，界面流式区域为空，但 `finish`（`:901`）返回的 `text="<th"` 正确，助手最终入库的内容没错。没闭合的 `<think>…` 在 `finish` 里正文置空，这部分内容也没有放进 `reasoning`，被丢掉了 | `finish` 时把没发出去的可见文字补调一次 `on_text`（需要把 `on_text` 传进来或返回尾段）；没闭合的 think 内容放进 `reasoning` | 要动 `finish` 的签名，调用方 `chat_stream` 跟着改 |
| P2-5d | `updated_files` 没有脱敏 | **部分存在** | `connect.rs:133` 直接用 `strs(&args["updated_files"])` 写进笔记。字段内容是文件路径，含密钥的概率很低 | 让它也走一遍 `text::redact` | 无 |
| P2-5e | `stats.updated` 在 save 之前就自增 | **存在** | `daily.rs:386`；`save` 出错时这个闭包的错误被吞掉，但计数已经加上了 | 自增挪到 save 成功之后 | 无 |
| P2-5f | rollback 和人工标「与事实不符」会刷新 `last_edited` | **存在** | `hygiene.rs:112-121` 只排除了 archive、unarchive、fact_mismatch。回滚的 op 是 `rollback`（`dream.rs:359/365`）；人工改核验状态走 `setVerify`，op 是 `verify`（`api.rs:164`），Dreaming 的 `mark_verified`（`dream.rs:756`）也是 `verify`，这几种都会重置 180 天未使用倒计时 | 排除列表加上 `rollback` 和 `verify` | 被反复核验、却从没被用过的条目会如期进入自动归档候选，这符合「久未使用」的本意。需要补测试 |

## 顺带发现（不在清单里）

- `dream.rs:1954-1958`：上一轮插入 `pending_count` 时，把 `status()` 的文档注释「/// 状态：当前运行、门禁、待确认提议数」挤到了 `pending_count` 上面。不影响功能，修的时候把注释挪回去。

## 修复建议顺序

1. P0-1、P0-4、P0-7、P1-2、P1-5b/c/d、P2-3、P2-5a/e/f：改动点小，风险低，可以一批改完。
2. P0-2、P0-3、P1-6：都在密钥检测上，放一起改，配齐正反例测试（P0-3 会让「8000 字之后才有私钥」的保存从成功变成拒绝，需要确认）。
3. P0-5：按决策删除费用熔断，`max_steps` 是否保留需要拍板。
4. P0-6、P2-2：去重口径相关，补测试后再改。
5. P1-1（需要先确认 devbridge 和桌面版会不会同时运行）、P1-7、P1-9（加列迁移）。
6. P1-8a/b：涉及调度策略和新增工具，建议单独排期。

## 修复结果（2026-12-04）

清单里的问题全部已修，`cargo test` 427 项通过，`pnpm build` 通过，沙箱 e2e 验证了 Wiki 删除提议、计划配置、密钥确认三条链路。

| # | 改法 | 补的测试 |
|---|---|---|
| P0-1 | `llm::TRUNCATED_ERR` 常量两边共用，`is_truncated` 认它 | `daily::truncated_reply_is_split` |
| P0-2 | `secret_scan` / `redact` 先在原文上找助记词 | `text::mnemonic_after_password_keyword_is_blocked` |
| P0-3 | `store::insert/save`、`gate::insert` 先查密钥再 validate（`insert_checked` 带上已隐藏数）。**行为变化**：8000 字之后才出现的私钥现在拒绝保存 | `store::secrets_guard_by_actor` 扩充 |
| P0-4 | 用完整 key `brain.dream.stepsOmitted`（历史运行的轨迹视图同样显示） | — |
| P0-5 | 删除费用熔断（`cost_budget`/`cost_before`/`cost_today_before`、设置项、文案）；`daily_cost_budget` 只读不写。保留 `max_steps`。另修了连带问题：闲时调度遇到「因步数上限暂停」的运行会**接着它跑**（每次最多 10 回），用户手动暂停的不替用户继续，失败后 30 分钟内不重开——避免每 2 分钟新开一次 | `dream::resumable_statuses`、`scheduler_resumes_paused_and_backs_off_after_failure` |
| P0-6a | 分词为空时只认标题完全相同 | `gate::negation_words_and_empty_titles` |
| P0-6b | 「并非」算否定；级别 / 是否 / 否则 / 别人 / 区别 / 类别 / 分别 / 特别 / 别名 / 无关 排除 | 同上 |
| P0-6c | `refuted_match` 内先用 `space_of_existing`（只查不建）补 space_id | `gate::refuted_in_space_does_not_block_other_projects` |
| P0-6d | 否决账本单独在被否集合里做 FTS | `gate::refuted_found_even_when_many_active_look_alike` |
| P0-7 | 引导头跟第一条一起放；一条都放不下且没有 extras 时记 empty、不注入 | `hook::truncated_hits_are_not_logged` 扩充 |
| P1-1 | `dream::reap_stale`：30 分钟没有新步骤的 running 标为 failed（启动时 + 调度循环），本进程在跑的不动——devbridge 与桌面版共用库也安全 | `dream::stale_running_is_reaped_but_recent_is_kept` |
| P1-2a/b | 回滚恢复旧提议时排除本次自己提的、本次新提议已批准 / 拒绝的 | `dream::rollback_does_not_revive_own_or_decided_proposals` |
| P1-3a/b | 删备份包事务；`RUNNING` 用 Drop guard 复位 | — |
| P1-4a | 非流式没闭合的 `<think>` 整段算思考 | `llm::stream_flushes_think_prefix_and_keeps_unclosed_reasoning` |
| P1-4b | 对话助手截断时不执行工具，让模型写短重来，截断提示不进最终回答 | — |
| P1-5a-d | profileCards 排除 memory_edit；remembered 认 `rest:%`；`idle_schedule` 显示「空闲时自动」；explain 显示「HTTP API（client）」 | — |
| P1-6a | 中文「密码 / 口令」后的值必须是 ASCII | `text::chinese_password_keyword_needs_an_ascii_value` |
| P1-6b | 助记词按一串的大小写一致判断（全小写 / 全大写 / 逐词首字母大写 / 句首大写接小写） | `text::mnemonic_in_title_or_upper_case` |
| P1-7 | 向量候选在 SQL 里先按状态 / 归档过滤，去掉 2000 上限；`embed_pending` 同样去掉上限 | `recall::vector_candidates_are_filtered_before_ranking` |
| P1-8a | scan 旧的先做、超出上限的记积压游标（`dream_scan_backlog:*`）下次接着扫；只因核验刷新的不算变动。consolidate 取「最近 200 + 按 memory_id 轮转 200」 | `scan_backlog_picks_up_items_beyond_the_cap`、`consolidate_window_rotates_through_older_items` |
| P1-8b | Wiki 阶段也处理有「落后 / 证据失效」页面的空间（问题签名没变就不重复处理）；新增 `wiki_propose_delete` 工具 → `wiki_delete` 提议，用户批准才删（内容变过拒绝），界面「批准并删除」 | e2e：沙箱里批准后文件与索引都删除 |
| P1-8c | 删掉「人工改字沿用旧时间」分支 | `wiki::reindex_keeps_updated_at_when_content_unchanged` 改为新行为 |
| P1-9 | 人工确认保留密钥时版本备注写「人工确认保留密钥」；`store::secrets_kept` 看最近一次人工保存，之后非人工的 save 不打码 | `store::kept_secrets_survive_non_human_saves`；e2e 验证备注写入 |
| P2-1 | 回放「找不到了」列出原来前 5 / 现在前 5（可点开） | — |
| P2-2a/b | 沿取代链按并集 `COUNT(DISTINCT)` 重算问法数、召回天数、近期问法 | `usage::superseded_chain_counts_union_of_queries_and_days` |
| P2-3 | `propose_memory_edit` 先查 `rejected_same` | — |
| P2-5a-f | 英文补 outdated；只有提议的运行也能回滚；流式结束补发 `<th` 这类前缀、未闭合思考进 reasoning；`updated_files` 脱敏；`stats.updated` 在 save 成功后自增；rollback / verify 不重置 180 天倒计时 | `hygiene::verify_and_rollback_do_not_reset_unused_clock` |
