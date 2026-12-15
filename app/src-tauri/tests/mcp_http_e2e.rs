//! 端到端：HTTP 方式的 MCP 服务（Streamable HTTP）。全部在临时 HOME 里进行。
//! 开启 → 认证（无 Token / 错 Token / 对的 Token）→ 会话（initialize 发 Mcp-Session-Id、缺 / 错会话号）→
//! 工具调用细节三档（none / summary / full）→ 通知回 202 → 跨站请求 → 结束会话 → 改端口 → 关闭。

use std::net::TcpListener;
use std::path::Path;

use serde_json::{json, Value};

fn line(v: Value) -> String {
    format!("{v}\n")
}

fn write_session(home: &Path, project: &Path) {
    let cwd = project.to_string_lossy().into_owned();
    let dir = home.join(".claude/projects").join(cwd.replace(['/', '.'], "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let body = [
        line(json!({ "type": "user", "sessionId": "s1", "cwd": cwd, "uuid": "u1", "timestamp": "2026-11-20T10:00:00Z",
            "message": { "role": "user", "content": "修复登录接口跨域 Cookie 丢失" } })),
        line(json!({ "type": "assistant", "sessionId": "s1", "cwd": cwd, "uuid": "a1", "timestamp": "2026-11-20T10:01:00Z",
            "message": { "id": "m1", "role": "assistant", "model": "claude-test", "content": [
                { "type": "tool_use", "id": "tu1", "name": "Bash", "input": { "command": "grep -rn SameSite src/" } } ] } })),
        line(json!({ "type": "user", "sessionId": "s1", "cwd": cwd, "uuid": "r1", "timestamp": "2026-11-20T10:01:10Z",
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "tu1", "content": "src/auth.rs:12: same_site(Lax) 工具输出独有词" }] } })),
        line(json!({ "type": "assistant", "sessionId": "s1", "cwd": cwd, "uuid": "a2", "timestamp": "2026-11-20T10:02:00Z",
            "message": { "id": "m2", "role": "assistant", "model": "claude-test", "content": [
                { "type": "text", "text": "已修复：Cookie 设置 SameSite=None 并加 Secure，跨域登录恢复正常" } ] } })),
    ]
    .concat();
    std::fs::write(dir.join("s1.jsonl"), body).unwrap();
    // 两段无关的会话（只有一段时 BM25 的 IDF 接近 0，不像真实数据）
    for (id, ask, reply) in [("s2", "季度汇报 PPT 配色", "主色深蓝，强调色橙色"), ("s3", "整理周报模板", "按项目分节，每节写进展和风险")] {
        let body = [
            line(json!({ "type": "user", "sessionId": id, "cwd": cwd, "uuid": format!("{id}u"), "timestamp": "2026-11-21T10:00:00Z", "message": { "role": "user", "content": ask } })),
            line(json!({ "type": "assistant", "sessionId": id, "cwd": cwd, "uuid": format!("{id}a"), "timestamp": "2026-11-21T10:01:00Z",
                "message": { "id": format!("m{id}"), "role": "assistant", "model": "claude-test", "content": [{ "type": "text", "text": reply }] } })),
        ]
        .concat();
        std::fs::write(dir.join(format!("{id}.jsonl")), body).unwrap();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Resp {
    status: u16,
    session: Option<String>,
    body: Value,
}

fn post(port: u16, token: Option<&str>, session: Option<&str>, origin: Option<&str>, body: Value) -> Resp {
    let mut req = ureq::post(&format!("http://127.0.0.1:{port}/mcp")).set("Accept", "application/json, text/event-stream");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    if let Some(s) = session {
        req = req.set("Mcp-Session-Id", s);
    }
    if let Some(o) = origin {
        req = req.set("Origin", o);
    }
    let r = match req.send_json(body) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("请求失败：{e}"),
    };
    let status = r.status();
    let session = r.header("mcp-session-id").map(str::to_string);
    let text = r.into_string().unwrap_or_default();
    Resp { status, session, body: serde_json::from_str(&text).unwrap_or(Value::Null) }
}

fn call(port: u16, token: &str, session: &str, id: i64, tool: &str, args: Value) -> Value {
    let r = post(port, Some(token), Some(session), None, json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": args } }));
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(r.body["result"]["content"][0]["text"].as_str().unwrap_or("null")).unwrap_or(Value::Null)
}

fn wait_until(mut ok: impl FnMut() -> bool) {
    for _ in 0..60 {
        if ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("等待超时");
}

#[test]
fn mcp_over_http_end_to_end() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let project = home.join("work/web");
    std::fs::create_dir_all(&project).unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    std::env::remove_var("CODEX_HOME");
    write_session(&home, &project);
    let status = mnemo_lib::retrieval::index::sync(&|_| {});
    assert_eq!(status.segments, 3, "{status:?}");

    use mnemo_lib::retrieval::{http, service};
    use mnemo_lib::settings;

    // ── 1. 默认关闭 ──
    http::apply();
    assert!(!http::status().running);

    // ── 2. 开启（默认要求认证）──
    let port = free_port();
    let mut s = settings::load();
    s.retrieval.mcp.http_enabled = true;
    s.retrieval.mcp.port = port;
    settings::save(s).unwrap();
    http::apply();
    let st = http::status();
    assert!(st.running, "{st:?}");
    assert_eq!(st.bind.as_deref(), Some(format!("127.0.0.1:{port}").as_str()));
    let token = service::token();
    assert!(token.starts_with("mnemo_") && token.len() > 40);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.join(".mnemo/mcp-token")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "Token 文件只有本人可读");
    }

    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "http-e2e", "version": "1" } } });
    assert_eq!(post(port, None, None, None, init.clone()).status, 401, "没带 Token");
    assert_eq!(post(port, Some("mnemo_wrong"), None, None, init.clone()).status, 401, "Token 不对");

    // ── 3. 会话 ──
    let r = post(port, Some(&token), None, None, init.clone());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["result"]["serverInfo"]["name"], "mnemo");
    let session = r.session.expect("initialize 要返回 Mcp-Session-Id");
    assert_eq!(post(port, Some(&token), Some(&session), None, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).status, 202);
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    assert_eq!(post(port, Some(&token), None, None, list.clone()).status, 400, "缺会话号");
    assert_eq!(post(port, Some(&token), Some("nope"), None, list.clone()).status, 404, "会话号不存在");
    let tools = post(port, Some(&token), Some(&session), None, list).body;
    let search_schema = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "history_session_search").unwrap().clone();
    assert!(search_schema["inputSchema"]["properties"]["tool_calls"].is_object());
    assert_eq!(http::status().sessions, 1);

    // ── 4. 工具调用细节：默认不给 ──
    let cwd = project.to_string_lossy().into_owned();
    let none = call(port, &token, &session, 3, "history_session_search", json!({ "query": "跨域 Cookie", "cwd": cwd }));
    let hit = &none["results"][0];
    assert!(hit["target_id"].as_str().unwrap_or_else(|| panic!("{none}")).starts_with("seg_"), "{none}");
    assert!(hit.get("tool_calls").is_none() && hit.get("tool_output").is_none(), "默认不要工具细节：{hit}");
    assert!(hit["why"].as_str().unwrap().contains("本项目"), "cwd 参数给本项目加权：{hit}");
    let trace = none["trace_id"].as_str().unwrap().to_string();
    let target = hit["target_id"].as_str().unwrap().to_string();

    let summary = call(port, &token, &session, 4, "history_session_search", json!({ "query": "跨域 Cookie", "trace_id": trace, "tool_calls": "summary" }));
    let calls = &summary["results"][0]["tool_calls"];
    assert_eq!(calls[0]["tool"], "Bash", "{summary}");
    assert_eq!(calls[0]["status"], "success");
    assert!(summary["results"][0].get("tool_output").is_none());

    let full = call(port, &token, &session, 5, "history_session_search", json!({ "query": "跨域 Cookie", "trace_id": trace, "tool_calls": "full" }));
    assert!(full["results"][0]["tool_output"].as_str().unwrap_or_else(|| panic!("{full}")).contains("工具输出独有词"), "{full}");

    let bad = post(port, Some(&token), Some(&session), None, json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "history_session_search", "arguments": { "query": "x", "tool_calls": "all" } } }));
    assert_eq!(bad.body["result"]["isError"], true, "非法取值要报错：{}", bad.body);

    let ins_none = call(port, &token, &session, 7, "history_session_inspect", json!({ "target_id": target, "trace_id": trace, "include_raw": true }));
    assert!(ins_none.get("actions").is_none(), "{ins_none}");
    let raw_text = ins_none["raw"].to_string();
    assert!(!raw_text.contains("[调用") && !raw_text.contains("工具输出独有词"), "原始消息也不带工具调用：{raw_text}");
    assert!(raw_text.contains("SameSite=None"));
    let ins_sum = call(port, &token, &session, 8, "history_session_inspect", json!({ "target_id": target, "trace_id": trace, "include_raw": true, "tool_calls": "summary" }));
    assert_eq!(ins_sum["actions"][0]["tool"], "Bash");
    let sum_raw = ins_sum["raw"].to_string();
    assert!(sum_raw.contains("[调用 Bash]") && !sum_raw.contains("工具输出独有词"), "{sum_raw}");
    let ins_full = call(port, &token, &session, 9, "history_session_inspect", json!({ "target_id": target, "trace_id": trace, "include_raw": true, "tool_calls": "full" }));
    assert!(ins_full["raw"].to_string().contains("工具输出独有词"));

    // 设置里改默认档位
    let mut s = settings::load();
    s.retrieval.mcp.tool_calls_default = "summary".into();
    settings::save(s).unwrap();
    let by_default = call(port, &token, &session, 10, "history_session_search", json!({ "query": "跨域 Cookie", "trace_id": trace }));
    assert!(by_default["results"][0]["tool_calls"].is_array(), "设置默认 summary：{by_default}");

    // 调用记录：一条链路、调用方是 http-e2e
    let db = rusqlite::Connection::open(home.join(".mnemo/mnemo.db")).unwrap();
    let (client, n): (String, i64) = db
        .query_row(
            "SELECT c.client_name, t.search_count FROM retrieval_trace t JOIN mcp_connection c ON c.conn_id = t.conn_id WHERE t.trace_id = ?1",
            [&trace],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(client, "http-e2e");
    assert_eq!(n, 4);

    // ── 5. 跨站请求：开着认证时 Token 说了算；关掉认证后拒绝非本机来源 ──
    let mut s = settings::load();
    s.retrieval.mcp.auth_enabled = false;
    settings::save(s).unwrap();
    assert_eq!(post(port, None, None, Some("https://evil.example"), init.clone()).status, 403);
    let local = post(port, None, None, Some("http://localhost:6274"), init.clone());
    assert_eq!(local.status, 200, "本机页面（如 MCP Inspector）可以：{}", local.body);
    let no_auth_session = local.session.unwrap();

    // ── 6. 结束会话 ──
    let del = ureq::delete(&format!("http://127.0.0.1:{port}/mcp")).set("Mcp-Session-Id", &session).set("Authorization", &format!("Bearer {token}")).call().unwrap();
    assert_eq!(del.status(), 200);
    let ended: Option<i64> = db
        .query_row("SELECT c.ended_at FROM retrieval_trace t JOIN mcp_connection c ON c.conn_id = t.conn_id WHERE t.trace_id = ?1", [&trace], |r| r.get(0))
        .unwrap();
    assert!(ended.is_some(), "删除会话 = 连接结束");
    assert_eq!(post(port, None, Some(&session), None, json!({ "jsonrpc": "2.0", "id": 11, "method": "ping" })).status, 404);
    let get = ureq::get(&format!("http://127.0.0.1:{port}/mcp")).call();
    assert!(matches!(get, Err(ureq::Error::Status(405, _))), "不提供 SSE");

    // ── 7. 重新生成 Token：旧的立即失效 ──
    let mut s = settings::load();
    s.retrieval.mcp.auth_enabled = true;
    settings::save(s).unwrap();
    let fresh = service::regenerate_token().unwrap();
    assert_ne!(fresh, token);
    assert_eq!(post(port, Some(&token), Some(&no_auth_session), None, json!({ "jsonrpc": "2.0", "id": 12, "method": "ping" })).status, 401);
    assert_eq!(post(port, Some(&fresh), Some(&no_auth_session), None, json!({ "jsonrpc": "2.0", "id": 13, "method": "ping" })).status, 200);

    // ── 8. 允许局域网时强制认证 ──
    let mut s = settings::load();
    s.retrieval.mcp.allow_lan = true;
    s.retrieval.mcp.auth_enabled = false;
    let saved = settings::save(s).unwrap();
    assert!(saved.retrieval.mcp.auth_enabled, "允许局域网就必须认证");

    // ── 9. 换端口：旧端口停止监听，新端口可用 ──
    let port2 = free_port();
    let mut s = settings::load();
    s.retrieval.mcp.allow_lan = false;
    s.retrieval.mcp.port = port2;
    settings::save(s).unwrap();
    http::apply();
    assert_eq!(http::status().port, Some(port2));
    assert_eq!(post(port2, Some(&fresh), None, None, init.clone()).status, 200);
    wait_until(|| std::net::TcpStream::connect(("127.0.0.1", port)).is_err());

    // ── 10. 关闭 ──
    let mut s = settings::load();
    s.retrieval.mcp.http_enabled = false;
    settings::save(s).unwrap();
    http::apply();
    assert!(!http::status().running);
    wait_until(|| std::net::TcpStream::connect(("127.0.0.1", port2)).is_err());
}
