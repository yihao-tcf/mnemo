//! `mnemo` 命令行：复用 `mnemo-mcp` 二进制（以 `mnemo` 名字调用，或 `mnemo-mcp <子命令>`）。
//!
//! ```text
//! mnemo search "登录超时" [--q "login timeout"] [--top 5] [--kind project] [--project auto|strict|all]
//! mnemo get <memory_id...>
//! mnemo explain <memory_id|ref>
//! mnemo write "标题" [--desc "说明"] [--body "正文"] [--kind project] [--date YYYY-MM-DD] [--op add|update|supersede] [--id m_xxx] [--force]
//! mnemo annotate <memory_id> <accurate|inaccurate|outdated> ["理由"]
//! mnemo note "刚决定的事" [--topic 主题] [--update] [--supersedes m_xxx]
//! mnemo wiki [主题] [--query 问题]    # 不带主题列目录；--query 按问题搜页
//! ```
//! 都可以加 `--json` 输出原始 JSON。工作目录取当前目录。

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};

use super::connect::{self, Caller};
use super::{mcp_tools, recall, store};

pub const SUBCOMMANDS: [&str; 8] = ["search", "get", "write", "annotate", "explain", "note", "wiki", "help"];

const HELP: &str = "智忆 mnemo 命令行

用法：
  mnemo search \"查询\" [--q \"问法2\"] [--top 5] [--kind project] [--project auto|strict|all]   检索记忆
               [--max-tokens 800] [--budget low|mid|high] [--as-of YYYY-MM-DD]                按 Token 预算返回 / 检索深度 / 时点查询
  mnemo get <memory_id> [memory_id2...]                                                      读取记忆正文与依据
  mnemo explain <memory_id|daily/YYYY-MM-DD.md#L行号>                                        追溯来源、可信度与取代链
  mnemo write \"标题\" [--desc \"说明\"] [--body \"正文\"] [--kind project] [--date YYYY-MM-DD]     写入结构化记忆
                     [--project <dir|global>] [--op add|update|supersede] [--id m_xxx] [--force]
  mnemo annotate <memory_id> <accurate|inaccurate|outdated> [\"一句话理由\"]                   标注记忆是否准确/过时
  mnemo note \"刚决定的事\" [--topic 主题] [--update] [--supersedes m_xxx]                      追加到今天的每日笔记
  mnemo wiki [主题] [--query \"问题\"] [--space 空间]                                         读问题页（--query 按问题搜页，不带主题列目录）

加 --json 输出原始 JSON。";

/// 解析出：位置参数、--key value、--flag（`--q` 可重复）
/// 子命令后面带了 --help / -h（`mnemo write --help`）：显示用法，不执行
fn wants_help(pos: &[String], opts: &Value) -> bool {
    opts["help"].as_bool() == Some(true) || opts["help"].is_string() || pos.iter().skip(1).any(|p| p == "-h")
}

fn parse(args: &[String]) -> (Vec<String>, Value) {
    let mut pos = Vec::new();
    let mut opts = json!({});
    let mut extra_queries: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(k) = a.strip_prefix("--") {
            let flag = matches!(k, "json" | "update" | "force" | "no-history" | "no-notes");
            if !flag && i + 1 < args.len() {
                if k == "q" {
                    extra_queries.push(args[i + 1].clone());
                } else {
                    opts[k] = json!(args[i + 1]);
                }
                i += 2;
                continue;
            }
            opts[k] = json!(true);
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }
    if !extra_queries.is_empty() {
        opts["q"] = json!(extra_queries);
    }
    (pos, opts)
}

fn caller() -> Caller {
    let cwd = std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned());
    Caller {
        writer: "cli".into(),
        agent: std::env::var("MNEMO_AGENT").ok().filter(|s| !s.is_empty()),
        // 命令行也按「连接」记调用：同一目录 2 小时内读过又写回的算回声（08 第五节第 4 小节）
        conn_id: Some(mcp_tools::external_conn_id("cli", cwd.as_deref())),
        cwd,
        session: std::env::var("MNEMO_SESSION").ok().filter(|s| !s.is_empty()),
    }
}

/// 子命令对应的工具名（记进 tool_call，回声防护和使用统计和 MCP 一视同仁）
fn tool_of(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "search" => "memory_search",
        "get" => "memory_get",
        "explain" => "memory_explain",
        "write" => "memory_write",
        "annotate" => "memory_annotate",
        "note" => "daily_append",
        "wiki" => "wiki_read",
        _ => return None,
    })
}

fn list(v: &Value) -> Vec<String> {
    v.as_str().map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
}

fn format_search(v: &Value) -> String {
    let mut blocks = Vec::new();
    if let Some(rs) = v["results"].as_array().filter(|a| !a.is_empty()) {
        let lines: Vec<String> = rs
            .iter()
            .map(|r| {
                let mut line = format!("{}  {}  {}\n    {}", r["id"].as_str().unwrap_or_default(), r["date"].as_str().unwrap_or_default(), r["title"].as_str().unwrap_or_default(), r["description"].as_str().unwrap_or_default());
                if let Some(w) = r["warning"].as_str() {
                    line.push_str(&format!("\n    ! {w}"));
                }
                line
            })
            .collect();
        blocks.push(lines.join("\n"));
    }
    if let Some(ns) = v["notes"].as_array().filter(|a| !a.is_empty()) {
        let lines: Vec<String> = ns
            .iter()
            .map(|n| format!("{}  [{}] {}\n    {}", n["ref"].as_str().unwrap_or_default(), n["kind"].as_str().unwrap_or_default(), n["title"].as_str().unwrap_or_default(), n["text"].as_str().unwrap_or_default().replace('\n', " ")))
            .collect();
        blocks.push(format!("--- 笔记 / Wiki ---\n{}", lines.join("\n")));
    }
    if blocks.is_empty() {
        if let Some(hs) = v["history"].as_array().filter(|a| !a.is_empty()) {
            let lines: Vec<String> = hs
                .iter()
                .map(|h| format!("{}  {}\n    {}", h["target_id"].as_str().unwrap_or_default(), h["title"].as_str().unwrap_or_default(), h["snippet"].as_str().unwrap_or_default().replace('\n', " ")))
                .collect();
            blocks.push(format!("--- 历史会话 ---\n{}", lines.join("\n")));
        }
    }
    if blocks.is_empty() { "没有找到相关记忆".to_string() } else { blocks.join("\n\n") }
}

fn format_get(v: &Value) -> String {
    let Some(ms) = v["memories"].as_array() else {
        return "没有找到记忆".to_string();
    };
    let mut parts = Vec::new();
    for m in ms {
        if let Some(e) = m["error"].as_str() {
            parts.push(format!("{}：{}", m["id"].as_str().unwrap_or_default(), e));
            continue;
        }
        let mut lines = vec![
            format!("{}  [{}]  {}  ({})", m["id"].as_str().unwrap_or_default(), m["kind"].as_str().unwrap_or_default(), m["date"].as_str().unwrap_or_default(), m["status"].as_str().unwrap_or_default()),
            format!("标题：{}", m["title"].as_str().unwrap_or_default()),
            format!("说明：{}", m["description"].as_str().unwrap_or_default()),
        ];
        if let Some(body) = m["body"].as_str().filter(|s| !s.trim().is_empty()) {
            lines.push(format!("正文：\n{body}"));
        }
        if let Some(dir) = m["project_dir"].as_str().filter(|s| !s.is_empty()) {
            lines.push(format!("项目：{dir}"));
        }
        if let Some(next) = m["superseded_by"].as_str() {
            lines.push(format!("已被取代：{next}"));
        }
        parts.push(lines.join("\n"));
    }
    parts.join("\n\n---\n\n")
}

fn format_write(v: &Value) -> String {
    let id = v["id"].as_str().unwrap_or_default();
    match v["status"].as_str().unwrap_or_default() {
        "added" => format!("已写入记忆 {id}（可靠度 0.7，待人工复核）"),
        "updated" => format!("已更新记忆 {id}"),
        "superseded" => format!("已写入新记忆 {id}，取代 {}", v["replaced"].as_str().unwrap_or_default()),
        "corroborated" => format!("已有同一结论 {id}，已记为一次佐证"),
        "refuted" => format!("和已被否定的结论 {id} 相同，未写入"),
        "added_for_review" => format!("已新增记忆 {id}（{}）", v["note"].as_str().unwrap_or("待人工复核")),
        "duplicate" => {
            let similar: Vec<String> = v["similar"]
                .as_array()
                .map(|a| a.iter().map(|s| format!("  - {}  {}", s["id"].as_str().unwrap_or_default(), s["title"].as_str().unwrap_or_default())).collect())
                .unwrap_or_default();
            format!("已有相近记忆：\n{}\n{}", similar.join("\n"), v["hint"].as_str().unwrap_or_default())
        }
        _ => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

/// 在给定数据库连接上执行一个子命令，返回 (退出码, 输出)
pub fn run_with(conn: &Connection, args: &[String], c: Caller) -> (i32, String) {
    let (pos, opts) = parse(args);
    let json_out = opts["json"].as_bool() == Some(true);
    if wants_help(&pos, &opts) {
        return (0, if json_out { json!({ "help": HELP }).to_string() } else { HELP.to_string() });
    }
    let cmd = pos.first().map(String::as_str).unwrap_or("help");
    let rest: Vec<String> = pos.iter().skip(1).cloned().collect();
    let scope = super::connector::Scope::for_caller(c.cwd.as_deref());
    let inner = || -> Result<(Value, String), String> {
        match cmd {
            "note" => {
                let text = rest.join(" ");
                if text.trim().is_empty() {
                    return Err("用法：mnemo note \"刚决定的事\"".into());
                }
                let mut a = json!({ "topic": opts["topic"].as_str().unwrap_or("随手记"), "bullets": [text] });
                if opts["update"].as_bool() == Some(true) {
                    a["is_update"] = json!(true);
                }
                if let Some(s) = opts["supersedes"].as_str() {
                    a["supersedes"] = json!(list(&json!(s)));
                    a["is_update"] = json!(true);
                }
                let v = connect::daily_append(conn, &a, &c)?;
                let msg = v["message"].as_str().unwrap_or_default().to_string();
                Ok((v, msg))
            }
            "search" => {
                let mut queries: Vec<String> = opts["q"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
                let pos_q = rest.join(" ").trim().to_string();
                if !pos_q.is_empty() && !queries.contains(&pos_q) {
                    queries.insert(0, pos_q);
                }
                queries.truncate(3);
                if queries.is_empty() {
                    return Err("用法：mnemo search \"查询\" [--q \"问法2\"]".into());
                }
                let mut a = json!({});
                if let Some(t) = opts["top"].as_str().and_then(|t| t.parse::<u64>().ok()) {
                    a["top_k"] = json!(t);
                }
                for k in ["kind", "project", "since", "until", "agent", "budget"] {
                    if let Some(val) = opts[k].as_str() {
                        a[k] = json!(val);
                    }
                }
                if let Some(d) = opts["as-of"].as_str() {
                    a["as_of"] = json!(d);
                }
                if let Some(t) = opts["max-tokens"].as_str().and_then(|t| t.parse::<u64>().ok()) {
                    a["max_tokens"] = json!(t);
                }
                if opts["no-history"].as_bool() == Some(true) {
                    a["history"] = json!(false);
                }
                if opts["no-notes"].as_bool() == Some(true) {
                    a["notes"] = json!(false);
                }
                let v = mcp_tools::search_core(conn, &queries, &a, c.cwd.clone())?;
                let text = format_search(&v);
                Ok((v, text))
            }
            "get" => {
                let ids: Vec<String> = rest.iter().flat_map(|s| s.split(',')).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                if ids.is_empty() {
                    return Err("用法：mnemo get <memory_id> [memory_id2...]".into());
                }
                let v = mcp_tools::get_core(conn, &ids, &scope)?;
                let text = format_get(&v);
                Ok((v, text))
            }
            "explain" => {
                let input = rest.join(" ").trim().to_string();
                if input.is_empty() {
                    return Err("用法：mnemo explain <memory_id|daily/YYYY-MM-DD.md#L行号>".into());
                }
                let v = mcp_tools::explain_core(conn, &input, &scope)?;
                let text = serde_json::to_string_pretty(&v).unwrap_or_default();
                Ok((v, text))
            }
            "write" => {
                let title = opts["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| rest.join(" ").trim().to_string());
                if title.is_empty() {
                    return Err("用法：mnemo write \"标题\" [--desc \"说明\"] [--body \"正文\"] [--kind project] [--valid-until YYYY-MM-DD]".into());
                }
                let body = opts["body"].as_str().unwrap_or_default().trim().to_string();
                let desc = opts["desc"]
                    .as_str()
                    .or_else(|| opts["description"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| if !body.is_empty() { crate::retrieval::text::truncate_chars(&body, 200) } else { title.clone() });
                let mut it = json!({
                    "title": title,
                    "description": desc,
                    "body": body,
                    "kind": opts["kind"].as_str().unwrap_or("project"),
                    "op": opts["op"].as_str().unwrap_or("add"),
                });
                if let Some(d) = opts["date"].as_str().or_else(|| opts["occurred-on"].as_str()) {
                    it["occurred_on"] = json!(d);
                }
                if let Some(p) = opts["project"].as_str() {
                    it["project"] = json!(p);
                }
                if let Some(id) = opts["id"].as_str().or_else(|| opts["memory-id"].as_str()) {
                    it["memory_id"] = json!(id);
                }
                if let Some(ev) = opts["evidence"].as_str() {
                    it["evidence"] = json!(list(&json!(ev)));
                }
                if let Some(d) = opts["valid-until"].as_str().or_else(|| opts["valid_until"].as_str()) {
                    it["valid_until"] = json!(d);
                }
                let force = opts["force"].as_bool() == Some(true);
                let v = mcp_tools::write_one_in(conn, &it, &c.writer, c.agent.clone(), c.cwd.clone(), c.session.clone(), c.conn_id.clone(), force)?;
                if !matches!(v["status"].as_str(), Some("duplicate" | "refuted")) {
                    std::thread::spawn(recall::embed_pending);
                }
                let text = format_write(&v);
                Ok((v, text))
            }
            "annotate" => {
                if rest.len() < 2 {
                    return Err("用法：mnemo annotate <memory_id> <accurate|inaccurate|outdated> [\"理由\"]".into());
                }
                let id = rest[0].trim();
                let verdict = rest[1].trim();
                if id.starts_with("seg_") || id.contains(':') {
                    return Err(format!("{id} 是历史会话的片段或会话：历史会话不标注，只标记忆条目"));
                }
                let reason = opts["reason"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).or_else(|| {
                    let tail = rest[2..].join(" ").trim().to_string();
                    (!tail.is_empty()).then_some(tail)
                });
                let (m, revived) = mcp_tools::annotate_core(conn, id, verdict, &c.writer, reason.as_deref(), &scope)?;
                let trust = (m.trust * 100.0).round() / 100.0;
                let v = json!({ "id": m.memory_id, "verdict": verdict, "trust": trust, "pending_review": m.review.as_deref() == Some("pending"), "restored": revived });
                let text = format!("已标注 {} 为 {}（可信度 {:.2}）{}", m.memory_id, verdict, trust, if revived { "；它之前被自动归档，已恢复" } else { "" });
                Ok((v, text))
            }
            "wiki" => {
                let topic = rest.join(" ");
                let mut a = if let Some(q) = opts["query"].as_str() {
                    json!({ "query": q })
                } else if topic.trim().is_empty() {
                    json!({ "list_only": true })
                } else {
                    json!({ "topic": topic })
                };
                if let Some(sp) = opts["space"].as_str() {
                    a["space"] = json!(sp);
                }
                let v = connect::wiki_read(conn, &a, &c)?;
                let text = if let Some(content) = v["content"].as_str() {
                    content.to_string()
                } else if let Some(pages) = v["pages"].as_array() {
                    if pages.is_empty() {
                        v["hint"].as_str().unwrap_or("还没有问题页").to_string()
                    } else {
                        pages
                            .iter()
                            .map(|p| {
                                let q = p["question"].as_str().filter(|q| !q.is_empty()).map(|q| format!("（{q}）")).unwrap_or_default();
                                let stale = p["pending"].as_u64().filter(|n| *n > 0).map(|n| format!(" [有 {n} 条新知识没并入]")).unwrap_or_default();
                                format!("- {}{q}{stale}  {}", p["title"].as_str().unwrap_or_default(), p["summary"].as_str().unwrap_or_default())
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                } else {
                    v["hint"].as_str().unwrap_or("没有找到").to_string()
                };
                Ok((v, text))
            }
            _ => Ok((json!({ "help": HELP }), HELP.to_string())),
        }
    };
    let r = match (tool_of(cmd), c.conn_id.clone()) {
        (Some(tool), Some(conn_id)) => {
            // 参数按 MCP 的样子记：memory_get / explain 的 ID 要能被使用统计读到
            let ids: Vec<String> = rest.iter().flat_map(|s| s.split(',')).map(|s| s.trim().to_string()).filter(|s| s.starts_with("m_")).collect();
            let params = json!({ "cli": rest, "ids": ids, "caller_session_id": c.session });
            let target = rest.first().cloned();
            let query = (cmd == "search").then(|| rest.join(" "));
            let client = c.agent.clone().map(|a| format!("mnemo-cli:{a}")).unwrap_or_else(|| "mnemo-cli".into());
            let mut text_out = String::new();
            mcp_tools::track_external(&conn_id, &client, c.cwd.as_deref(), tool, &params, target.as_deref(), query.as_deref(), || {
                let (v, t) = inner()?;
                text_out = t;
                Ok(v)
            })
            .map(|v| (v, text_out))
        }
        _ => inner(),
    };
    match r {
        Ok((v, text)) => (0, if json_out { serde_json::to_string_pretty(&v).unwrap_or_default() } else { text }),
        Err(e) => (1, if json_out { json!({ "error": e }).to_string() } else { format!("出错：{e}") }),
    }
}

/// 执行一个子命令，返回 (退出码, 输出)
pub fn run(args: &[String]) -> (i32, String) {
    let (pos, opts) = parse(args);
    let json_out = opts["json"].as_bool() == Some(true);
    let cmd = pos.first().map(String::as_str).unwrap_or("help");
    if cmd == "help" || wants_help(&pos, &opts) {
        return (0, if json_out { json!({ "help": HELP }).to_string() } else { HELP.to_string() });
    }
    match store::open() {
        Ok(conn) => run_with(&conn, args, caller()),
        Err(e) => (1, if json_out { json!({ "error": e }).to_string() } else { format!("出错：{e}") }),
    }
}

// ─── 安装到 PATH & 路径解析 ──────────────────────────────────────────────────

pub fn link_path() -> PathBuf {
    crate::config::get_home_dir().join(".local/bin/mnemo")
}

/// 解析本机 `mnemo-mcp` 二进制位置：优先同目录的 `mcp_binary()`，macOS 下兜底检查 `/Applications/Mnemo.app`
pub fn resolved_binary() -> Option<PathBuf> {
    if let Some(p) = crate::retrieval::api::mcp_binary() {
        return Some(p);
    }
    #[cfg(target_os = "macos")]
    {
        let app_bin = PathBuf::from("/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp");
        if app_bin.is_file() {
            return Some(app_bin);
        }
    }
    None
}

/// 正式版程序（macOS 装在 /Applications 的 Mnemo.app）；其他平台没有固定位置
pub fn release_binary() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from("/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 当前进程是 cargo 的开发产物（`tauri dev` / `cargo run`：路径在 `target/debug` 或 `target/release` 下）
pub fn is_dev_build() -> bool {
    std::env::current_exe().ok().is_some_and(|p| {
        let s = p.to_string_lossy().replace('\\', "/");
        s.contains("/target/debug/") || s.contains("/target/release/")
    })
}

/// 开发构建启动、改设置时的**自动**刷新：外部 Agent 的配置已经指向正式版程序的，不改成开发产物
/// （`cargo clean` 或删掉 target 后全机接入会集体断掉；手动在界面上开关时照常按当前程序写）
pub fn keep_release_ref(text: &str) -> bool {
    is_dev_build() && release_binary().is_some_and(|b| text.contains(&*b.to_string_lossy()))
}

/// 外部配置文件里已经写着正式版程序（读不到的不算）
pub fn file_keeps_release(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| keep_release_ref(&t))
}

/// 给 Shell 命令行用的程序路径（含空格时加双引号）
pub fn shell_quote_cmd(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '$' | '`' | '\\')) {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.into_owned()
    }
}

/// 给使用说明 / Skill 用的推荐终端命令：
/// - 已安装 `~/.local/bin/mnemo` 且软链有效时返回 `~/.local/bin/mnemo`（不依赖非交互 Shell 的 PATH，也避免 dev/release 路径抖动）
/// - 否则直接返回 `mnemo-mcp` 二进制路径（如 `/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp`）
pub fn preferred_command() -> Option<String> {
    let link = link_path();
    if std::fs::read_link(&link).is_ok() && link.is_file() {
        return Some("~/.local/bin/mnemo".into());
    }
    resolved_binary().map(|p| shell_quote_cmd(&p))
}

/// 给 Skill 展示的 `mnemo-mcp` 二进制绝对路径
pub fn binary_display() -> Option<String> {
    resolved_binary().map(|p| p.to_string_lossy().into_owned())
}

pub fn status() -> Value {
    let link = link_path();
    let target = std::fs::read_link(&link).ok();
    let bin = resolved_binary();
    let on_path = std::env::var("PATH").unwrap_or_default().split(':').any(|p| Path::new(p) == link.parent().unwrap_or(&link));
    json!({
        "path": link.to_string_lossy(),
        "installed": target.is_some(),
        "target": target.map(|t| t.to_string_lossy().into_owned()),
        "binary": bin.as_ref().map(|b| b.to_string_lossy().into_owned()),
        "upToDate": std::fs::read_link(&link).ok().zip(bin).is_some_and(|(t, b)| t == b),
        "onPath": on_path,
        "examples": [
            "mnemo search \"登录超时\"",
            "mnemo get m_xxxxxxxxxx",
            "mnemo write \"登录超时改用指数退避\" --desc \"重试策略\" --kind solution",
            "mnemo note \"改用指数退避重试\"",
            "mnemo wiki",
        ],
    })
}

/// 建 `~/.local/bin/mnemo` → mnemo-mcp 的软链接（已有别的文件不覆盖）
pub fn install() -> Result<Value, String> {
    let bin = resolved_binary().ok_or("找不到 mnemo-mcp 程序（应和智忆放在一起）")?;
    let link = link_path();
    if let Ok(meta) = std::fs::symlink_metadata(&link) {
        if !meta.file_type().is_symlink() {
            return Err(format!("{} 已经存在且不是智忆建的，没有覆盖", link.display()));
        }
        std::fs::remove_file(&link).map_err(|e| e.to_string())?;
    }
    if let Some(d) = link.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&bin, &link).map_err(|e| format!("创建链接失败：{e}"))?;
    Ok(status())
}

pub fn uninstall() -> Result<Value, String> {
    let link = link_path();
    if std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
        std::fs::remove_file(&link).map_err(|e| e.to_string())?;
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        let a = s(&["note", "改用", "退避", "--topic", "登录", "--update", "--json"]);
        let (pos, o) = parse(&a);
        assert_eq!(pos, vec!["note", "改用", "退避"]);
        assert_eq!(o["topic"], "登录");
        assert_eq!(o["update"], true);
        assert_eq!(o["json"], true);
        assert_eq!(list(&json!("a, b,")), vec!["a", "b"]);

        let (_, sq) = parse(&s(&["search", "主问法", "--q", "问法2", "--q", "问法3", "--no-history"]));
        assert_eq!(sq["q"], json!(["问法2", "问法3"]));
        assert_eq!(sq["no-history"], true);
    }

    #[test]
    fn subcommand_help_flag_shows_usage_and_writes_nothing() {
        let conn = store::test_conn();
        let c = || Caller { writer: "cli".into(), ..Default::default() };
        for args in [s(&["write", "--help"]), s(&["write", "-h"]), s(&["note", "--help"])] {
            let (code, out) = run_with(&conn, &args, c());
            assert_eq!(code, 0);
            assert_eq!(out, HELP);
        }
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM memory_item", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn write_get_annotate_explain_roundtrip() {
        let conn = store::test_conn();
        let c = Caller { writer: "cli".into(), cwd: Some("/tmp/demo".into()), ..Default::default() };

        // write
        let (code, out) = run_with(&conn, &s(&["write", "登录重试用指数退避", "--desc", "接口超时重试策略", "--body", "Why: 避免雪崩", "--kind", "solution", "--date", "2026-12-01", "--json"]), c.clone());
        assert_eq!(code, 0, "{out}");
        let wv: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(wv["status"], "added");
        let id = wv["id"].as_str().unwrap().to_string();

        // get
        let (code, out) = run_with(&conn, &s(&["get", &id, "--json"]), c.clone());
        assert_eq!(code, 0, "{out}");
        let gv: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(gv["memories"][0]["id"], id);
        assert_eq!(gv["memories"][0]["body"], "Why: 避免雪崩");

        // search
        let (code, out) = run_with(&conn, &s(&["search", "指数退避", "--no-history", "--no-notes", "--json"]), c.clone());
        assert_eq!(code, 0, "{out}");
        let sv: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(sv["results"][0]["id"], id);

        // annotate
        let (code, out) = run_with(&conn, &s(&["annotate", &id, "accurate", "实测有效", "--json"]), c.clone());
        assert_eq!(code, 0, "{out}");
        let av: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(av["id"], id);
        assert_eq!(av["verdict"], "accurate");

        // explain
        let (code, out) = run_with(&conn, &s(&["explain", &id, "--json"]), c.clone());
        assert_eq!(code, 0, "{out}");
        let ev: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(ev["found"], true);
        assert_eq!(ev["id"], id);

        // reject history segment annotation
        let (code, _) = run_with(&conn, &s(&["annotate", "seg_123", "accurate"]), c);
        assert_eq!(code, 1);
    }

    #[test]
    fn quotes_paths_with_spaces_only() {
        assert_eq!(shell_quote_cmd(Path::new("/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp")), "/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp");
        assert_eq!(shell_quote_cmd(Path::new("/Applications/My App/mnemo-mcp")), "\"/Applications/My App/mnemo-mcp\"");
    }
}
