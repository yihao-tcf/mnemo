//! 回声防护（08 第五节第 4 小节，Memory Echo）：Agent 在一次会话里被注入或召回了某条记忆，又把同样的意思写回来，
//! 不算独立佐证。
//!
//! 「这次会话看过的记忆」按顺序找，前两步找到就停，第三步总是加上：
//! 1. 写入带了 `caller_session_id`：同会话的 MCP 调用（`tool_call`）和钩子注入（`recall_log`）；
//! 2. 没带：同一个 MCP 连接（`conn_id`）最近 2 小时的调用——`memory_search` 的结果、`memory_get` / `memory_explain` 的 ID、
//!    `wiki_read` 读过的页面的来源；
//! 3. 钩子注入：同一个 Agent、同一个项目目录（`cwd` 在 `project_dir` 之下）最近 2 小时的 `recall_log`。
//!
//! 看过的记忆再按观察依据扩一层（看了观察等于看了它的依据，反之亦然）。写入内容和其中任意一条相似度 ≥ 0.6 就算回声。
//! 宁可多判：误判只是少加一次分，漏判会让旧说法越滚越大。

use std::collections::HashSet;

use rusqlite::{params, Connection};
use serde_json::Value;

use super::store::{self, MemoryItem};
use crate::retrieval::{journal, text};

pub const WINDOW_MS: i64 = 2 * 3600 * 1000;
/// 同会话（显式会话 ID）往回看多久
const SESSION_WINDOW_MS: i64 = 24 * 3600 * 1000;
pub const SIMILAR: f64 = 0.6;
/// 看过的记忆最多比对多少条
const MAX_SEEN: usize = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct Echo {
    /// 回声来自哪条看过的记忆
    pub of: String,
    /// session / conn / hook
    pub via: &'static str,
    pub similarity: f64,
}

/// 写入方上下文
#[derive(Debug, Clone, Default)]
pub struct Ctx<'a> {
    pub session: Option<&'a str>,
    pub conn_id: Option<&'a str>,
    pub agent: Option<&'a str>,
    pub project_dir: Option<&'a str>,
}

impl<'a> Ctx<'a> {
    pub fn of(m: &'a MemoryItem) -> Self {
        Ctx { session: m.caller_session_id.as_deref(), conn_id: m.conn_id.as_deref(), agent: m.agent.as_deref(), project_dir: m.project_dir.as_deref() }
    }
}

fn push(out: &mut Vec<String>, id: &str) {
    if id.starts_with("m_") && !out.iter().any(|x| x == id) {
        out.push(id.to_string());
    }
}

/// 一批 MCP 调用里看过的记忆
fn ids_of_calls(conn: &Connection, calls: &[(String, String, Option<String>)], out: &mut Vec<String>) {
    for (call_id, tool, p) in calls {
        match tool.as_str() {
            // memory_search 的结果；wiki_read 按问题搜页时记下的页面引用（`mcp_tools::record_wiki_search`）
            "memory_search" | "wiki_read" if tool == "memory_search" || has_search(conn, call_id) => {
                let ids: Vec<String> = conn
                    .prepare_cached(
                        "SELECT sr.target_id FROM search_result sr JOIN search_record r ON r.search_id = sr.search_id
                         WHERE r.call_id = ?1 AND sr.target_type = 'memory' ORDER BY sr.rank LIMIT 10",
                    )
                    .and_then(|mut s| s.query_map([call_id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
                    .unwrap_or_default();
                ids.iter().for_each(|i| push(out, i));
            }
            "memory_get" | "memory_explain" => {
                super::usage::ids_in_params(p.as_deref().unwrap_or("{}")).iter().for_each(|i| push(out, i));
            }
            "wiki_read" => {
                let v: Value = p.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
                if let Some(topic) = v["topic"].as_str().filter(|t| !t.trim().is_empty()) {
                    let sources: Vec<String> = conn
                        .prepare_cached("SELECT sources_json FROM wiki_page WHERE title = ?1 COLLATE NOCASE OR slug = ?1 LIMIT 3")
                        .and_then(|mut s| s.query_map([topic.trim()], |r| r.get::<_, Option<String>>(0)).map(|rows| rows.flatten().flatten().collect()))
                        .unwrap_or_default();
                    for s in sources {
                        let ids: Vec<String> = serde_json::from_str(&s).unwrap_or_default();
                        ids.iter().for_each(|i| push(out, i));
                    }
                }
            }
            _ => {}
        }
    }
}

fn has_search(conn: &Connection, call_id: &str) -> bool {
    conn.prepare_cached("SELECT 1 FROM search_record WHERE call_id = ?1 LIMIT 1").and_then(|mut s| s.exists([call_id])).unwrap_or(false)
}

fn hits_of(json: Option<String>, out: &mut Vec<String>) {
    let hits: Vec<Value> = json.and_then(|h| serde_json::from_str(&h).ok()).unwrap_or_default();
    for h in hits {
        if let Some(id) = h["id"].as_str() {
            push(out, id);
        }
    }
}

fn calls(conn: &Connection, sql: &str, key: &str, since: i64) -> Vec<(String, String, Option<String>)> {
    conn.prepare_cached(sql)
        .and_then(|mut s| s.query_map(params![key, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default()
}

/// 这次会话看过的记忆和找到它们的途径
pub fn seen(conn: &Connection, ctx: &Ctx, now: i64) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let add = |ids: Vec<String>, via: &'static str, out: &mut Vec<(String, &'static str)>| {
        for id in ids {
            if !out.iter().any(|(x, _)| *x == id) {
                out.push((id, via));
            }
        }
    };
    let mut found = false;
    if let Some(sid) = ctx.session.filter(|s| !s.trim().is_empty()) {
        let mut ids = Vec::new();
        let cs = calls(conn, "SELECT call_id, tool, params_json FROM tool_call WHERE caller_session_id = ?1 AND status = 'ok' AND created_at >= ?2 ORDER BY created_at DESC LIMIT 200", sid, now - SESSION_WINDOW_MS);
        ids_of_calls(conn, &cs, &mut ids);
        let logs: Vec<Option<String>> = conn
            .prepare_cached("SELECT hits_json FROM recall_log WHERE session_id = ?1 AND status IN ('ok', 'start') AND created_at >= ?2 ORDER BY created_at DESC LIMIT 200")
            .and_then(|mut s| s.query_map(params![sid, now - SESSION_WINDOW_MS], |r| r.get(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        for h in logs {
            hits_of(h, &mut ids);
        }
        found = !ids.is_empty();
        add(ids, "session", &mut out);
    }
    if !found {
        if let Some(cid) = ctx.conn_id.filter(|s| !s.trim().is_empty()) {
            let mut ids = Vec::new();
            let cs = calls(conn, "SELECT call_id, tool, params_json FROM tool_call WHERE conn_id = ?1 AND status = 'ok' AND created_at >= ?2 ORDER BY created_at DESC LIMIT 200", cid, now - WINDOW_MS);
            ids_of_calls(conn, &cs, &mut ids);
            add(ids, "conn", &mut out);
        }
    }
    // 钩子注入：宿主的会话 ID 和 MCP 连接对不上，按 Agent + 目录 + 时间窗匹配
    if let Some(agent) = ctx.agent.filter(|a| !a.is_empty()) {
        let rows: Vec<(Option<String>, Option<String>)> = conn
            .prepare_cached("SELECT cwd, hits_json FROM recall_log WHERE agent = ?1 AND status IN ('ok', 'start') AND created_at >= ?2 ORDER BY created_at DESC LIMIT 200")
            .and_then(|mut s| s.query_map(params![agent, now - WINDOW_MS], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        let norm = |p: &str| p.trim_end_matches('/').to_string();
        let mut ids = Vec::new();
        for (cwd, hits) in rows {
            let same_dir = match (ctx.project_dir, cwd.as_deref()) {
                (Some(p), Some(c)) => {
                    let (p, c) = (norm(p), norm(c));
                    c == p || c.starts_with(&format!("{p}/")) || p.starts_with(&format!("{c}/"))
                }
                // 写的是全局记忆（没有项目）：同一个 Agent 的注入都算
                (None, _) => true,
                (Some(_), None) => false,
            };
            if same_dir {
                hits_of(hits, &mut ids);
            }
        }
        add(ids, "hook", &mut out);
    }
    // 看了观察 = 看了它的依据；看了依据 = 也知道它所属的观察
    let base: Vec<(String, &'static str)> = out.clone();
    for (id, via) in base {
        let rel: Vec<String> = conn
            .prepare_cached("SELECT memory_id FROM observation_evidence WHERE obs_id = ?1 UNION SELECT obs_id FROM observation_evidence WHERE memory_id = ?1")
            .and_then(|mut s| s.query_map([&id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        add(rel, via, &mut out);
    }
    out.truncate(MAX_SEEN);
    out
}

/// 要写入的这条是不是回声：和看过的某条相似度 ≥ 0.6（返回最相似的那条）
pub fn detect(conn: &Connection, item: &MemoryItem, ctx: &Ctx) -> Option<Echo> {
    detect_at(conn, item, ctx, journal::now_ms())
}

pub fn detect_at(conn: &Connection, item: &MemoryItem, ctx: &Ctx, now: i64) -> Option<Echo> {
    let seen = seen(conn, ctx, now);
    if seen.is_empty() {
        return None;
    }
    let a = text::token_set(&format!("{} {}", item.title, item.description));
    let mut best: Option<Echo> = None;
    for (id, via) in seen {
        if id == item.memory_id {
            continue;
        }
        let Ok(Some(m)) = store::get(conn, &id) else { continue };
        let j = text::jaccard(&a, &text::token_set(&format!("{} {}", m.title, m.description)));
        if j >= SIMILAR && best.as_ref().is_none_or(|b| j > b.similarity) {
            best = Some(Echo { of: id, via, similarity: j });
        }
    }
    best
}

/// 这条旧记忆是否在本次会话看过的集合里（佐证时用：同一结论被写回来）
pub fn saw(conn: &Connection, ctx: &Ctx, id: &str) -> Option<&'static str> {
    seen(conn, ctx, journal::now_ms()).into_iter().find(|(x, _)| x == id).map(|(_, via)| via)
}

/// 记下：这条新写入的记忆是哪条看过的记忆的回声（观察整合挂依据时，回声不加证据数）
pub fn record(conn: &Connection, memory_id: &str, e: &Echo) {
    let _ = conn.execute(
        "INSERT OR REPLACE INTO memory_echo (memory_id, echo_of, via, similarity, detected_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![memory_id, e.of, e.via, e.similarity, journal::now_ms()],
    );
}

/// 这条记忆是不是某些记忆的回声（观察整合用：`targets` 是观察和它的依据）
pub fn is_echo_of_any(conn: &Connection, memory_id: &str, targets: &HashSet<String>) -> bool {
    let of: Vec<String> = conn
        .prepare_cached("SELECT echo_of FROM memory_echo WHERE memory_id = ?1")
        .and_then(|mut s| s.query_map([memory_id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    of.iter().any(|x| targets.contains(x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::test_conn;
    use serde_json::json;

    fn mk(conn: &Connection, title: &str, desc: &str) -> MemoryItem {
        store::insert(conn, MemoryItem { owner: "mnemo".into(), writer: "agent:claude".into(), kind: "pitfall".into(), title: title.into(), description: desc.into(), project_dir: Some("/w/app".into()), trust: 0.7, ..Default::default() }, "t").unwrap()
    }

    fn probe(title: &str, desc: &str) -> MemoryItem {
        MemoryItem { owner: "mnemo".into(), writer: "agent:codex".into(), kind: "pitfall".into(), title: title.into(), description: desc.into(), agent: Some("codex".into()), project_dir: Some("/w/app".into()), ..Default::default() }
    }

    fn mcp_call(conn: &Connection, conn_id: &str, tool: &str, params: &Value, session: Option<&str>, at: i64) -> String {
        let call = journal::new_id("c_");
        conn.execute(
            "INSERT INTO tool_call (call_id, conn_id, trace_id, tool, params_json, status, caller_session_id, created_at) VALUES (?1, ?2, 't', ?3, ?4, 'ok', ?5, ?6)",
            params![call, conn_id, tool, params.to_string(), session, at],
        )
        .unwrap();
        call
    }

    #[test]
    fn echo_via_session_conn_and_hook() {
        let conn = test_conn();
        let now = journal::now_ms();
        let old = mk(&conn, "构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider");
        let p = probe("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider 才行");
        // 什么都没看过：不是回声
        assert!(detect_at(&conn, &p, &Ctx::of(&p), now).is_none());
        // 1. 同会话 memory_get 过
        mcp_call(&conn, "k_1", "memory_get", &json!({ "ids": [old.memory_id] }), Some("sess-1"), now - 60_000);
        let mut s = p.clone();
        s.caller_session_id = Some("sess-1".into());
        assert_eq!(detect_at(&conn, &s, &Ctx::of(&s), now).map(|e| (e.of, e.via)), Some((old.memory_id.clone(), "session")));
        // 2. 没带会话：同一连接 2 小时内搜到过
        let call = mcp_call(&conn, "k_2", "memory_search", &json!({ "query": "构建报错" }), None, now - 30 * 60_000);
        conn.execute("INSERT INTO search_record (search_id, call_id, trace_id, query, created_at) VALUES ('s_1', ?1, 't', '构建报错', ?2)", params![call, now]).unwrap();
        conn.execute("INSERT INTO search_result (search_id, rank, target_type, target_id) VALUES ('s_1', 0, 'memory', ?1)", [&old.memory_id]).unwrap();
        let mut c = p.clone();
        c.agent = None;
        c.conn_id = Some("k_2".into());
        assert_eq!(detect_at(&conn, &c, &Ctx::of(&c), now).map(|e| e.via), Some("conn"));
        // 超过 2 小时的不算
        assert!(detect_at(&conn, &c, &Ctx::of(&c), now + 3 * 3600_000).is_none());
        // 3. 钩子：同 Agent、同项目目录（子目录也算）2 小时内注入过
        store::log_recall(&conn, "codex", Some("host-9"), Some("/w/app/src"), "怎么修构建", &json!([{ "id": old.memory_id }]), 100, 1, "ok", None);
        assert_eq!(detect_at(&conn, &p, &Ctx::of(&p), journal::now_ms()).map(|e| e.via), Some("hook"));
        // 别的项目不算
        let mut other = p.clone();
        other.project_dir = Some("/w/other".into());
        assert!(detect_at(&conn, &other, &Ctx::of(&other), journal::now_ms()).is_none());
        // 内容不像的不算
        let unrelated = probe("登录接口超时", "重试三次");
        assert!(detect_at(&conn, &unrelated, &Ctx::of(&unrelated), journal::now_ms()).is_none());
    }

    #[test]
    fn observation_evidence_expands_seen() {
        let conn = test_conn();
        let now = journal::now_ms();
        let fact = mk(&conn, "部署前清 CDN 缓存", "每次发版后要手动刷新 CDN");
        conn.execute("INSERT INTO observation_evidence (obs_id, memory_id, stance, echo, added_at) VALUES ('m_00000000aa', ?1, 'support', 0, ?2)", params![fact.memory_id, now]).unwrap();
        // 看过的是观察，写回来的和它的依据一样：也是回声
        mcp_call(&conn, "k_3", "memory_get", &json!({ "ids": "m_00000000aa" }), None, now - 1000);
        let mut p = probe("部署前清 CDN 缓存", "每次发版后要手动刷新 CDN 缓存");
        p.agent = None;
        p.conn_id = Some("k_3".into());
        assert_eq!(detect_at(&conn, &p, &Ctx::of(&p), now).map(|e| e.of), Some(fact.memory_id.clone()));
        let e = detect_at(&conn, &p, &Ctx::of(&p), now).unwrap();
        record(&conn, "m_new0000001", &e);
        assert!(is_echo_of_any(&conn, "m_new0000001", &HashSet::from([fact.memory_id.clone()])));
    }
}
