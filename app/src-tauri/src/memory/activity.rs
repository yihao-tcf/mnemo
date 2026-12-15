//! 身份面板里的「动态」，都从已有记录里汇总，不另记：
//!
//! - `feed`：一次对话 / 一次搜索 / 记下的一条记忆，各一行；
//! - `background`：智忆在后台做的事（整理笔记、Dreaming、Agent 写入或标注、原生记忆变化、自动召回、MCP 调用、报告），
//!   同一来源同一小时的多次合成一条。
//!
//! 每条带 `link`（`mnemo:go/…` / `mnemo:memory/…`），界面点了跳过去。

use std::collections::BTreeMap;

use chrono::TimeZone;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::mcp_tools::agent_of;
use super::recall::agent_name;
use crate::retrieval::text;

const HOUR: i64 = 3_600_000;

fn day_bounds(date: &str) -> Result<(i64, i64), String> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| format!("日期格式不对：{date}"))?;
    let start = chrono::Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().ok_or("日期无效")?.timestamp_millis();
    Ok((start, start + 24 * HOUR))
}

/// MCP 客户端名 / 写入者 → 显示名
fn who(client: &str) -> String {
    let c = client.trim_start_matches("agent:");
    if c == "mnemo-chat" {
        return "对话助手".into();
    }
    match c {
        "cli" => return "命令行".into(),
        "rest" | "rest:api" => return "HTTP API".into(),
        _ => {}
    }
    if let Some(client) = c.strip_prefix("rest:") {
        return format!("HTTP API（{client}）");
    }
    agent_of(Some(c)).map(|a| agent_name(&a)).unwrap_or_else(|| c.to_string())
}

fn event(time: i64, kind: &str, title: String, detail: String, status: &str, link: Option<String>) -> Value {
    json!({ "time": time, "kind": kind, "title": title, "detail": detail, "status": status, "link": link })
}

fn trigger_label(t: &str) -> &'static str {
    match t {
        "manual" => "手动",
        "auto" | "schedule" | "scheduled" => "自动",
        "idle" | "idle_schedule" => "空闲时自动",
        "report" => "生成报告前补齐",
        "startup" => "启动时",
        "page" => "生成问题页",
        "external" => "其他 AI",
        _ => "自动",
    }
}

fn daily_runs(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT date, trigger_kind, segments, topics, memories, status, error, created_at FROM daily_run WHERE created_at >= ?1 AND created_at < ?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, i64>(7)?))
        })
        .map_err(|e| e.to_string())?;
    for (date, trigger, segs, topics, mems, status, error, at) in rows.flatten() {
        let failed = status != "ok";
        let detail = if failed {
            format!("{} 的笔记没整理成：{}", date, text::truncate_chars(error.as_deref().unwrap_or("出错了"), 160))
        } else if segs == 0 {
            format!("{date} 没有新的会话片段")
        } else {
            format!("{date}：处理 {segs} 个会话片段，写成 {topics} 个主题、提取 {mems} 条记忆")
        };
        out.push(event(at, "daily", format!("整理每日笔记（{}）", trigger_label(&trigger)), detail, if failed { "failed" } else { "ok" }, Some(format!("mnemo:go/daily?date={date}"))));
    }
    Ok(())
}

fn dream_runs(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT trigger_kind, status, sessions_read, memories_checked, mismatches_found, wiki_pages_touched, proposals_created, error, started_at, dream_id, eval_json FROM dream_run WHERE started_at >= ?1 AND started_at < ?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| {
            Ok((
                (r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?, r.get::<_, Option<String>>(7)?, r.get::<_, i64>(8)?),
                (r.get::<_, String>(9)?, r.get::<_, Option<String>>(10)?),
            ))
        })
        .map_err(|e| e.to_string())?;
    let rows: Vec<_> = rows.flatten().collect();
    drop(stmt);
    for ((trigger, status, sessions, checked, mismatches, wiki, proposals, error, at), (dream_id, eval_json)) in rows {
        // 观察整合：新建 / 更新了多少个观察，合并 / 退休了多少条（按这次运行的版本记录数）
        let count_op = |ops: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(DISTINCT memory_id) FROM memory_version WHERE actor = ?1 AND op IN ({ops})"), [format!("dream:{dream_id}")], |r| r.get(0)).unwrap_or(0)
        };
        let merged = count_op("'supersede'");
        let retired = count_op("'archive', 'expire'");
        let observed: i64 = conn
            .query_row(
                "SELECT COUNT(DISTINCT v.memory_id) FROM memory_version v JOIN memory_item m ON m.memory_id = v.memory_id
                 WHERE v.actor = ?1 AND v.op IN ('create', 'observe') AND m.layer = 'observation'",
                [format!("dream:{dream_id}")],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let eval: Option<super::replay::Eval> = eval_json.and_then(|s| serde_json::from_str(&s).ok());
        let (st, detail) = match status.as_str() {
            "failed" | "error" => ("failed", format!("没跑完：{}", text::truncate_chars(error.as_deref().unwrap_or("出错了"), 160))),
            "running" | "queued" => ("running", format!("进行中：已读 {sessions} 个会话、核对 {checked} 条记忆")),
            // dream.rs 写的是 canceled；cancelled / stopped 兼容旧记录
            "canceled" | "cancelled" | "stopped" => ("warning", format!("已取消（已完成的部分保留）：读了 {sessions} 个会话、核对 {checked} 条记忆")),
            "paused" => ("warning", format!("已暂停：{}", text::truncate_chars(error.as_deref().unwrap_or("可以稍后继续"), 160))),
            "rolled_back" => ("warning", "这次整理已回滚".to_string()),
            _ => {
                let mut parts = vec![format!("读了 {sessions} 个会话"), format!("核对 {checked} 条记忆")];
                if mismatches > 0 {
                    parts.push(format!("发现 {mismatches} 条与事实不符"));
                }
                if wiki > 0 {
                    parts.push(format!("更新 {wiki} 个 Wiki 页"));
                }
                if proposals > 0 {
                    parts.push(format!("提出 {proposals} 条待确认的修改"));
                }
                if observed > 0 || merged > 0 || retired > 0 {
                    parts.push(format!("观察整合：新建或更新 {observed} 个观察、合并 {merged} 条、退休 {retired} 条"));
                }
                let worse = eval.as_ref().is_some_and(|e| e.worse);
                if let Some(l) = eval.as_ref().and_then(super::replay::label) {
                    parts.push(format!("检索回放 {l}{}", if worse { "（变差，建议回滚）" } else { "" }));
                }
                (if worse { "warning" } else { "ok" }, parts.join("、"))
            }
        };
        out.push(event(at, "dream", format!("Dreaming 整理（{}）", trigger_label(&trigger)), detail, st, Some("mnemo:go/dream".into())));
    }
    Ok(())
}

/// 记忆的写入 / 修改 / 标注（Agent、原生记忆、命令行、HTTP、回滚）
fn memory_changes(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "SELECT v.memory_id, v.op, v.actor, v.note, v.created_at, COALESCE(i.title, '') FROM memory_version v LEFT JOIN memory_item i ON i.memory_id = v.memory_id
             WHERE v.created_at >= ?1 AND v.created_at < ?2 AND (v.actor LIKE 'agent:%' OR v.actor LIKE 'native:%' OR v.actor LIKE 'rollback:%' OR v.actor LIKE 'rest:%' OR v.actor IN ('cli', 'rest', 'hygiene', 'usage'))
             ORDER BY v.created_at",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?)))
        .map_err(|e| e.to_string())?;
    // (actor, 动作类, 小时) → (最后时间, [(id, 标题)])
    let mut groups: BTreeMap<(String, &'static str, i64), (i64, Vec<(String, String)>)> = BTreeMap::new();
    for (id, op, actor, note, at, title) in rows.flatten() {
        let action: &'static str = if actor.starts_with("rollback:") {
            "rollback"
        } else {
            match op.as_str() {
                "create" => "create",
                "annotate" => match note.as_deref() {
                    Some(n) if n.starts_with("accurate") => "confirm",
                    _ => "dispute",
                },
                "supersede" => "supersede",
                "native_removed" | "void" => "remove",
                "archive" => "archive",
                "expire" => "expire",
                "unarchive" => "unarchive",
                "corroborate" => "corroborate",
                _ => "update",
            }
        };
        let e = groups.entry((actor, action, at / HOUR)).or_insert((at, Vec::new()));
        e.0 = e.0.max(at);
        if !e.1.iter().any(|(x, _)| *x == id) {
            e.1.push((id, title));
        }
    }
    for ((actor, action, _), (at, items)) in groups {
        let n = items.len();
        let native = actor.strip_prefix("native:").map(agent_name);
        let name = native.clone().unwrap_or_else(|| who(&actor));
        let hygiene = actor == "hygiene" || actor == "usage";
        let title = match (native.is_some(), action) {
            (_, "rollback") => format!("回滚 Dreaming，恢复了 {n} 条记忆"),
            (_, "archive") if hygiene => format!("自动清理：归档 {n} 条长期没用的记忆"),
            (_, "expire") if hygiene => format!("自动清理：{n} 条记忆过了到期日，自动退役"),
            (_, "expire") => format!("{name} 让 {n} 条到期的记忆退役"),
            (_, "unarchive") if actor == "usage" => format!("{n} 条自动归档的记忆被用到，已自动恢复"),
            (_, "unarchive") if hygiene => format!("自动清理：{n} 条归档的记忆重新变热，已恢复"),
            (_, "archive") => format!("{name} 归档了 {n} 条记忆"),
            (_, "unarchive") => format!("{name} 恢复了 {n} 条归档的记忆"),
            (false, "corroborate") => format!("{name} 又写了 {n} 条已有的结论（记为佐证，没有重复写入）"),
            (true, "create") => format!("从 {name} 原生记忆读到 {n} 条新记忆"),
            (true, "remove") => format!("{name} 原生记忆里删掉了 {n} 条"),
            (true, _) => format!("{name} 原生记忆里改了 {n} 条"),
            (false, "create") => format!("{name} 写入了 {n} 条记忆"),
            (false, "confirm") => format!("{name} 确认了 {n} 条记忆有效"),
            (false, "dispute") => format!("{name} 标出 {n} 条记忆有问题（待复核）"),
            (false, "supersede") => format!("{name} 用新记忆取代了 {n} 条旧的"),
            (false, "remove") => format!("{name} 作废了 {n} 条记忆"),
            _ => format!("{name} 修改了 {n} 条记忆"),
        };
        let mut names: Vec<String> = items.iter().take(3).map(|(_, t)| format!("「{}」", text::truncate_chars(t, 40))).collect();
        if n > 3 {
            names.push(format!("等 {n} 条"));
        }
        let kind = if native.is_some() { "native" } else if hygiene { "hygiene" } else { "write" };
        out.push(event(at, kind, title, names.join("、"), if action == "dispute" { "warning" } else { "ok" }, items.first().map(|(id, _)| format!("mnemo:memory/{id}"))));
    }
    Ok(())
}

fn recalls(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT agent, status, prompt, hits_json, created_at FROM recall_log WHERE created_at >= ?1 AND created_at < ?2 AND status IN ('ok', 'empty') ORDER BY created_at")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| e.to_string())?;
    // (agent, 小时) → (最后时间, 注入次数, 没命中次数, 记忆条数, 最后一个提问)
    let mut groups: BTreeMap<(String, i64), (i64, usize, usize, usize, String)> = BTreeMap::new();
    for (agent, status, prompt, hits, at) in rows.flatten() {
        let e = groups.entry((agent, at / HOUR)).or_insert((at, 0, 0, 0, String::new()));
        e.0 = e.0.max(at);
        if status == "ok" {
            e.1 += 1;
            e.3 += hits.and_then(|h| serde_json::from_str::<Value>(&h).ok()).and_then(|v| v.as_array().map(|a| a.len())).unwrap_or(0);
        } else {
            e.2 += 1;
        }
        if let Some(p) = prompt.filter(|p| !p.trim().is_empty()) {
            e.4 = text::truncate_chars(p.trim(), 60);
        }
    }
    for ((agent, _), (at, injected, empty, mems, prompt)) in groups {
        let name = agent_name(&agent);
        let title = if injected > 0 { format!("自动召回：给 {name} 注入记忆 {injected} 次") } else { format!("自动召回：{name} 的提问没有命中记忆") };
        let mut parts = Vec::new();
        if injected > 0 {
            parts.push(format!("共 {mems} 条"));
        }
        if empty > 0 && injected > 0 {
            parts.push(format!("另有 {empty} 次没命中"));
        }
        if !prompt.is_empty() {
            parts.push(format!("最近一问：{prompt}"));
        }
        out.push(event(at, "recall", title, parts.join("；"), "ok", Some("mnemo:go/settings?section=mcp&tab=hooks".into())));
    }
    Ok(())
}

fn tool_label(t: &str) -> &str {
    match t {
        "memory_search" => "检索记忆",
        "memory_index" => "浏览记忆索引",
        "memory_get" => "读记忆正文",
        "memory_explain" => "追溯记忆",
        "memory_write" => "写入记忆",
        "memory_annotate" => "标注记忆",
        "history_session_search" => "检索历史会话",
        "history_session_inspect" | "memory_inspect" => "查看会话片段",
        "daily_append" => "追加每日笔记",
        "wiki_read" => "读 Wiki",
        other => other,
    }
}

fn mcp_calls(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(c.client_name, ''), t.tool, t.params_json, t.status, t.created_at FROM tool_call t LEFT JOIN mcp_connection c ON c.conn_id = t.conn_id
             WHERE t.created_at >= ?1 AND t.created_at < ?2 ORDER BY t.created_at",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| e.to_string())?;
    // (客户端, 小时) → (最后时间, [(工具, 次数)], 查询词, 出错次数)
    type Group = (i64, Vec<(String, usize)>, Vec<String>, usize);
    let mut groups: BTreeMap<(String, i64), Group> = BTreeMap::new();
    for (client, tool, params_json, status, at) in rows.flatten() {
        let e = groups.entry((client, at / HOUR)).or_insert((at, Vec::new(), Vec::new(), 0));
        e.0 = e.0.max(at);
        match e.1.iter_mut().find(|(t, _)| *t == tool) {
            Some(x) => x.1 += 1,
            None => e.1.push((tool, 1)),
        }
        if status != "ok" {
            e.3 += 1;
        }
        let p: Value = params_json.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null);
        let qs: Vec<String> = p["queries"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        for q in qs.into_iter().chain(p["query"].as_str().map(str::to_string)) {
            let q = text::truncate_chars(q.trim(), 30);
            if !q.is_empty() && !e.2.contains(&q) && e.2.len() < 3 {
                e.2.push(q);
            }
        }
    }
    for ((client, _), (at, tools, queries, errors)) in groups {
        let name = if client.is_empty() { "某个 Agent".to_string() } else { who(&client) };
        let total: usize = tools.iter().map(|(_, n)| n).sum();
        let mut parts = vec![tools.iter().map(|(t, n)| format!("{} {n} 次", tool_label(t))).collect::<Vec<_>>().join("、")];
        if !queries.is_empty() {
            parts.push(format!("查了：{}", queries.iter().map(|q| format!("「{q}」")).collect::<Vec<_>>().join("")));
        }
        if errors > 0 {
            parts.push(format!("{errors} 次出错"));
        }
        out.push(event(at, "mcp", format!("{name} 通过 MCP 调用智忆 {total} 次"), parts.join("；"), if errors > 0 { "warning" } else { "ok" }, Some("mnemo:go/settings?section=mcp&tab=traces".into())));
    }
    Ok(())
}

fn reports(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT report_id, COALESCE(title, ''), period_start, period_end, created_at FROM memory_report WHERE created_at >= ?1 AND created_at < ?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| e.to_string())?;
    for (id, title, start, end, at) in rows.flatten() {
        let title = if title.is_empty() { format!("报告 {start} ～ {end}") } else { title };
        out.push(event(at, "report", format!("生成报告「{title}」"), String::new(), "ok", Some(format!("mnemo:go/reports?id={id}"))));
    }
    Ok(())
}

/// 主动层（09）：每次运行一条（读了什么、产出什么，没产出写「没有新的」）；智忆自动收口的事单独一条（能撤销）
fn proactive_runs(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT trigger, read_json, produced_json, tokens_in, tokens_out, status, error, at FROM work_run WHERE at >= ?1 AND at < ?2 AND status != 'claim'")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, Option<i64>>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, i64>(7)?))
        })
        .map_err(|e| e.to_string())?;
    for (trigger, read, produced, tin, tout, status, error, at) in rows.flatten() {
        let read: Value = read.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let p: Value = produced.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let n = |v: &Value, k: &str| v[k].as_i64().unwrap_or(0);
        let label = match trigger.as_str() {
            "hourly" => "主动 · 整理时归事",
            "rules" | "startup" | "manual" => "主动 · 规则",
            "brief" => "主动 · 生成简报",
            "push" | "catchup" | "test" => "主动 · 推送",
            "instant" => "主动 · 即时推送",
            "backfill" => "主动 · 首次回扫",
            "dream" => "主动 · Dreaming 收尾建议",
            _ => "主动",
        };
        let tokens = match (tin.unwrap_or(0), tout.unwrap_or(0)) {
            (0, 0) => String::new(),
            (a, b) => format!("，用了 {} Token", a + b),
        };
        let detail = match (trigger.as_str(), status.as_str()) {
            (_, "error") => format!("没跑成：{}", text::truncate_chars(error.as_deref().unwrap_or("出错了"), 160)),
            ("push" | "catchup" | "test", "silent") => format!("{}：{}", read["kind"].as_str().unwrap_or("推送"), error.as_deref().unwrap_or("没有要推的内容，这次不推")),
            ("push" | "catchup" | "test", _) => format!("{}推到{}{}{tokens}", if trigger == "catchup" { "补推：" } else { "" }, p["to"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(|x| if x == "chat" { "对话" } else { "系统通知" }).collect::<Vec<_>>().join("、")).unwrap_or_default(), if n(&p, "cards") > 0 { format!("，含 {} 件需要你的事", n(&p, "cards")) } else { String::new() }),
            ("hourly", _) => {
                let parts: Vec<String> = [("新开", "threadsNew", "件事"), ("归了", "touched", "段会话"), ("新出", "loopsNew", "个打开的问题"), ("收口", "closed", "件事"), ("重新打开", "reopened", "件事")].iter().filter(|(_, k, _)| n(&p, k) > 0).map(|(a, k, b)| format!("{a} {} {b}", n(&p, k))).collect();
                format!("读了 {} 个项目 {} 段会话，{}", n(&read, "projects"), n(&read, "sessions"), if parts.is_empty() { "没有新的".to_string() } else { parts.join("、") })
            }
            ("backfill", _) => format!("回扫近 {} 天 {} 条会话动态：新开 {} 件事、归了 {} 段{tokens}", n(&read, "days"), n(&read, "rows"), n(&p, "threadsNew"), n(&p, "touched")),
            ("dream", _) => format!("{}{tokens}", if n(&p, "cards") > 0 { format!("出了 {} 条建议", n(&p, "cards")) } else { "没有值得提的建议".to_string() }),
            ("brief", _) => format!("生成了今天的简报{tokens}"),
            _ => {
                if status == "silent" {
                    format!("看了 {} 件事，没有新的", n(&read, "threads"))
                } else {
                    format!("看了 {} 件事：新出 {} 张卡片{}", n(&read, "threads"), n(&p, "cards"), if n(&p, "threads") > 0 { format!("、{} 件事状态变了", n(&p, "threads")) } else { String::new() })
                }
            }
        };
        let st = match status.as_str() {
            "error" => "failed",
            _ => "ok",
        };
        out.push(event(at, "proactive", label.to_string(), detail, st, Some("mnemo:go/proactive".into())));
    }
    // 智忆自动收口的事：动态里记一条，主动页能撤销
    let mut stmt = conn
        .prepare(
            "SELECT e.at, e.text, e.thread_id, COALESCE(json_extract(e.after_json, '$.status'), '') FROM work_event e WHERE e.kind = 'status' AND e.actor LIKE 'mnemo:%' AND e.at >= ?1 AND e.at < ?2 AND e.undone_at IS NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))).map_err(|e| e.to_string())?;
    for (at, line, tid, status) in rows.flatten() {
        // 新会话又提起、重新打开的也在这里（也能撤销）
        let label = if status == "active" { "主动 · 智忆重新打开" } else { "主动 · 智忆判定收口" };
        out.push(event(at, "proactive", label.into(), format!("{} · 可以在主动页撤销", line.unwrap_or_default()), "ok", Some(format!("mnemo:go/proactive?thread={tid}"))));
    }
    Ok(())
}

// ─── 动态：一次对话 / 一次搜索 / 记下的一条，各一行 ────────────────────

/// 同一个 Agent 隔这么久以内的几次搜索并成一条
const SEARCH_GAP: i64 = 3 * 60_000;

fn quoted(qs: &[String]) -> String {
    qs.iter().map(|q| format!("「{q}」")).collect::<Vec<_>>().join("")
}

/// Agent / 对话助手查记忆、查历史会话：每次（或连着的几次）一条，带找到多少
fn searches(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(c.client_name, ''), t.tool, t.params_json, t.status, t.created_at, r.result_count, r.models_used_json
             FROM tool_call t LEFT JOIN mcp_connection c ON c.conn_id = t.conn_id LEFT JOIN search_record r ON r.call_id = t.call_id
             WHERE t.created_at >= ?1 AND t.created_at < ?2 AND t.tool IN ('memory_search', 'history_session_search') ORDER BY t.created_at",
        )
        .map_err(|e| e.to_string())?;
    type Row = (String, String, Option<String>, String, i64, Option<i64>, Option<String>);
    let rows: Vec<Row> = stmt
        .query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    // 一组：客户端、最后时间、查询词、记忆 / 笔记 / 原话条数、有没有结果数、出错次数、次数
    struct G {
        client: String,
        at: i64,
        queries: Vec<String>,
        found: [i64; 3],
        counted: bool,
        errors: usize,
        calls: usize,
    }
    let mut groups: Vec<G> = Vec::new();
    for (client, tool, params_json, status, at, count, models) in rows {
        let g = match groups.iter_mut().rev().find(|g| g.client == client) {
            Some(g) if at - g.at <= SEARCH_GAP => g,
            _ => {
                groups.push(G { client: client.clone(), at, queries: Vec::new(), found: [0; 3], counted: false, errors: 0, calls: 0 });
                groups.last_mut().unwrap()
            }
        };
        g.at = at;
        g.calls += 1;
        if status != "ok" {
            g.errors += 1;
        }
        let p: Value = params_json.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null);
        let qs: Vec<String> = p["queries"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        for q in qs.into_iter().chain(p["query"].as_str().map(str::to_string)) {
            let q = text::truncate_chars(q.trim(), 24);
            if !q.is_empty() && !g.queries.contains(&q) {
                g.queries.push(q);
            }
        }
        if let Some(n) = count {
            g.counted = true;
            if tool == "history_session_search" {
                g.found[2] += n;
            } else {
                let m: Value = models.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
                g.found[0] += m["memories"].as_i64().unwrap_or(n);
                g.found[1] += m["notes"].as_i64().unwrap_or(0);
                g.found[2] += m["history"].as_i64().unwrap_or(0);
            }
        }
    }
    for g in groups {
        let mut shown = g.queries.clone();
        let more = shown.len().saturating_sub(3);
        shown.truncate(3);
        let title = if shown.is_empty() { "搜索记忆".to_string() } else { format!("搜索{}{}", quoted(&shown), if more > 0 { format!(" 等 {} 种问法", more + 3) } else { String::new() }) };
        let [m, n, h] = g.found;
        let detail = if g.errors == g.calls {
            "搜索出错".to_string()
        } else if !g.counted {
            if g.calls > 1 { format!("搜了 {} 次", g.calls) } else { String::new() }
        } else if m + n + h == 0 {
            "没找到相关内容".to_string()
        } else {
            let mut parts = Vec::new();
            if m > 0 {
                parts.push(format!("{m} 条记忆"));
            }
            if n > 0 {
                parts.push(format!("{n} 段笔记"));
            }
            if h > 0 {
                parts.push(format!("{h} 段原话"));
            }
            format!("找到 {}", parts.join("、"))
        };
        let who = if g.client.is_empty() { "某个 Agent".to_string() } else { who(&g.client) };
        let mut e = event(g.at, "search", title, detail, if g.errors > 0 { "warning" } else { "ok" }, Some("mnemo:go/settings?section=mcp&tab=traces".into()));
        e["agentName"] = json!(who);
        out.push(e);
    }
    Ok(())
}

/// 记下的关键信息：每日整理从对话里提取的、Agent 写入的记忆，一条一行
fn remembered(conn: &Connection, (from, to): (i64, i64), out: &mut Vec<Value>) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "SELECT v.memory_id, v.op, v.actor, v.created_at, COALESCE(i.title, ''), COALESCE(i.description, '') FROM memory_version v JOIN memory_item i ON i.memory_id = v.memory_id
             WHERE v.created_at >= ?1 AND v.created_at < ?2 AND v.op IN ('create', 'update')
               AND (v.actor LIKE 'model:%' OR v.actor LIKE 'agent:%' OR v.actor IN ('cli', 'rest') OR v.actor LIKE 'rest:%')
             ORDER BY v.created_at",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))
        .map_err(|e| e.to_string())?;
    let mut seen: Vec<String> = Vec::new();
    for (id, op, actor, at, title, description) in rows.flatten() {
        // 同一条一天里改几次只列一次（留最早那次的动作）
        if seen.contains(&id) || title.trim().is_empty() {
            continue;
        }
        seen.push(id.clone());
        let verb = if op == "create" { "记下" } else { "补充" };
        let source = if actor.starts_with("model:") { "从对话提取".to_string() } else { who(&actor) };
        let mut e = event(at, "memory", format!("{verb}：{}", text::truncate_chars(title.trim(), 40)), text::truncate_chars(description.trim(), 80), "ok", Some(format!("mnemo:memory/{id}")));
        e["agentName"] = json!(source);
        out.push(e);
    }
    Ok(())
}

/// 某一天的动态：对话、搜索、记下的关键信息，新的在前（后台做的事见 `background`）
pub fn feed(conn: &Connection, date: &str) -> Result<Vec<Value>, String> {
    let range = day_bounds(date)?;
    let mut out = super::daily::conversations(date).unwrap_or_else(|e| {
        log::warn!("对话动态读不出来：{e}");
        Vec::new()
    });
    // 调用记录表由 MCP 服务建，还没人接入过时可能没有
    let _ = searches(conn, range, &mut out);
    remembered(conn, range, &mut out)?;
    out.sort_by(|a, b| b["time"].as_i64().cmp(&a["time"].as_i64()));
    out.truncate(300);
    Ok(out)
}

/// 某一天的后台活动，新的在前
pub fn background(conn: &Connection, date: &str) -> Result<Vec<Value>, String> {
    let range = day_bounds(date)?;
    let mut out = Vec::new();
    daily_runs(conn, range, &mut out)?;
    dream_runs(conn, range, &mut out)?;
    memory_changes(conn, range, &mut out)?;
    recalls(conn, range, &mut out)?;
    // 调用记录表由 MCP 服务建，还没人接入过时可能没有
    let _ = mcp_calls(conn, range, &mut out);
    reports(conn, range, &mut out)?;
    proactive_runs(conn, range, &mut out)?;
    out.sort_by(|a, b| b["time"].as_i64().cmp(&a["time"].as_i64()));
    out.truncate(200);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::{self, MemoryItem};

    #[test]
    fn groups_background_work_by_hour() {
        let path = std::env::temp_dir().join(format!("mnemo-activity-{}.db", crate::retrieval::journal::new_id("t")));
        let conn = crate::retrieval::journal::open_at(&path).unwrap();
        store::ensure_schema(&conn).unwrap();
        let today = store::today();
        let (from, _) = day_bounds(&today).unwrap();
        let t = from + 10 * HOUR + 60_000;
        for title in ["上限 100", "返回 422"] {
            let m = MemoryItem { owner: "mnemo".into(), writer: "agent:claude-code".into(), kind: "project".into(), title: title.into(), description: "说明".into(), trust: 0.7, ..Default::default() };
            store::insert(&conn, m, "agent:claude-code").unwrap();
        }
        let first: String = conn.query_row("SELECT memory_id FROM memory_item LIMIT 1", [], |r| r.get(0)).unwrap();
        crate::memory::hygiene::archive(&conn, &first, "unused_180d", "hygiene").unwrap();
        conn.execute("UPDATE memory_version SET created_at = ?1", [t]).unwrap();
        conn.execute("INSERT INTO daily_run VALUES ('ext_1', ?1, 'manual', 4, 2, 3, 'm', 1, 1, 'ok', NULL, ?2)", params![today, t + 1000]).unwrap();
        for i in 0..3 {
            conn.execute("INSERT INTO recall_log VALUES (?1, 'claude', 's', '/p', '购物车上限多少', '[{\"id\":\"m_1\"}]', 100, 5, 'ok', NULL, ?2)", params![format!("r{i}"), t + i * 1000]).unwrap();
        }
        conn.execute("INSERT INTO mcp_connection (conn_id, client_name, started_at) VALUES ('c1', 'codex', ?1)", [t]).unwrap();
        for (i, tool) in ["memory_search", "memory_search", "memory_get"].iter().enumerate() {
            conn.execute(
                "INSERT INTO tool_call (call_id, conn_id, tool, params_json, status, created_at) VALUES (?1, 'c1', ?2, '{\"queries\":[\"购物车上限\",\"cart limit\"]}', 'ok', ?3)",
                params![format!("t{i}"), tool, t + i as i64],
            )
            .unwrap();
        }
        let ev = background(&conn, &today).unwrap();
        let titles: Vec<&str> = ev.iter().map(|e| e["title"].as_str().unwrap()).collect();
        assert!(titles.contains(&"Claude Code 写入了 2 条记忆"), "{titles:?}");
        assert!(titles.contains(&"自动清理：归档 1 条长期没用的记忆"), "{titles:?}");
        assert!(titles.contains(&"整理每日笔记（手动）"));
        assert!(titles.contains(&"自动召回：给 Claude Code 注入记忆 3 次"));
        assert!(titles.contains(&"Codex 通过 MCP 调用智忆 3 次"));
        let mcp = ev.iter().find(|e| e["kind"] == "mcp").unwrap();
        assert!(mcp["detail"].as_str().unwrap().contains("检索记忆 2 次"));
        assert!(mcp["detail"].as_str().unwrap().contains("「购物车上限」「cart limit」"));
        // 新的在前
        assert!(ev.windows(2).all(|w| w[0]["time"].as_i64() >= w[1]["time"].as_i64()));
        assert!(background(&conn, "2020-01-01").unwrap().is_empty());
        drop(conn);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dream_statuses_and_rest_writes() {
        let conn = store::test_conn();
        let today = store::today();
        let range = day_bounds(&today).unwrap();
        let t = range.0 + 8 * HOUR;
        for (id, st) in [("dr_c", "canceled"), ("dr_p", "paused"), ("dr_r", "rolled_back"), ("dr_ok", "completed")] {
            conn.execute("INSERT INTO dream_run (dream_id, trigger_kind, status, phase, started_at) VALUES (?1, 'manual', ?2, 'wiki', ?3)", params![id, st, t]).unwrap();
        }
        let mut out = Vec::new();
        dream_runs(&conn, range, &mut out).unwrap();
        let statuses: Vec<&str> = out.iter().map(|e| e["status"].as_str().unwrap()).collect();
        assert_eq!(statuses.iter().filter(|s| **s == "warning").count(), 3, "{out:?}");
        assert_eq!(statuses.iter().filter(|s| **s == "ok").count(), 1);
        // REST 写入（actor = rest:客户端）也要出现在动态里
        let m = MemoryItem { owner: "mnemo".into(), writer: "rest:n8n".into(), kind: "project".into(), title: "从 n8n 写入".into(), description: "d".into(), trust: 0.7, ..Default::default() };
        store::insert(&conn, m, "rest:n8n").unwrap();
        conn.execute("UPDATE memory_version SET created_at = ?1", [t]).unwrap();
        let mut out = Vec::new();
        memory_changes(&conn, range, &mut out).unwrap();
        assert!(out.iter().any(|e| e["title"].as_str().unwrap_or_default().contains("HTTP API（n8n）")), "{out:?}");
    }

    #[test]
    fn feed_lists_searches_and_remembered() {
        let path = std::env::temp_dir().join(format!("mnemo-feed-{}.db", crate::retrieval::journal::new_id("t")));
        let conn = crate::retrieval::journal::open_at(&path).unwrap();
        store::ensure_schema(&conn).unwrap();
        let today = store::today();
        let range = day_bounds(&today).unwrap();
        let t = range.0 + 9 * HOUR;
        let m = MemoryItem { owner: "mnemo".into(), writer: "model:deepseek".into(), kind: "project".into(), title: "refresh token 14 天".into(), description: "安全组要求不超过 14 天".into(), trust: 0.7, ..Default::default() };
        store::insert(&conn, m, "model:deepseek").unwrap();
        conn.execute("UPDATE memory_version SET created_at = ?1", [t]).unwrap();
        conn.execute("INSERT INTO mcp_connection (conn_id, client_name, started_at) VALUES ('c1', 'codex', ?1)", [t]).unwrap();
        // 两次连着的搜索并成一条；隔了 10 分钟的另起一条
        for (i, (q, at)) in [("JWT 有效期", t), ("token expiry", t + 60_000), ("退款状态", t + 11 * 60_000)].iter().enumerate() {
            conn.execute(
                "INSERT INTO tool_call (call_id, conn_id, tool, params_json, status, created_at) VALUES (?1, 'c1', 'memory_search', ?2, 'ok', ?3)",
                params![format!("t{i}"), json!({ "query": q }).to_string(), at],
            )
            .unwrap();
            let found = if i == 2 { json!({ "memories": 0, "notes": 0, "history": 0 }) } else { json!({ "memories": 2, "notes": 1, "history": 0 }) };
            conn.execute(
                "INSERT INTO search_record (search_id, call_id, query, models_used_json, result_count, created_at) VALUES (?1, ?2, ?3, ?4, 3, ?5)",
                params![format!("s{i}"), format!("t{i}"), q, found.to_string(), at],
            )
            .unwrap();
        }
        let mut out = Vec::new();
        searches(&conn, range, &mut out).unwrap();
        remembered(&conn, range, &mut out).unwrap();
        let titles: Vec<&str> = out.iter().map(|e| e["title"].as_str().unwrap()).collect();
        assert!(titles.contains(&"搜索「JWT 有效期」「token expiry」"), "{titles:?}");
        assert!(titles.contains(&"搜索「退款状态」"));
        assert!(titles.contains(&"记下：refresh token 14 天"));
        let first = out.iter().find(|e| e["title"] == "搜索「JWT 有效期」「token expiry」").unwrap();
        assert_eq!(first["detail"], "找到 4 条记忆、2 段笔记");
        assert_eq!(first["agentName"], "Codex");
        assert_eq!(out.iter().find(|e| e["title"] == "搜索「退款状态」").unwrap()["detail"], "没找到相关内容");
        assert_eq!(out.iter().find(|e| e["kind"] == "memory").unwrap()["agentName"], "从对话提取");
        drop(conn);
        let _ = std::fs::remove_file(&path);
    }
}
