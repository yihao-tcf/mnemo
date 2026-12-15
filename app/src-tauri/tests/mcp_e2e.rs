//! 端到端：真的启动 `mnemo-mcp` 程序，按 MCP 协议（stdio JSON-RPC）走一遍
//! 历史会话：检索（只走关键字）→ 改写再检索 → 查看 → 已去掉的标注工具报错 → 调用记录 → 调用方会话回填 → 索引重建。
//! 全部在临时 HOME 里进行，不碰本机真实数据。

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
}

impl Mcp {
    fn start(home: &Path, cwd: &Path) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mnemo-mcp"))
            .env("HOME", home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 mnemo-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, stdin, stdout, next: 1 }
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("回复不是 JSON：{e}：{line}"));
        assert_eq!(reply["id"], json!(id), "回复的 id 对不上：{reply}");
        reply
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        let reply = self.request("tools/call", json!({ "name": tool, "arguments": args }));
        reply["result"].clone()
    }

    fn close(mut self) {
        drop(self.stdin);
        let _ = self.child.wait();
    }
}

/// 工具返回的 JSON（在 content[0].text 里，紧凑格式）
fn payload(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap_or("null")).unwrap_or(Value::Null)
}

fn line(v: Value) -> String {
    format!("{v}\n")
}

fn user(session: &str, cwd: &str, uuid: &str, ts: &str, text: &str) -> String {
    line(json!({ "type": "user", "sessionId": session, "cwd": cwd, "uuid": uuid, "timestamp": ts, "message": { "role": "user", "content": text } }))
}

fn assistant(session: &str, cwd: &str, uuid: &str, ts: &str, content: Value) -> String {
    line(json!({
        "type": "assistant", "sessionId": session, "cwd": cwd, "uuid": uuid, "timestamp": ts,
        "message": { "id": format!("msg_{uuid}"), "role": "assistant", "model": "claude-test", "content": content }
    }))
}

fn tool_result(session: &str, cwd: &str, uuid: &str, ts: &str, tool_use_id: &str, text: &str) -> String {
    line(json!({
        "type": "user", "sessionId": session, "cwd": cwd, "uuid": uuid, "timestamp": ts,
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_use_id, "content": text }] }
    }))
}

fn write_session(home: &Path, project: &Path, id: &str, body: &str) {
    let dir = home.join(".claude/projects").join(project.to_string_lossy().replace(['/', '.'], "-"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), body).unwrap();
}

#[test]
fn mcp_history_search_inspect_end_to_end() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let project = home.join("work/auth-service");
    std::fs::create_dir_all(&project).unwrap();
    let cwd = project.to_string_lossy().into_owned();
    // 本进程里的库函数（建索引、人工复核）也用这个临时 HOME
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    std::env::remove_var("CODEX_HOME");

    // 旧会话：临时方案（之后被新会话取代）
    write_session(
        &home,
        &project,
        "s-old",
        &[
            user("s-old", &cwd, "o1", "2026-10-01T09:00:00Z", "登录接口跨域 Cookie 丢失，先怎么绕过"),
            assistant("s-old", &cwd, "o2", "2026-10-01T09:05:00Z", json!([{ "type": "text", "text": "临时方案：在网关上关闭 Cookie 的 SameSite 校验，跨域登录先能用" }])),
        ]
        .concat(),
    );
    // 新会话：正式修复 + 一段不相关的 PPT 讨论
    write_session(
        &home,
        &project,
        "s-new",
        &[
            user("s-new", &cwd, "n1", "2026-11-20T10:00:00Z", "登录接口跨域 Cookie 丢失的正式修复"),
            assistant("s-new", &cwd, "n2", "2026-11-20T10:01:00Z", json!([{ "type": "tool_use", "id": "tu1", "name": "Edit", "input": { "file_path": "src/auth.rs", "old_string": "a", "new_string": "b" } }])),
            tool_result("s-new", &cwd, "n3", "2026-11-20T10:01:30Z", "tu1", "The file src/auth.rs has been updated."),
            assistant("s-new", &cwd, "n4", "2026-11-20T10:02:00Z", json!([{ "type": "text", "text": "已修复：Cookie 设置 SameSite=None 并加上 Secure，跨域登录恢复正常，不再需要关闭网关校验" }])),
            user("s-new", &cwd, "n5", "2026-11-20T11:00:00Z", "顺便给季度汇报 PPT 定个配色"),
            assistant("s-new", &cwd, "n6", "2026-11-20T11:01:00Z", json!([{ "type": "text", "text": "主色用深蓝 #1F3A5F，强调色用橙色" }])),
        ]
        .concat(),
    );

    let status = mnemo_lib::retrieval::index::sync(&|_| {});
    assert!(status.last_error.is_none(), "{status:?}");
    assert_eq!(status.sessions, 2);
    assert_eq!(status.segments, 3, "{status:?}");

    // ── 1. 握手、工具列表：有历史会话的检索 / 查看，没有历史会话标注（2026-12-03 去掉） ──
    let mut mcp = Mcp::start(&home, &project);
    let init = mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "e2e-agent", "version": "1.0" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "mnemo");
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("history_session_search") && !instructions.contains("history_session_annotate"), "{instructions}");
    mcp.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let tools = mcp.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"history_session_search") && names.contains(&"history_session_inspect"), "{names:?}");
    assert!(!names.contains(&"history_session_annotate"), "{names:?}");

    // ── 2. 检索（只走关键字）：新的正式修复排第一，旧的临时方案标出「已被取代」 ──
    let found = mcp.call("history_session_search", json!({ "query": "跨域 Cookie 登录 SameSite" }));
    assert!(found["isError"].is_null(), "{found}");
    let text = found["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("\n  ") && !text.contains(":null"), "紧凑、不带空字段：{text}");
    let s = &payload(&found);
    assert_eq!(s["mode"], "lexical");
    let trace = s["trace_id"].as_str().unwrap().to_string();
    let results = s["results"].as_array().unwrap();
    assert!(results.len() >= 2, "{s}");
    let top = &results[0];
    assert!(top["snippet"].as_str().unwrap().contains("SameSite=None"), "最新的正式修复应排第一：{s}");
    assert!(top["why"].as_str().unwrap().contains("本项目"), "{top}");
    assert!(top.get("trust").is_none(), "历史会话不再有可靠度：{top}");
    let top_id = top["target_id"].as_str().unwrap().to_string();
    let old = results.iter().find(|r| r["snippet"].as_str().unwrap_or_default().contains("临时方案")).expect("旧方案也在结果里");
    assert_eq!(old["superseded_by"].as_str(), Some(top_id.as_str()), "旧方案应指向新方案：{old}");
    assert!(results.iter().all(|r| !r["snippet"].as_str().unwrap_or_default().contains("深蓝")), "不相关的 PPT 片段不该命中");

    // ── 2.5 时间路线（08 第七节）：查询里的「10月1日」解析成窗口，窗口内的旧片段排到前面；关掉时间路线时新的在前 ──
    let anchor = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp_millis();
    let by_time = |on: bool| {
        let req = mnemo_lib::retrieval::search::SearchRequest { query: "10月1日 跨域 Cookie 登录 SameSite".into(), project: Some("all".into()), top_k: 5, time_route: Some(on), anchor_ms: Some(anchor), ..Default::default() };
        mnemo_lib::retrieval::search::search(&req).unwrap().hits
    };
    let pos = |hits: &[mnemo_lib::retrieval::search::SearchHit], word: &str| hits.iter().position(|h| h.snippet.contains(word));
    let on = by_time(true);
    let (old_on, new_on) = (pos(&on, "临时方案").expect("旧片段在结果里"), pos(&on, "SameSite=None").expect("新片段在结果里"));
    assert!(old_on < new_on && on[old_on].detail.in_window && on[old_on].why.contains("时间"), "{:?}", on.iter().map(|h| (&h.snippet, h.detail.in_window)).collect::<Vec<_>>());
    let off = by_time(false);
    assert!(pos(&off, "SameSite=None") < pos(&off, "临时方案"));

    // ── 3. 换个说法再搜（不传 trace_id）：5 分钟内、词有重叠 → 同一条链路 ──
    let again = mcp.call("history_session_search", json!({ "query": "Cookie SameSite 配置" }));
    assert_eq!(payload(&again)["trace_id"].as_str(), Some(trace.as_str()));

    // ── 4. 查看片段详情（按引用归到这条链路） ──
    let detail = mcp.call("history_session_inspect", json!({ "target_id": top_id, "include_raw": true }));
    let d = &payload(&detail);
    assert_eq!(d["trace_id"].as_str(), Some(trace.as_str()));
    assert!(d["ask"].as_str().unwrap().contains("正式修复"));
    assert_eq!(d["files"], json!(["src/auth.rs"]));
    assert!(d["raw"].as_array().map(|a| !a.is_empty()).unwrap_or(false), "{d}");

    // ── 5. 已去掉的标注工具：调用报错 ──
    let gone = mcp.call("history_session_annotate", json!({ "trace_id": trace, "target_id": top_id, "verdict": "accurate" }));
    assert_eq!(gone["isError"], json!(true), "{gone}");
    mcp.close();

    // ── 6. 调用记录：一条链路，2 次检索 + 1 次查看 ──
    let db = rusqlite::Connection::open(home.join(".mnemo/mnemo.db")).unwrap();
    let traces: i64 = db.query_row("SELECT COUNT(*) FROM retrieval_trace", [], |r| r.get(0)).unwrap();
    assert_eq!(traces, 1);
    let (searches, inspects, client): (i64, i64, String) = db
        .query_row(
            "SELECT t.search_count, t.inspect_count, c.client_name FROM retrieval_trace t JOIN mcp_connection c ON c.conn_id = t.conn_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((searches, inspects, client.as_str()), (2, 1, "e2e-agent"));
    let parent: Option<String> = db.query_row("SELECT parent_call_id FROM tool_call WHERE tool = 'history_session_inspect'", [], |r| r.get(0)).unwrap();
    assert!(parent.is_some(), "查看的父节点是产生目标的那次检索");
    let api = |action: &str, args: Value| mnemo_lib::retrieval::api::dispatch(action, &args, None).unwrap();
    let trace_view = api("trace", json!({ "traceId": trace }));
    assert_eq!(trace_view["calls"].as_array().unwrap().len(), 3, "{trace_view}");
    for gone in ["annotate", "reviews", "annotations"] {
        assert!(mnemo_lib::retrieval::api::dispatch(gone, &json!({}), None).is_err(), "{gone} 应已去掉");
    }

    // ── 7. 调用方会话回填：某个会话里出现了这次检索 → 链路记下调用方会话，检索结果不进索引 ──
    let mut mcp = Mcp::start(&home, &project);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "e2e-agent-2" } }));
    let after = mcp.call("history_session_search", json!({ "query": "SameSite Secure" }));
    let new_trace = payload(&after)["trace_id"].as_str().unwrap().to_string();
    assert_ne!(new_trace, trace, "新连接是新链路");
    mcp.close();
    write_session(
        &home,
        &project,
        "s-caller",
        &[
            user("s-caller", &cwd, "c1", "2026-11-25T08:00:00Z", "之前跨域登录怎么修的"),
            assistant("s-caller", &cwd, "c2", "2026-11-25T08:00:10Z", json!([{ "type": "tool_use", "id": "tu9", "name": "mcp__mnemo__history_session_search", "input": { "query": "SameSite Secure" } }])),
            tool_result("s-caller", &cwd, "c3", "2026-11-25T08:00:11Z", "tu9", &format!("{{\"trace_id\": \"{new_trace}\", \"results\": [\"检索结果里的秘密回声\"]}}")),
            assistant("s-caller", &cwd, "c4", "2026-11-25T08:00:20Z", json!([{ "type": "text", "text": "以前是设置 SameSite=None 和 Secure 修好的" }])),
        ]
        .concat(),
    );
    mnemo_lib::session_manager::scan_sessions();
    mnemo_lib::retrieval::index::sync(&|_| {});
    let caller: Option<String> = db.query_row("SELECT caller_session_id FROM retrieval_trace WHERE trace_id = ?1", [&new_trace], |r| r.get(0)).unwrap();
    assert_eq!(caller.as_deref(), Some("claude:s-caller"));
    let echo = api("search", json!({ "query": "秘密回声", "topK": 5 }));
    assert!(echo["hits"].as_array().unwrap().is_empty(), "记忆工具的返回不能被收进索引：{echo}");

    // ── 8. 索引删掉重建（index.db 可重建）：片段 ID 不变 ──
    let index_path = mnemo_lib::retrieval::index::index_path();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", index_path.display()));
    }
    mnemo_lib::retrieval::index::sync(&|_| {});
    let rebuilt = api("search", json!({ "query": "跨域 Cookie 登录 SameSite", "topK": 3 }));
    assert!(rebuilt["hits"].as_array().unwrap().iter().any(|h| h["targetId"].as_str() == Some(top_id.as_str())), "重建后片段 ID 不变：{rebuilt}");

    // ── 9. 读不到会话的 Agent（08 第十节第 2 项）：钩子回写提问 / 回复 → 建索引 → 历史会话能搜到，Agent 就是它自己 ──
    let hook = |agent: &str, event: Option<&str>, cwd: &Path, input: Value| -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mnemo-mcp"));
        cmd.args(["recall-hook", "--agent", agent]);
        if let Some(e) = event {
            cmd.args(["--event", e]);
        }
        let mut child = cmd
            .env("HOME", &home)
            .env_remove("MNEMO_DATA_DIR")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 recall-hook");
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "钩子永远以 0 退出");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    hook("gemini", None, &project, json!({ "session_id": "g-1", "cwd": cwd, "hook_event_name": "BeforeAgent", "prompt": "订单导出 CSV 乱码怎么处理" }));
    hook("gemini", Some("stop"), &project, json!({ "session_id": "g-1", "cwd": cwd, "hook_event_name": "AfterAgent", "prompt": "订单导出 CSV 乱码怎么处理", "prompt_response": "导出时写入 UTF-8 BOM，Excel 打开就不乱码了" }));
    let captured = home.join(".mnemo/captured/gemini/g-1.jsonl");
    let raw = std::fs::read_to_string(&captured).unwrap_or_else(|e| panic!("回写文件 {}：{e}", captured.display()));
    assert_eq!(raw.lines().count(), 2, "{raw}");
    mnemo_lib::session_manager::scan_sessions();
    mnemo_lib::retrieval::index::sync(&|_| {});
    let mut mcp = Mcp::start(&home, &project);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "e2e-agent-3" } }));
    let got = payload(&mcp.call("history_session_search", json!({ "query": "订单导出 CSV 乱码 BOM" })));
    let hit = got["results"].as_array().unwrap().iter().find(|r| r["snippet"].as_str().unwrap_or_default().contains("BOM")).unwrap_or_else(|| panic!("回写的会话应能搜到：{got}"));
    assert_eq!(hit["agent"].as_str(), Some("gemini"), "{hit}");
    let open_scope = payload(&mcp.call("memory_search", json!({ "queries": ["订单导出 CSV 乱码"] })));
    assert!(open_scope.to_string().contains("BOM"), "全部目录时三区检索带历史会话：{open_scope}");
    mcp.close();

    // ── 10. 目录范围（08 第九节）：只允许别的目录时，本项目的钩子不回写、MCP 写入被拒、检索只给全局 ──
    let mut s = mnemo_lib::settings::load();
    s.memory.connect.scope = "only".into();
    s.memory.connect.dirs = vec![home.join("work/other").to_string_lossy().into_owned()];
    mnemo_lib::settings::save(s).unwrap();
    hook("gemini", None, &project, json!({ "session_id": "g-2", "cwd": cwd, "prompt": "范围外的提问不该被记下" }));
    assert!(!home.join(".mnemo/captured/gemini/g-2.jsonl").exists(), "范围外不回写");
    let mut mcp = Mcp::start(&home, &project);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "e2e-agent-4" } }));
    let denied = mcp.call("memory_write", json!({ "items": [{ "kind": "project", "title": "范围外的结论", "description": "不该写进去" }] }));
    let denied_text = denied.to_string();
    assert!(denied["isError"] == json!(true) && denied_text.contains("允许范围"), "范围外写入应被拒：{denied}");
    let scoped = payload(&mcp.call("memory_search", json!({ "queries": ["订单导出 CSV 乱码"] })));
    let scoped_text = scoped.to_string();
    assert!(scoped.is_object() && !scoped_text.contains("BOM"), "范围外检索不带历史会话：{scoped}");
    let hist = mcp.call("history_session_search", json!({ "query": "订单导出 CSV 乱码 BOM" }));
    assert!(hist["isError"] == json!(true), "范围外不能单独查历史会话：{hist}");
    mcp.close();

    // ── 11. 排除目录：从允许的目录也看不到、改不了排除目录的记忆（memory_search 自动模式、按 ID 读写、memory_index） ──
    let mut s = mnemo_lib::settings::load();
    s.memory.connect = Default::default();
    mnemo_lib::settings::save(s).unwrap();
    let mut mcp = Mcp::start(&home, &project);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "e2e-agent-5" } }));
    let w = payload(&mcp.call("memory_write", json!({ "items": [{ "kind": "project", "title": "保密客户的报价规则", "description": "报价按阶梯折扣算" }] })));
    let secret_id = w["results"][0]["id"].as_str().unwrap_or_else(|| panic!("写入保密项目：{w}")).to_string();
    mcp.close();
    let mut s = mnemo_lib::settings::load();
    s.memory.connect.scope = "exclude".into();
    s.memory.connect.dirs = vec![cwd.clone()];
    mnemo_lib::settings::save(s).unwrap();
    let other = home.join("work/other");
    std::fs::create_dir_all(&other).unwrap();
    let mut mcp = Mcp::start(&home, &other);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "e2e-agent-6" } }));
    let found = payload(&mcp.call("memory_search", json!({ "queries": ["保密客户的报价规则"], "project": "all" })));
    assert!(!found.to_string().contains(&secret_id), "排除目录的记忆不能被搜出来：{found}");
    let got = payload(&mcp.call("memory_get", json!({ "ids": [secret_id] })));
    assert!(got.to_string().contains("允许范围") && !got.to_string().contains("阶梯折扣"), "按 ID 也读不到：{got}");
    let upd = mcp.call("memory_write", json!({ "items": [{ "op": "update", "memory_id": secret_id, "title": "改掉", "description": "篡改" }] }));
    assert!(upd["isError"] == json!(true), "不能从允许目录改排除目录的记忆：{upd}");
    let idx = payload(&mcp.call("memory_index", json!({ "project": "all" })));
    assert!(!idx.to_string().contains(&secret_id), "memory_index 不列排除目录：{idx}");
    mcp.close();
    let mut s = mnemo_lib::settings::load();
    s.memory.connect = Default::default();
    mnemo_lib::settings::save(s).unwrap();
}
