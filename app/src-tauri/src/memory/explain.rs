//! memory_explain：把一条记忆从头到尾讲清楚。
//!
//! 输入是记忆 ID（`m_…`），或者一处引用：每日笔记的某一行（`daily/2026-12-03.md#L21`、`2026-12-03#L21`）、
//! Agent 原生记忆文件路径（可带 `#L行号`）。输出：
//! - 这条记忆本身：类型、显著性、状态、谁记的（来源）
//! - 可信度：现在多少、刚记下时多少，被确认（强化）过几次
//! - 第一次记下、最后一次被确认的时间
//! - 依据：会话片段（时间、会话标题、原话摘录）
//! - 取代链：它取代了谁、又被谁取代（沿链往前往后各最多 10 步）
//! - 离线核验（Dreaming）结论
//! - 记在哪：每日笔记的哪一行 / 原生记忆文件
//! - 修改历史
//!
//! 没有依据的（Agent 原生记忆文件里读到的、引用的那行没有对应记忆）照实说「没有可核对的来源」，不编。

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::recall;
use super::store::{self, MemoryItem};
use super::{notes, vault};
use crate::retrieval::text;

const CHAIN_MAX: usize = 10;

fn time_of(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn status_label(s: &str) -> &'static str {
    match s {
        "active" => "有效",
        "superseded" => "已被取代",
        "rejected" => "已标为错误",
        "invalid" | "void" => "已失效",
        _ => "其他",
    }
}

fn verify_label(s: &str) -> &'static str {
    match s {
        "verified" => "离线核验与事实一致",
        "fact_mismatch" => "离线核验发现与事实不符",
        "stale" => "离线核验发现可能已过时",
        _ => "还没核验过",
    }
}

/// 版本记录的「谁」
fn actor_label(actor: &str) -> String {
    if actor == "human" {
        "你（人工）".into()
    } else if let Some(a) = actor.strip_prefix("agent:") {
        format!("{a}（经 MCP）")
    } else if let Some(m) = actor.strip_prefix("model:") {
        format!("智忆模型（{m}）")
    } else if let Some(d) = actor.strip_prefix("dream:") {
        format!("Dreaming（{d}）")
    } else if let Some(p) = actor.strip_prefix("import:") {
        format!("从 {} 导入", recall::import_source_name(p))
    } else if let Some(a) = actor.strip_prefix("native:") {
        format!("{} 原生记忆", recall::agent_name(a))
    } else if let Some(d) = actor.strip_prefix("rollback:") {
        format!("回滚 Dreaming（{d}）")
    } else if let Some(c) = actor.strip_prefix("rest:").filter(|c| *c != "api") {
        format!("HTTP API（{c}）")
    } else {
        match actor {
            "cli" => "命令行".into(),
            "rest" | "rest:api" => "HTTP API".into(),
            "system" => "智忆".into(),
            "hygiene" => "自动清理".into(),
            "usage" => "被用到时自动恢复".into(),
            _ => actor.into(),
        }
    }
}

fn op_label(op: &str) -> &'static str {
    match op {
        "create" => "记下",
        "edit" | "update" => "修改",
        "supersede" => "被取代",
        "annotate" => "标注",
        "verify" => "离线核验",
        "fact_mismatch" => "核验为与事实不符",
        "void" => "作废",
        "restore" => "恢复",
        "rollback" => "回滚",
        "native_removed" => "原生文件里删除了",
        "archive" => "归档",
        "unarchive" => "恢复（取消归档）",
        "corroborate" => "被佐证",
        "consolidate" => "整理（Dreaming）",
        "observe" => "观察整合",
        "expire" => "到期退役",
        "anchor_check" => "规则核验",
        _ => "变更",
    }
}

/// 一行引用 → 记忆 ID；解析不了返回 None，引用的那行原文放在 `line`
struct Resolved {
    id: Option<String>,
    reference: Option<String>,
    line: Option<String>,
}

fn split_line_ref(r: &str) -> (&str, Option<usize>) {
    match r.rsplit_once("#L") {
        Some((p, n)) => (p, n.split('-').next().and_then(|x| x.parse().ok())),
        None => (r, None),
    }
}

fn resolve(conn: &Connection, input: &str) -> Result<Resolved, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("id 或 ref 不能为空".into());
    }
    let input = input.strip_prefix("claim:").unwrap_or(input);
    if input.starts_with("m_") && !input.contains('/') {
        return Ok(Resolved { id: Some(input.to_string()), reference: None, line: None });
    }
    let (path, line_no) = split_line_ref(input);
    // 每日笔记：daily/2026-12-03.md、2026-12-03.md、2026-12-03（避免把其他目录下以日期命名的原生文件误当每日笔记）
    let looks_daily = !path.contains('/') || path.starts_with("daily/");
    let date = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md");
    if looks_daily && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok() {
        let rel = notes::rel_of(date);
        let content = vault::read(&rel).ok_or_else(|| format!("{date} 没有每日笔记"))?;
        let lines: Vec<&str> = content.lines().collect();
        let Some(n) = line_no.filter(|n| *n >= 1 && *n <= lines.len()) else {
            return Err(format!("要带行号，例如 {rel}#L12（这天的笔记共 {} 行）", lines.len()));
        };
        let reference = format!("{rel}#L{n}");
        let text_line = lines[n - 1].trim().to_string();
        // 这一行或紧跟着的几行里有 claim: m_…（Verified extraction 条目）
        for l in lines.iter().skip(n - 1).take(4) {
            let l = l.trim().trim_start_matches(['-', '*']).trim();
            if let Some(id) = l.strip_prefix("claim:").or_else(|| l.strip_prefix("claim：")) {
                return Ok(Resolved { id: Some(id.trim().to_string()), reference: Some(reference), line: Some(text_line) });
            }
            if l.starts_with('[') && l != text_line.trim_start_matches(['-', '*']).trim() {
                break;
            }
        }
        // 人工写的 bullet ↔ 人工记忆
        let id: Option<String> = conn
            .query_row("SELECT memory_id FROM daily_human_line WHERE date = ?1 AND line_hash = ?2", params![date, notes::line_hash(&text_line)], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        return Ok(Resolved { id, reference: Some(reference), line: Some(text_line) });
    }
    // Wiki 页：spaces/<空间>/wiki/<页>.md#L行号（整理出的知识，本身不是记忆条目）
    if path.starts_with("spaces/") && path.contains("/wiki/") && path.ends_with(".md") && vault::is_safe_rel(path) {
        let content = vault::read(path).ok_or_else(|| format!("没有这个 Wiki 页：{path}"))?;
        let lines: Vec<&str> = content.lines().collect();
        let n = line_no.filter(|n| *n >= 1 && *n <= lines.len()).unwrap_or(1);
        return Ok(Resolved { id: None, reference: Some(format!("{path}#L{n}")), line: lines.get(n - 1).map(|l| l.trim().to_string()) });
    }
    // Agent 原生记忆文件：必须先在库里匹配到已登记的 native_path，严禁读取未登记的任意本地文件
    let esc = |s: &str| s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let trimmed_path = path.trim_start_matches('/');
    let suffix_pat = format!("%/{}", esc(trimmed_path));
    let entry_pat = format!("{}#%", esc(path));
    let suffix_entry_pat = format!("%/{}#%", esc(trimmed_path));
    let matched: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT memory_id, native_path FROM memory_item
             WHERE native_path = ?1
                OR native_path LIKE ?2 ESCAPE '\\'
                OR native_path LIKE ?3 ESCAPE '\\'
                OR native_path LIKE ?4 ESCAPE '\\'
             ORDER BY updated_at DESC LIMIT 1",
            params![path, suffix_pat, entry_pat, suffix_entry_pat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((id, db_native_path)) = matched else {
        return Err(format!("认不出这个引用：{input}（可以用记忆 ID m_…、每日笔记 daily/日期.md#L行号，或原生记忆文件路径）"));
    };
    let line = line_no.and_then(|n| {
        let raw = db_native_path.as_deref()?;
        let file = strip_entry_fragment(raw);
        crate::agent_memory::read(file)
            .ok()
            .and_then(|doc| doc.body.lines().nth(n.saturating_sub(1)).map(|l| l.trim().to_string()))
    });
    Ok(Resolved { id: Some(id), reference: Some(input.to_string()), line })
}

/// 段落里写到的记忆 ID（`[来源: m_…]`、`claim: m_…`）
fn cited_ids(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in text.match_indices("m_") {
        if i > 0 && text[..i].chars().last().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let id: String = text[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if id.len() > 4 && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// 记在每日笔记的哪一行（Verified extraction 的标题行）
fn daily_ref(conn: &Connection, id: &str) -> Option<String> {
    let date: String = conn.query_row("SELECT date FROM daily_claim WHERE memory_id = ?1 ORDER BY date DESC LIMIT 1", [id], |r| r.get(0)).optional().ok().flatten()?;
    let rel = notes::rel_of(&date);
    let content = vault::read(&rel)?;
    let lines: Vec<&str> = content.lines().collect();
    let at = lines.iter().position(|l| {
        let l = l.trim().trim_start_matches(['-', '*']).trim();
        l.strip_prefix("claim:").or_else(|| l.strip_prefix("claim：")).map(str::trim) == Some(id)
    })?;
    // 往上找条目的标题行「- [kind|salience] …」
    let head = (0..=at).rev().take(4).find(|&i| lines[i].trim().trim_start_matches(['-', '*']).trim().starts_with('[')).unwrap_or(at);
    Some(format!("{rel}#L{}", head + 1))
}

/// 去掉多条目原生记忆路径末尾的 `#<序号>`
fn strip_entry_fragment(path: &str) -> &str {
    match path.rsplit_once('#') {
        Some((base, tail)) if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => base,
        _ => path,
    }
}

/// 原生记忆文件里标题所在行
fn native_ref(m: &MemoryItem) -> Option<String> {
    let raw = m.native_path.as_deref()?;
    let path = strip_entry_fragment(raw);
    let line = crate::agent_memory::read(path)
        .ok()
        .and_then(|doc| doc.body.lines().position(|l| !m.title.is_empty() && l.contains(m.title.as_str())).map(|i| i + 1));
    Some(match line {
        Some(n) => format!("{path}#L{n}"),
        None => raw.to_string(),
    })
}

fn evidence_rows(m: &MemoryItem) -> Vec<Value> {
    let index = crate::retrieval::index::open().ok();
    m.evidence
        .iter()
        .map(|e| {
            let mut v = json!({ "session_id": e.session_id, "segment_id": e.segment_id, "message_index": e.message_index, "quote": e.excerpt.as_deref().map(|x| text::truncate_chars(x, 300)) });
            if let (Some(c), Some(seg)) = (&index, &e.segment_id) {
                if let Ok(Some((sid, t, ask))) = c
                    .query_row("SELECT session_id, COALESCE(started_at, ended_at), ask FROM segment WHERE segment_id = ?1", [seg], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<String>>(2)?))
                    })
                    .optional()
                {
                    v["session_id"] = json!(sid);
                    if let Some(t) = t {
                        v["time"] = json!(time_of(t));
                    }
                    if e.excerpt.as_deref().unwrap_or_default().is_empty() {
                        v["quote"] = json!(ask.map(|a| text::truncate_chars(&a, 300)));
                    }
                }
            }
            if let (Some(c), Some(sid)) = (&index, v["session_id"].as_str().map(str::to_string)) {
                if let Ok(Some(title)) = c.query_row("SELECT COALESCE(title, first_ask) FROM session WHERE session_id = ?1", [&sid], |r| r.get::<_, Option<String>>(0)).optional() {
                    v["session_title"] = json!(title.map(|t| text::truncate_chars(&t, 80)));
                }
            }
            v
        })
        .collect()
}

fn brief(m: &MemoryItem) -> Value {
    json!({ "id": m.memory_id, "title": m.title, "date": m.occurred_on, "status": status_label(&m.status), "source": recall::source_label(m) })
}

/// 取代链：它取代了谁（往前）、被谁取代（往后）
fn chains(conn: &Connection, m: &MemoryItem) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut replaced = Vec::new();
    let mut seen = vec![m.memory_id.clone()];
    let mut frontier = vec![m.memory_id.clone()];
    while !frontier.is_empty() && replaced.len() < CHAIN_MAX {
        let mut next = Vec::new();
        for id in &frontier {
            let mut stmt = conn.prepare("SELECT memory_id FROM memory_item WHERE superseded_by = ?1 ORDER BY updated_at DESC").map_err(|e| e.to_string())?;
            let ids: Vec<String> = stmt.query_map([id], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect();
            for old in ids {
                if seen.contains(&old) {
                    continue;
                }
                seen.push(old.clone());
                if let Some(o) = store::get(conn, &old)? {
                    let mut b = brief(&o);
                    b["replaced_on"] = json!(o.valid_to.map(time_of));
                    replaced.push(b);
                }
                next.push(old);
            }
        }
        frontier = next;
    }
    let mut replaced_by = Vec::new();
    let mut cur = m.superseded_by.clone();
    while let Some(id) = cur {
        if seen.contains(&id) || replaced_by.len() >= CHAIN_MAX {
            break;
        }
        seen.push(id.clone());
        match store::get(conn, &id)? {
            Some(n) => {
                replaced_by.push(brief(&n));
                cur = n.superseded_by.clone();
            }
            None => break,
        }
    }
    Ok((replaced, replaced_by))
}

/// 一条记忆的完整溯源
/// 外部调用方溯源前的目录范围检查（08 第九节）：记忆按项目目录，Wiki 按空间，每日笔记按条目的项目前缀。
/// 返回解析出的记忆 ID（是记忆时）
pub fn check_scope(conn: &Connection, input: &str, scope: &super::connector::Scope) -> Result<Option<String>, String> {
    if scope.unrestricted() {
        return Ok(None);
    }
    let r = resolve(conn, input)?;
    if let Some(id) = &r.id {
        if let Some(m) = store::get(conn, id)? {
            scope.check_item(&m)?;
        }
        return Ok(r.id);
    }
    if let Some(rf) = r.reference.as_deref() {
        let (rel, n) = split_line_ref(rf);
        let hidden = match super::wiki::parse_rel(rel) {
            Some((sp, _, _)) => !scope.sees_space(conn, Some(&sp)),
            // 范围外的调用方一律不给每日笔记原文（和 memory_search 的笔记区、memory_index 的 days 一致）：
            // 人工写的行、没有 `[Agent @ 项目]` 前缀的行按前缀判断不出来
            None if scope.caller() == super::connector::Access::Denied => true,
            None => super::notes_index::passage(conn, rel, n.unwrap_or(1) as i64).is_some_and(|p| !scope.sees_note_text(&p.text)) || r.line.as_deref().is_some_and(|l| !scope.sees_note_text(l)),
        };
        if hidden {
            return Err(format!("{rf} 属于不在智忆允许范围里的项目（设置 → 连接器 → 目录范围），不能读"));
        }
    }
    Ok(None)
}

pub fn explain(conn: &Connection, input: &str) -> Result<Value, String> {
    let r = resolve(conn, input)?;
    let Some(id) = r.id.clone() else {
        // 笔记 / Wiki：给出这一行所在的那一段，以及段里引用的记忆
        let passage = r.reference.as_deref().and_then(|rf| {
            let (rel, n) = split_line_ref(rf);
            super::notes_index::passage(conn, rel, n.unwrap_or(1) as i64)
        });
        let cited: Vec<Value> = passage
            .as_ref()
            .map(|p| cited_ids(&p.text))
            .unwrap_or_default()
            .iter()
            .filter_map(|id| store::get(conn, id).ok().flatten())
            .map(|m| brief(&m))
            .collect();
        let wiki = r.reference.as_deref().is_some_and(|rf| rf.starts_with("spaces/"));
        let explanation = match (wiki, cited.is_empty()) {
            (true, false) => "这是 Wiki 里整理出的一段，本身不是记忆条目；它引用了 cited 里的记忆，要核对来源就对这些记忆再用 memory_explain。",
            (true, true) => "这是 Wiki 里的一段，本身不是记忆条目，也没有标注引用的记忆（可能是人工写的），没有可核对的来源。",
            (false, false) => "这一行背后没有对应的记忆条目，但所在段落引用了 cited 里的记忆，可以对它们再用 memory_explain。",
            (false, true) => "这一行背后没有对应的记忆条目（不是提取出来的 Verified extraction，也不是记成记忆的人工记录），只能看到这一行原文，没有可核对的来源和取代关系。",
        };
        let mut v = json!({
            "found": false,
            "reference": r.reference,
            "line": r.line,
            "explanation": explanation,
        });
        if let Some(p) = passage {
            v["passage"] = json!({ "ref": p.reference, "title": p.heading, "date": p.date, "text": p.text });
        }
        if !cited.is_empty() {
            v["cited"] = json!(cited);
        }
        return Ok(v);
    };
    let m = store::get(conn, &id)?.ok_or_else(|| format!("没有这条记忆：{id}"))?;
    let versions = store::versions(conn, &id)?; // 新的在前
    let started = versions
        .iter()
        .rev()
        .find(|v| v["op"] == "create")
        .or_else(|| versions.last())
        .and_then(|v| v["snapshot"]["trust"].as_f64())
        .unwrap_or(m.trust);
    let confirmations = versions.iter().filter(|v| v["op"] == "annotate" && v["note"].as_str().is_some_and(|n| n.starts_with("accurate"))).count();
    let disputes = versions.iter().filter(|v| v["op"] == "annotate" && v["note"].as_str().is_some_and(|n| n.starts_with("inaccurate") || n.starts_with("outdated"))).count();
    let (replaced, replaced_by) = chains(conn, &m)?;
    let evidence = evidence_rows(&m);
    let recorded: Vec<String> = [daily_ref(conn, &id), native_ref(&m), m.day_id.as_ref().map(|d| format!("每日汇总 {d}"))].into_iter().flatten().collect();
    let history: Vec<Value> = versions
        .iter()
        .take(30)
        .rev()
        .map(|v| {
            json!({
                "time": v["createdAt"].as_i64().map(time_of),
                "op": op_label(v["op"].as_str().unwrap_or_default()),
                "by": actor_label(v["actor"].as_str().unwrap_or_default()),
                "note": v["note"].as_str().map(|n| text::truncate_chars(n, 200)),
            })
        })
        .collect();
    let no_evidence = evidence.is_empty();
    let basis = if !no_evidence {
        format!("有 {} 条会话依据", evidence.len())
    } else if m.owner == "agent_native" {
        "没有可核对的会话依据：这条是从 Agent 自己的记忆文件里读到的，只能看到文件里的原文".to_string()
    } else if let Some(p) = m.writer.strip_prefix("import:") {
        format!("没有会话依据：这条是从 {} 导出的记忆里导入的，经你勾选确认", recall::import_source_name(p))
    } else if m.owner == "human" {
        "没有会话依据：这条是你手动记下的".to_string()
    } else {
        "没有附会话依据：写入时没有带来源片段".to_string()
    };
    let current = if let (Some(_), Some(n)) = (m.archived_at, replaced_by.last()) {
        format!("已被取代并归档，现在以「{}」（{}）为准", n["title"].as_str().unwrap_or_default(), n["id"].as_str().unwrap_or_default())
    } else if let Some(at) = m.archived_at {
        format!(
            "已于 {} 归档（{}），检索默认不再返回；需要时可以在「记忆」页恢复",
            store::date_of_ms(at),
            recall::archive_reason_label(m.archive_reason.as_deref().unwrap_or_default())
        )
    } else if m.status == "active" && m.verify_status != "fact_mismatch" {
        "现在仍是有效结论".to_string()
    } else if let Some(n) = replaced_by.last() {
        format!("已被取代，现在以「{}」（{}）为准", n["title"].as_str().unwrap_or_default(), n["id"].as_str().unwrap_or_default())
    } else if m.verify_status == "fact_mismatch" {
        "离线核验发现与事实不符，不要照着用".to_string()
    } else {
        format!("状态：{}，不要照着用", status_label(&m.status))
    };
    Ok(json!({
        "found": true,
        "id": m.memory_id,
        "reference": r.reference,
        "line": r.line,
        "claim": { "title": m.title, "description": m.description, "body": text::truncate_chars(&m.body, 1500) },
        "kind": m.kind,
        "salience": m.salience,
        "status": status_label(&m.status),
        "source": recall::source_label(&m),
        "writer": actor_label(&m.writer),
        "agent": m.agent.as_deref().map(recall::agent_name),
        "project": m.project_dir,
        "occurred_on": m.occurred_on,
        "first_learned": time_of(m.created_at),
        "last_reinforced": m.last_confirmed_at.map(time_of),
        "confidence": { "now": (m.trust * 100.0).round() / 100.0, "started": (started * 100.0).round() / 100.0, "confirmations": confirmations, "disputes": disputes },
        "pending_review": m.review.as_deref() == Some("pending"),
        "basis": basis,
        "evidence": evidence,
        "replaced": replaced,
        "replaced_by": replaced_by,
        "verification": {
            "status": verify_label(&m.verify_status),
            "note": m.verify_note,
            "evidence": m.verify_evidence,
            "at": m.verified_at.map(time_of),
            "dream_id": m.verified_by_dream_id,
        },
        "recorded_in": recorded,
        "history": history,
        "usage": super::usage::to_json(&super::usage::of(conn, &m.memory_id)),
        "activation": super::forget::of(conn, &m).to_json(),
        "layer": m.layer,
        "observation": (m.layer == "observation").then(|| super::observe::detail(conn, &m)),
        "in_observations": super::observe::observations_of(conn, &m.memory_id),
        "archived": recall::archived_label(&m),
        "conclusion": current,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::Evidence;

    fn item(title: &str) -> MemoryItem {
        MemoryItem {
            owner: "mnemo".into(),
            writer: "agent:claude-code".into(),
            kind: "project".into(),
            title: title.into(),
            description: format!("{title} 的说明"),
            trust: 0.7,
            evidence: vec![Evidence { session_id: Some("claude:s1".into()), segment_id: None, message_index: None, excerpt: Some("原话：上限改成 100".into()) }],
            ..Default::default()
        }
    }

    #[test]
    fn explains_chain_confidence_and_history() {
        let conn = Connection::open_in_memory().unwrap();
        store::ensure_schema(&conn).unwrap();
        let old = store::insert(&conn, item("购物车上限 50"), "agent:claude-code").unwrap();
        let new = store::insert(&conn, item("购物车上限 100"), "agent:claude-code").unwrap();
        store::supersede(&conn, &old.memory_id, &new.memory_id, "agent:claude-code").unwrap();
        store::annotate(&conn, &new.memory_id, "accurate", "agent:codex", false, Some("照做成功")).unwrap();

        let v = explain(&conn, &new.memory_id).unwrap();
        assert_eq!(v["found"], true);
        assert_eq!(v["confidence"]["started"], 0.7);
        assert_eq!(v["confidence"]["now"], 0.75);
        assert_eq!(v["confidence"]["confirmations"], 1);
        assert!(v["last_reinforced"].as_str().is_some());
        assert_eq!(v["replaced"][0]["id"], old.memory_id.as_str());
        assert_eq!(v["replaced_by"].as_array().unwrap().len(), 0);
        assert_eq!(v["evidence"][0]["quote"], "原话：上限改成 100");
        assert_eq!(v["conclusion"], "现在仍是有效结论");
        assert!(v["history"].as_array().unwrap().len() >= 2);

        // 旧的那条：被谁取代
        let o = explain(&conn, &format!("claim:{}", old.memory_id)).unwrap();
        assert_eq!(o["replaced_by"][0]["id"], new.memory_id.as_str());
        assert!(o["conclusion"].as_str().unwrap().contains("已被取代"));

        // 归档的不能说「仍是有效结论」
        crate::memory::hygiene::archive(&conn, &new.memory_id, "unused_180d", "hygiene").unwrap();
        let a = explain(&conn, &new.memory_id).unwrap();
        assert!(a["conclusion"].as_str().unwrap().contains("归档"), "{}", a["conclusion"]);
    }

    #[test]
    fn native_memory_without_evidence_says_so() {
        let conn = Connection::open_in_memory().unwrap();
        store::ensure_schema(&conn).unwrap();
        let mut m = item("用中文回复");
        m.owner = "agent_native".into();
        m.writer = "native:claude".into();
        m.agent = Some("claude".into());
        m.evidence.clear();
        let m = store::insert(&conn, m, "native:claude").unwrap();
        let v = explain(&conn, &m.memory_id).unwrap();
        assert!(v["basis"].as_str().unwrap().contains("没有可核对的会话依据"));
        assert!(explain(&conn, "不认识的东西").is_err());
    }

    #[test]
    fn explain_blocks_arbitrary_file_read_and_wiki_traversal() {
        let conn = Connection::open_in_memory().unwrap();
        store::ensure_schema(&conn).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "TOP_SECRET_LINE\n").unwrap();
        // 未登记在 memory_item.native_path 里的任意文件即使带 #L1 也必须拒绝
        assert!(explain(&conn, &format!("{}#L1", secret.display())).is_err());
        // Wiki 路径穿越必须拒绝
        assert!(explain(&conn, "spaces/s1/wiki/../../../../../../etc/hosts.md#L1").is_err());
        assert_eq!(status_label("invalid"), "已失效");
    }
}
