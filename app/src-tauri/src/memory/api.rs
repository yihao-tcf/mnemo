//! 界面（Tauri 命令 `memory_call` / devbridge）调用记忆功能的统一入口：`dispatch(action, args)`。

use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use super::{assistant, cli, daily, dream, guide, hook, llm, notes, profile, recall, report, rest, skill, space, vault, wiki};

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("缺少参数 {key}"))
}

fn input_of(args: &Value) -> Result<llm::ProviderInput, String> {
    serde_json::from_value(args["input"].clone()).map_err(|e| format!("表单格式不对：{e}"))
}

/// 界面显示用：带来源说明、时效、天数
fn view(m: &MemoryItem) -> Value {
    let mut v = json!(m);
    v["source"] = json!(recall::source_label(m));
    v["ageDays"] = json!(recall::age_days(m));
    v["stale"] = json!(recall::stale_reason(m));
    v
}

/// 人工在界面保存时命中密钥检测：先让界面弹确认（返回 `SECRET_CONFIRM:类型`），确认后带 `allowSecrets: true` 再存
fn human_secret_check(args: &Value, texts: &[&str]) -> Result<(), String> {
    if args["allowSecrets"].as_bool() == Some(true) {
        return Ok(());
    }
    let mut kinds: Vec<&str> = texts.iter().flat_map(|t| {
        let s = crate::retrieval::text::secret_scan(t);
        s.blocked.iter().chain(s.replaced.iter()).map(|h| h.kind).collect::<Vec<_>>()
    }).collect();
    kinds.sort();
    kinds.dedup();
    if kinds.is_empty() { Ok(()) } else { Err(format!("SECRET_CONFIRM:{}", kinds.join("、"))) }
}

pub fn dispatch(action: &str, args: &Value) -> Result<Value, String> {
    match action {
        "vikingSave" => super::viking_sync::save_profile(args["input"].clone()),
        "vikingSwitch" => super::viking_sync::switch_profile(&store::open()?, arg_str(args, "id")?),
        "vikingMode" => super::viking_sync::set_mode(&store::open()?, arg_str(args, "id")?, arg_str(args, "mode")?),
        "vikingHook" => super::viking_sync::hook_consent(&store::open()?, arg_str(args, "id")?, args["allow"].as_bool().ok_or("缺少 allow")?),
        "vikingStatus" => super::viking_sync::status(&store::open()?),
        "vikingConfigure" => super::viking_sync::configure(&store::open()?, args["enabled"].as_bool().ok_or("缺少 enabled")?),
        // ── 模型服务 ──
        "providers" => Ok(json!(llm::list()?)),
        "saveProvider" => llm::save(args["id"].as_str(), &input_of(args)?).map(|p| json!(p)),
        "deleteProvider" => llm::delete(arg_str(args, "id")?).map(|_| json!(true)),
        "testProvider" => {
            let r = llm::resolve_draft(args["id"].as_str(), &input_of(args)?, args["modelId"].as_str())?;
            llm::test(&r)
        }
        "fetchModels" => {
            let r = llm::resolve_draft(args["id"].as_str(), &input_of(args)?, None)?;
            llm::fetch_models(&r).map(|l| json!(l))
        }
        "probeModel" => {
            let r = llm::resolve_draft(args["id"].as_str(), &input_of(args)?, Some(arg_str(args, "modelId")?))?;
            Ok(llm::probe(&r))
        }

        // ── 记忆条目 ──
        "status" => {
            let conn = store::open()?;
            Ok(json!({ "stats": store::stats(&conn), "job": daily::status(), "import": daily::import_job(), "hooks": hook::statuses() }))
        }
        "list" => {
            let conn = store::open()?;
            let filter: store::ListFilter = serde_json::from_value(args.clone()).unwrap_or_default();
            let (rows, total) = store::list(&conn, &filter)?;
            Ok(json!({ "items": rows.iter().map(view).collect::<Vec<_>>(), "total": total }))
        }
        "get" => {
            let conn = store::open()?;
            let id = arg_str(args, "id")?;
            let m = store::get(&conn, id)?.ok_or("没有这条记忆")?;
            let links = store::get_many(&conn, &m.links)?;
            let successor = m.superseded_by.as_deref().map(|s| store::get(&conn, s)).transpose()?.flatten();
            let usage = super::usage::to_json(&super::usage::of(&conn, id));
            // 观察：依据、演变、改写版本；事实 / 经历：被并进了哪些观察
            let observation = (m.layer == "observation").then(|| super::observe::detail(&conn, &m));
            let in_obs = store::get_many(&conn, &super::observe::observations_of(&conn, id))?;
            Ok(json!({
                "item": view(&m), "versions": store::versions(&conn, id)?, "links": links.iter().map(view).collect::<Vec<_>>(), "successor": successor.as_ref().map(view), "usage": usage,
                "activation": super::forget::of(&conn, &m).to_json(), "observation": observation, "inObservations": in_obs.iter().map(view).collect::<Vec<_>>(),
            }))
        }
        "explain" => super::explain::explain(&store::open()?, arg_str(args, "id")?),
        // 人在记忆页「合成观察」（08 第四节第 2 小节）
        "synthesizeObservation" => {
            let conn = store::open()?;
            let ids: Vec<String> = args["memoryIds"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let o = super::observe::create_manual(&conn, &ids, arg_str(args, "title")?, arg_str(args, "text")?)?;
            Ok(view(&o))
        }
        "create" => {
            let conn = store::open()?;
            let mut item: MemoryItem = serde_json::from_value(args["item"].clone()).map_err(|e| e.to_string())?;
            human_secret_check(args, &[&item.title, &item.description, &item.body])?;
            let supersedes = args["supersedes"].as_str().filter(|s| !s.is_empty());
            if let Some(old) = supersedes {
                if store::get(&conn, old)?.is_some_and(|o| o.owner == "agent_native") {
                    return Err("Agent 原生记忆是只读的，不能被取代".into());
                }
            }
            item.memory_id = String::new();
            item.owner = "human".into();
            item.writer = "human".into();
            item.trust = store::TRUST_HUMAN;
            item.review = Some("confirmed".into());
            item.last_confirmed_at = Some(crate::retrieval::journal::now_ms());
            item.status = "active".into();
            let m = store::insert(&conn, item, "human")?;
            if let Some(old) = supersedes {
                store::supersede(&conn, old, &m.memory_id, "human")?;
            }
            Ok(view(&m))
        }
        // 从其他 AI（ChatGPT、Gemini 等）导入：界面已把粘贴的导出文字解析成条目、用户勾选过。
        // 记成人工（owner human，Dreaming 不改），writer = import:来源 作为标识；可信度比亲手写的低一档；内容完全相同的跳过。
        "importMemories" => {
            let conn = store::open()?;
            let provider: String = args["provider"].as_str().unwrap_or("other").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(24).collect();
            let provider = if provider.is_empty() { "other".to_string() } else { provider };
            let mut items: Vec<MemoryItem> = serde_json::from_value(args["items"].clone()).map_err(|e| e.to_string())?;
            if items.is_empty() {
                return Err("没有要导入的条目".into());
            }
            let texts: Vec<&str> = items.iter().flat_map(|i| [i.title.as_str(), i.description.as_str(), i.body.as_str()]).collect();
            human_secret_check(args, &texts)?;
            let writer = format!("import:{provider}");
            let now = crate::retrieval::journal::now_ms();
            // 先全量规范化与校验，再用事务原子入库，避免中途失败留下半批数据
            for item in &mut items {
                item.memory_id = String::new();
                item.owner = "human".into();
                item.writer = writer.clone();
                item.trust = store::TRUST_IMPORTED;
                item.review = Some("confirmed".into());
                item.last_confirmed_at = Some(now);
                item.status = "active".into();
                item.agent = None;
                store::validate(item)?;
            }
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let (mut imported, mut skipped) = (Vec::new(), 0usize);
            for item in items {
                if store::has_same_content(&tx, &item)? {
                    skipped += 1;
                    continue;
                }
                imported.push(view(&store::insert(&tx, item, &writer)?));
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok(json!({ "imported": imported, "skipped": skipped }))
        }
        "update" => {
            let conn = store::open()?;
            let id = arg_str(args, "id")?;
            let cur = store::get(&conn, id)?.ok_or("没有这条记忆")?;
            if !store::can_modify(&cur, "human", false) {
                return Err("Agent 原生记忆是只读的：请在对应 Agent 里修改原文件，或者标注它".into());
            }
            let patch = &args["patch"];
            human_secret_check(args, &[patch["title"].as_str().unwrap_or_default(), patch["description"].as_str().unwrap_or_default(), patch["body"].as_str().unwrap_or_default()])?;
            let mut m = cur.clone();
            let s = |k: &str| patch[k].as_str().map(str::to_string);
            if let Some(v) = s("title") { m.title = v; }
            if let Some(v) = s("description") { m.description = v; }
            if let Some(v) = s("body") { m.body = v; }
            if let Some(v) = s("kind") { m.kind = v; }
            if let Some(v) = s("occurredOn") { m.occurred_on = v; }
            if let Some(v) = s("salience") { m.salience = v; }
            if patch.get("spaceId").is_some() {
                m.space_id = s("spaceId");
            } else if patch.get("projectDir").is_some() {
                // 改了或清空了项目目录且未显式指定空间时，让 store::save 按新目录重算 space_id
                m.space_id = None;
            }
            if patch.get("projectDir").is_some() { m.project_dir = s("projectDir"); }
            if patch.get("agent").is_some() { m.agent = s("agent"); }
            // 人工改过：算人工确认
            m.trust = m.trust.max(0.95);
            m.review = Some("confirmed".into());
            let now = crate::retrieval::journal::now_ms();
            m.last_confirmed_at = Some(now);
            // 人工看过、改过：疑似过期（V0 / V2 标的 stale）撤掉，之后 V0 对同一批缺失只记「已确认」
            store::clear_stale_by_human(&mut m, now);
            // 用户确认保留密钥：记在版本备注里，之后 Dreaming 等非人工的保存不再打码（store::secrets_kept）
            let keeps = args["allowSecrets"].as_bool() == Some(true)
                && [&m.title, &m.description, &m.body].iter().any(|t| !crate::retrieval::text::secret_scan(t).is_clean());
            let note = match (args["note"].as_str(), keeps) {
                (Some(n), true) => Some(format!("{n}；{}", store::KEEP_SECRETS_NOTE)),
                (None, true) => Some(store::KEEP_SECRETS_NOTE.to_string()),
                (n, false) => n.map(str::to_string),
            };
            store::save(&conn, m, "edit", "human", note.as_deref()).map(|m| view(&m))
        }
        "annotate" => {
            let conn = store::open()?;
            store::annotate(&conn, arg_str(args, "id")?, arg_str(args, "verdict")?, "human", true, args["reason"].as_str()).map(|m| view(&m))
        }
        "restore" => {
            // 撤销作废 / 失效：恢复为有效
            let conn = store::open()?;
            let mut m = store::get(&conn, arg_str(args, "id")?)?.ok_or("没有这条记忆")?;
            if m.owner == "agent_native" && m.status == "invalid" {
                return Err("原文件已删除的原生记忆不能恢复".into());
            }
            m.status = "active".into();
            m.valid_to = None;
            m.superseded_by = None;
            m.trust = m.trust.max(0.6);
            store::save(&conn, m, "restore", "human", None).map(|m| view(&m))
        }
        "archive" => {
            // 人工归档（软归档，可恢复）
            let conn = store::open()?;
            super::hygiene::archive(&conn, arg_str(args, "id")?, "manual", "human").map(|m| view(&m))
        }
        "unarchive" => {
            let conn = store::open()?;
            super::hygiene::unarchive(&conn, arg_str(args, "id")?, "human").map(|m| view(&m))
        }
        "hygieneStatus" => Ok(super::hygiene::status(&store::open()?)),
        // 遗忘曲线（08 第八节）
        "forgettingStatus" => Ok(super::forget::status(&store::open()?)),
        "forgettingPreview" => {
            // 按界面上还没保存的参数预演（不传就按已保存的）
            let conn = store::open()?;
            let cfg = match args.get("config").filter(|v| v.is_object()) {
                Some(v) => serde_json::from_value::<crate::settings::ForgettingSettings>(v.clone()).map_err(|e| format!("参数不对：{e}"))?,
                None => crate::settings::load().memory.forgetting,
            };
            super::forget::preview(&conn, crate::retrieval::journal::now_ms(), &cfg.sanitized())
        }
        "memoryActivation" => {
            let conn = store::open()?;
            let m = store::get(&conn, arg_str(args, "id")?)?.ok_or("没有这条记忆")?;
            Ok(super::forget::of(&conn, &m).to_json())
        }
        "hygieneRun" => {
            let conn = store::open()?;
            super::hygiene::run_now(&conn, "manual").map(|r| json!(r))
        }
        "setVerify" => {
            // 人工改核验状态（撤销误判的「与事实不符」等）
            let conn = store::open()?;
            let mut m = store::get(&conn, arg_str(args, "id")?)?.ok_or("没有这条记忆")?;
            let st = arg_str(args, "verifyStatus")?;
            if !matches!(st, "unverified" | "verified" | "fact_mismatch") {
                return Err("核验状态不对".into());
            }
            m.verify_status = st.into();
            m.verify_note = args["note"].as_str().map(str::to_string).or(m.verify_note);
            m.verified_at = Some(crate::retrieval::journal::now_ms());
            store::save(&conn, m, "verify", "human", args["note"].as_str()).map(|m| view(&m))
        }
        "search" => {
            let conn = store::open()?;
            let req: recall::RecallRequest = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            let out = recall::search(&conn, &req)?;
            Ok(json!({
                "hits": out.hits.iter().map(|h| json!({
                    "item": view(&h.item), "score": h.score, "coverage": h.coverage, "via": h.via, "replaces": h.replaces,
                    "folded": h.folded, "observation": h.observation,
                })).collect::<Vec<_>>(),
                "terms": out.terms, "vectorModels": out.vector_models, "window": out.window, "synonyms": out.synonyms,
            }))
        }
        // 设置 → 索引：检索优化逐项对比（真实查询回放，可能要几十秒）
        "retrievalEval" => Ok(json!(super::replay::compare_features(&store::open()?))),
        // 设置 → 索引：内置术语对照的组数
        "glossaryInfo" => Ok(json!({ "builtin": super::glossary::builtin_count() })),
        // 设置 → 索引：记忆条目、笔记 / Wiki 两套索引的规模（历史会话的在 retrieval 状态里）
        "indexStats" => {
            let conn = store::open()?;
            let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
            Ok(json!({
                "memories": count("SELECT COUNT(*) FROM fts_memory"),
                "activeMemories": count("SELECT COUNT(*) FROM memory_item WHERE status = 'active'"),
                "noteDays": count("SELECT COUNT(DISTINCT rel) FROM note_chunk WHERE kind = 'daily'"),
                "wikiPages": count("SELECT COUNT(DISTINCT rel) FROM note_chunk WHERE kind = 'wiki'"),
                "noteChunks": count("SELECT COUNT(*) FROM note_chunk"),
            }))
        }
        "rebuildIndex" => {
            let conn = store::open()?;
            match arg_str(args, "which")? {
                "memories" => Ok(json!({ "count": store::rebuild_fts(&conn).map_err(|e| e.to_string())? })),
                "notes" => Ok(json!({ "count": super::notes_index::rebuild(&conn)? })),
                "usage" => Ok(json!({ "count": super::usage::rebuild(&conn)? })),
                w => Err(format!("不认识的索引：{w}")),
            }
        }
        "searchNotes" => {
            let conn = store::open()?;
            let q = super::notes_index::NoteQuery {
                query: arg_str(args, "query")?,
                since: args["since"].as_str().filter(|s| !s.is_empty()),
                until: args["until"].as_str().filter(|s| !s.is_empty()),
                space: None,
                project: None,
                top_k: args["topK"].as_u64().unwrap_or(10).clamp(1, 50) as usize,
            };
            Ok(json!(super::notes_index::search(&conn, &q)?
                .into_iter()
                .map(|h| json!({ "ref": h.reference, "rel": h.rel, "line": h.line, "kind": h.kind, "heading": h.heading, "text": h.text, "date": h.date, "space": h.space, "score": h.score }))
                .collect::<Vec<_>>()))
        }
        "importNative" => {
            let conn = store::open()?;
            let (added, updated, invalid) = store::import_native(&conn)?;
            std::thread::spawn(recall::embed_pending);
            Ok(json!({ "added": added, "updated": updated, "invalid": invalid }))
        }

        // ── 每日笔记 ──
        "calendar" => notes::calendar(arg_str(args, "since")?, arg_str(args, "until")?),
        "day" => notes::day(arg_str(args, "date")?),
        "background" => Ok(json!(super::activity::background(&store::open()?, arg_str(args, "date")?)?)),
        "feed" => Ok(json!(super::activity::feed(&store::open()?, arg_str(args, "date")?)?)),
        "saveDay" => notes::save(&store::open()?, arg_str(args, "date")?, args["content"].as_str().unwrap_or_default(), args["baseHash"].as_str()),
        "fillDay" => daily::fill_day(arg_str(args, "date")?),
        "resolveSource" => Ok(notes::resolve_source(arg_str(args, "source")?).unwrap_or(Value::Null)),
        "runPending" => {
            daily::run_pending_async();
            Ok(json!(daily::status()))
        }
        "pending" => Ok(json!(daily::pending_days()?.into_iter().map(|(d, n)| json!({ "date": d, "segments": n })).collect::<Vec<_>>())),
        "recentRuns" => Ok(json!(daily::recent_runs(args["limit"].as_u64().unwrap_or(20) as usize)?)),
        "importHistory" => daily::import_history_async(args["days"].as_u64().unwrap_or(7) as u32),
        "pauseImport" => daily::pause_import().map(|_| json!({ "ok": true })),
        "resumeImport" => daily::resume_import(),
        "estimate" => daily::estimate(args["days"].as_u64().unwrap_or(7) as u32),
        // ── 对话助手 ──
        "chatHistory" => assistant::history(args["before"].as_i64(), args["limit"].as_u64().unwrap_or(200) as usize),
        "chatSend" => assistant::start(arg_str(args, "text")?),
        "chatPoll" => Ok(assistant::poll()),
        "chatStop" => Ok(assistant::stop()),
        "chatNewTopic" => assistant::new_topic(),
        "chatClear" => assistant::clear(),

        // ── 工作报告 ──
        "reports" => report::list(),
        "reportTemplates" => Ok(report::templates()),
        "reportProjects" => Ok(json!(daily::projects_between(arg_str(args, "start")?, arg_str(args, "end")?, &args["agents"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default())?)),
        "lastWeek" => {
            let (s, e) = daily::last_week();
            Ok(json!({ "start": s, "end": e }))
        }
        "generateReport" => report::generate(&report::Request::from_args(args)?),
        "startReport" => report::start(report::Request::from_args(args)?),
        "reportJobs" => Ok(report::jobs()),
        "dismissReportJob" => {
            report::dismiss(arg_str(args, "id")?);
            Ok(json!(true))
        }
        "deleteReport" => store::delete_report(&store::open()?, arg_str(args, "id")?).map(|_| json!(true)),

        // ── 自动召回 / 收尾交接 hook ──
        "hooks" => Ok(hook::statuses()),
        "installHook" => hook::install(arg_str(args, "agent")?),
        "uninstallHook" => hook::uninstall(arg_str(args, "agent")?),
        "checkHook" => Ok(hook::check(arg_str(args, "agent")?)),
        // ── 智忆使用说明（写进各 Agent 的全局规则文件）──
        "guideStatus" => Ok(guide::statuses()),
        "setGuide" => guide::set(arg_str(args, "agent")?, args["enabled"].as_bool().unwrap_or(false)),
        "setGuideAll" => guide::set_all(args["enabled"].as_bool().unwrap_or(false)),
        // 改说明内容（空串 = 恢复默认）；已写入的 Agent 跟着刷新
        "setGuideText" => guide::set_text(args["text"].as_str().unwrap_or_default()),
        // ── 智忆内置 Skill（写进各 Agent 的 skills/mnemo/SKILL.md）──
        "skillStatus" => Ok(skill::statuses()),
        "setSkill" => skill::set(arg_str(args, "agent")?, args["enabled"].as_bool().unwrap_or(false)).inspect(|_| {
            guide::refresh_installed();
        }),
        "setSkillAll" => skill::set_all(args["enabled"].as_bool().unwrap_or(false)).inspect(|_| {
            guide::refresh_installed();
        }),
        "setSkillText" => skill::set_text(args["text"].as_str().unwrap_or_default()),
        "recallLogs" => Ok(json!(store::recall_logs(&store::open()?, args["agent"].as_str(), args["limit"].as_u64().unwrap_or(50) as usize)?)),

        // ── 一键接入（08 第九节）──
        "connectOverview" => Ok(super::connector::overview()),
        // 「全部接入」：只对检测到的 Agent，必须手动点；agents 为空 = 全部检测到的
        "connectAll" => {
            let agents: Vec<String> = args["agents"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let parts: super::connector::Parts = serde_json::from_value(args["parts"].clone()).unwrap_or_default();
            Ok(super::connector::connect_all(&agents, parts))
        }
        // 一个 Agent 的几件事分别开关
        "connectAgent" => {
            let parts: super::connector::Parts = serde_json::from_value(args["parts"].clone()).map_err(|e| format!("parts 不对：{e}"))?;
            let r = super::connector::apply(arg_str(args, "agent")?, parts, args["enabled"].as_bool().unwrap_or(true));
            guide::refresh_installed();
            Ok(json!({ "result": r, "overview": super::connector::overview() }))
        }
        "mcpInstall" => super::connector::mcp_install(arg_str(args, "agent")?),
        "mcpUninstall" => super::connector::mcp_uninstall(arg_str(args, "agent")?),
        // 注入策略 / 受控推送
        "connectSetAgent" => super::connector::set_agent(arg_str(args, "agent")?, args),
        // 改 MCP 服务名：智忆写过的服务跟着改名
        "connectRenameMcp" => super::connector::rename_mcp(arg_str(args, "name")?),
        "connectScopeNote" => Ok(json!(super::connector::scope_note())),
        "hostObserverText" => Ok(json!(skill::host_observer_text(args["bot"].as_str().unwrap_or("bot")))),
        "pushPreview" => Ok(json!(super::push::lines(&store::open()?))),
        // ── 自定义会话来源（08 第十节第 1 项）──
        "customSources" => {
            use crate::session_manager::providers::custom;
            // 会话页 / 整理勾选用：自定义来源和钩子回写产生的 provider id → 显示名
            let specs = custom::specs();
            let mut names = serde_json::Map::new();
            for id in custom::provider_ids() {
                let name = specs.iter().find(|s| s.id == id).map(|s| s.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| super::recall::agent_name(&id));
                names.insert(id, json!(name));
            }
            Ok(json!({ "sources": specs, "presets": custom::presets(), "dir": custom::sources_dir().to_string_lossy(), "capturedDir": custom::captured_dir().to_string_lossy(), "names": names }))
        }
        "customSourcePreview" => {
            let spec: crate::session_manager::providers::custom::Spec = serde_json::from_value(args["spec"].clone()).map_err(|e| format!("说明格式不对：{e}"))?;
            crate::session_manager::providers::custom::preview(&spec)
        }
        "saveCustomSource" => {
            let spec: crate::session_manager::providers::custom::Spec = serde_json::from_value(args["spec"].clone()).map_err(|e| format!("说明格式不对：{e}"))?;
            crate::session_manager::providers::custom::save_spec(&spec).map(|p| json!({ "path": p.to_string_lossy() }))
        }
        "deleteCustomSource" => crate::session_manager::providers::custom::delete_spec(arg_str(args, "id")?).map(|_| json!(true)),

        // ── 向量检索模型（模型分工） ──
        "setVectorModel" => crate::retrieval::embed::set_role(args["providerId"].as_str(), args["modelId"].as_str(), args["consent"].as_bool().unwrap_or(false)),

        // ── 空间 ──
        "spaces" => space::overview(&store::open()?),
        "saveSpace" => {
            let dirs: Vec<String> = args["projectDirs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let conn = store::open()?;
            let sp = space::save(&conn, args["id"].as_str().filter(|s| !s.is_empty()), arg_str(args, "name")?, args["description"].as_str(), &dirs)?;
            space::reassign(&conn)?;
            Ok(json!(sp))
        }
        "mergeSpace" => space::merge(&store::open()?, arg_str(args, "from")?, arg_str(args, "into")?).map(|s| json!(s)),
        "deleteSpace" => space::delete(&store::open()?, arg_str(args, "id")?).map(|_| json!(true)),

        // ── Vault ──
        "vault" => Ok(json!({ "root": vault::root().to_string_lossy(), "default": vault::default_root().to_string_lossy(), "custom": crate::settings::load().memory.vault_dir, "watch": vault::watch_status() })),
        "relocateVault" => vault::relocate(args["dir"].as_str().filter(|s| !s.is_empty()).map(str::to_string)),
        "rescanVault" => vault::rescan(),

        // ── 身份与规则 ──
        "profileCards" => profile::cards(),
        "profileAvatar" => profile::avatar(),
        "profileAvatarSet" => profile::set_avatar(arg_str(args, "dataUrl")?),
        "profileAvatarClear" => profile::clear_avatar(),
        "saveProfileCard" => profile::save_card(arg_str(args, "key")?, args["content"].as_str().unwrap_or_default(), args["baseHash"].as_str()),
        "profileTargets" => Ok(json!(profile::targets()?)),
        "configureProfileTarget" => profile::configure(
            arg_str(args, "agent")?,
            args["enabled"].as_bool(),
            args["mode"].as_str(),
            args.get("path").map(|p| p.as_str().filter(|s| !s.is_empty()).map(str::to_string)),
            args["projectRules"].as_bool(),
        ),
        "previewProfileTarget" => profile::preview(arg_str(args, "agent")?, args["mode"].as_str(), args["enable"].as_bool().unwrap_or(true)),

        // ── Wiki ──
        "wikiPages" => Ok(json!(wiki::list_with_freshness(&store::open()?, args["spaceId"].as_str().filter(|s| !s.is_empty()))?)),
        "wikiPage" => wiki::read(&store::open()?, arg_str(args, "id")?),
        "saveWikiPage" => wiki::save_page(&store::open()?, arg_str(args, "id")?, args["content"].as_str().unwrap_or_default(), args["baseHash"].as_str()),
        // 新建问题页：名字、问题、文件夹（08 第六节第 2 小节）；正文等 Dreaming 生成
        "createWikiPage" => {
            let conn = store::open()?;
            let (space_id, title) = (arg_str(args, "spaceId")?, arg_str(args, "title")?);
            if space_id.contains('/') || space_id.contains('\\') || !vault::is_safe_rel(&wiki::rel_of(space_id, &wiki::slug_of(title))) {
                return Err("指定的空间不存在".into());
            }
            if let Some(body) = args["body"].as_str() {
                if body.len() > 1024 * 1024 || body.contains('\0') {
                    return Err("Wiki 正文应为 1 MiB 以内的文本".into());
                }
                human_secret_check(args, &[title, body])?;
            }
            let page = wiki::create_question_page(
                &conn,
                space_id,
                title,
                args["question"].as_str(),
                args["folder"].as_str().filter(|f| !f.trim().is_empty()),
                args["body"].as_str(),
            )?;
            Ok(json!(page))
        }
        "setWikiQuestion" => wiki::set_question(&store::open()?, arg_str(args, "id")?, args["question"].as_str()),
        "moveWikiPage" => Ok(json!(wiki::move_page(&store::open()?, arg_str(args, "id")?, args["folder"].as_str().filter(|f| !f.trim().is_empty()))?)),
        "wikiVersions" => Ok(json!(wiki::versions(&store::open()?, arg_str(args, "id")?))),
        "wikiVersion" => wiki::version(&store::open()?, arg_str(args, "id")?, args["version"].as_i64().ok_or("缺少 version")?),
        "restoreWikiVersion" => wiki::restore_version(&store::open()?, arg_str(args, "id")?, args["version"].as_i64().ok_or("缺少 version")?),
        "searchWikiPages" => Ok(json!(wiki::search_pages(&store::open()?, args["spaceId"].as_str().filter(|s| !s.is_empty()), arg_str(args, "query")?, 20)?)),
        "wikiFolders" => Ok(json!(wiki::DEFAULT_FOLDERS)),
        // 立即生成：单独跑一次只针对这一页的 Dreaming
        "generateWikiPage" => dream::start_page(arg_str(args, "id")?),
        "deleteWikiPage" => wiki::delete_page(&store::open()?, arg_str(args, "id")?).map(|_| json!(true)),
        "wikiCheck" => Ok(json!(wiki::check(&store::open()?, args["spaceId"].as_str().filter(|s| !s.is_empty()))?)),
        "wikiGraph" => wiki::graph(&store::open()?, args["spaceId"].as_str().filter(|s| !s.is_empty())),


        // ── Dreaming ──
        "dreamStatus" => dream::status(),
        "dreamBrief" => dream::brief(),
        "dreamStart" => dream::start("manual", args["spaceId"].as_str().filter(|s| !s.is_empty()).map(str::to_string)),
        "dreamInvite" => dream::invite(args["spaceId"].as_str().filter(|s| !s.is_empty()).map(str::to_string)),
        "dreamPause" => dream::pause(),
        "dreamResume" => dream::resume(args["id"].as_str()),
        "dreamCancel" => dream::cancel(),
        "dreamRuns" => Ok(json!(dream::runs(&store::open()?, args["limit"].as_u64().unwrap_or(50) as usize)?)),
        "dreamRun" => dream::detail(arg_str(args, "id")?, args["after"].as_i64().unwrap_or(0)),
        "dreamRollback" => dream::rollback(arg_str(args, "id")?),
        "profileBootstrapPreview" => profile::bootstrap_preview(),
        "profileBootstrap" => profile::bootstrap_start(),
        "profileBootstrapStatus" => Ok(profile::bootstrap_status()),
        "dreamProposals" => Ok(json!(dream::proposals(args["dreamId"].as_str(), args["status"].as_str())?)),
        "resolveProposal" => dream::resolve_proposal(arg_str(args, "id")?, args["approve"].as_bool().unwrap_or(false), args["content"].as_str(), args["choice"].as_u64().map(|c| c as usize), args["note"].as_str()),

        // ── 连接器中心：REST / CLI ──
        "restInfo" => Ok(rest::info(args["reveal"].as_bool().unwrap_or(false))),
        "regenerateRestToken" => rest::regenerate_token().map(|_| rest::info(true)),
        "cliStatus" => Ok(cli::status()),
        // 说明和 Skill 里都带了命令行路径，装 / 卸命令行后同步刷新
        "installCli" => cli::install().inspect(|_| {
            guide::refresh_installed();
            skill::refresh_installed();
        }),
        "uninstallCli" => cli::uninstall().inspect(|_| {
            guide::refresh_installed();
            skill::refresh_installed();
        }),

        // ── 主动层（09） ──
        a if a.starts_with("proactive") => super::proactive::dispatch(a, args),

        other => Err(format!("不支持的操作：{other}")),
    }
}
