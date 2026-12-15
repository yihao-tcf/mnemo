//! 本机 HTTP REST API：给浏览器插件、快捷指令、自动化脚本、不支持 stdio MCP 的外部智能体用。
//!
//! - 只监听 `127.0.0.1:<port>`（默认 7822，设置 → 连接器中心可改 / 关）；
//! - 每个请求都要 `Authorization: Bearer <token>`；Token 随机生成，存在系统钥匙串（`mnemo-rest`），取不到钥匙串时退回只有本人可读的文件；
//! - 端点：`GET /v1/health`、`POST /v1/memory/search`、`POST /v1/memory/write`、`POST /v1/daily/append`、
//!   `GET|POST /v1/wiki`、`GET /v1/profile`；
//! - 调用方：请求体 / 查询参数 `cwd`、`agent`、`caller_session_id`，或请求头 `X-Mnemo-Cwd`、`X-Mnemo-Client`。

use std::collections::HashMap;
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::connect::{self, Caller};
use super::{mcp_tools, profile, store};
use crate::retrieval::http::{is_local_origin, read_request, same_secret, write_response, Request, Response};
use crate::sync_utils::MutexExt;

const KEYRING_SERVICE: &str = "mnemo-rest";

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestStatus {
    pub running: bool,
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub error: Option<String>,
    pub requests: u64,
}

static GENERATION: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);
static STATE: LazyLock<Mutex<(Option<u16>, RestStatus)>> = LazyLock::new(|| Mutex::new((None, RestStatus::default())));

pub fn status() -> RestStatus {
    let mut s = STATE.lock_recover().1.clone();
    s.requests = REQUESTS.load(Ordering::Relaxed);
    s
}

// ─── Token（钥匙串） ─────────────────────────────────────────────────────────

/// 钥匙串账户名带上数据目录的哈希：不同数据目录（测试环境）的 Token 互不影响
fn account() -> String {
    let dir = crate::config::get_app_config_dir();
    format!("token-{}", crate::retrieval::text::sha16(&dir.to_string_lossy()).chars().take(10).collect::<String>())
}

fn fallback_path() -> std::path::PathBuf {
    crate::config::get_app_config_dir().join("rest-token")
}

static TOKEN: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));

/// 测试环境（`MNEMO_NO_KEYCHAIN=1`）不碰系统钥匙串
pub(crate) fn keychain_on() -> bool {
    std::env::var("MNEMO_NO_KEYCHAIN").map(|v| v.is_empty() || v == "0").unwrap_or(true)
}

fn store_token(t: &str) -> Result<&'static str, String> {
    let kc = if keychain_on() { keyring::Entry::new(KEYRING_SERVICE, &account()).and_then(|e| e.set_password(t)).map_err(|e| e.to_string()) } else { Err("off".to_string()) };
    if kc.is_ok() {
        let _ = std::fs::remove_file(fallback_path());
        return Ok("keychain");
    }
    let p = fallback_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&p, t).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    Ok("file")
}

fn load_token() -> Option<String> {
    if let Ok(t) = keychain_on().then(|| keyring::Entry::new(KEYRING_SERVICE, &account()).and_then(|e| e.get_password())).ok_or(()).and_then(|r| r.map_err(|_| ())) {
        if t.len() >= 32 {
            return Some(t);
        }
    }
    std::fs::read_to_string(fallback_path()).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 32)
}

pub fn token() -> String {
    if let Some(t) = TOKEN.read().ok().and_then(|t| t.clone()) {
        return t;
    }
    let t = load_token().unwrap_or_else(|| {
        let fresh = format!("mnemo_rest_{}", crate::retrieval::service::random_hex(24));
        if let Err(e) = store_token(&fresh) {
            log::warn!("保存 REST Token 失败：{e}");
        }
        fresh
    });
    if let Ok(mut g) = TOKEN.write() {
        *g = Some(t.clone());
    }
    t
}

pub fn regenerate_token() -> Result<String, String> {
    let fresh = format!("mnemo_rest_{}", crate::retrieval::service::random_hex(24));
    store_token(&fresh)?;
    if let Ok(mut g) = TOKEN.write() {
        *g = Some(fresh.clone());
    }
    Ok(fresh)
}

/// 设置页：状态、地址、示例命令
pub fn info(reveal: bool) -> Value {
    let cfg = crate::settings::load().memory.rest;
    let base = format!("http://127.0.0.1:{}/v1", cfg.port);
    let t = if reveal { token() } else { "<TOKEN>".into() };
    json!({
        "enabled": cfg.enabled,
        "port": cfg.port,
        "base": base,
        "status": status(),
        "token": if reveal { Some(t.clone()) } else { None },
        "examples": {
            "health": format!("curl -H \"Authorization: Bearer {t}\" {base}/health"),
            "search": format!("curl -H \"Authorization: Bearer {t}\" -H 'Content-Type: application/json' -d '{{\"query\":\"登录超时\",\"cwd\":\"'$PWD'\"}}' {base}/memory/search"),
            "append": format!("curl -H \"Authorization: Bearer {t}\" -H 'Content-Type: application/json' -d '{{\"topic\":\"决定\",\"bullets\":[\"改用指数退避\"],\"cwd\":\"'$PWD'\"}}' {base}/daily/append"),
            "wiki": format!("curl -H \"Authorization: Bearer {t}\" \"{base}/wiki?cwd=$PWD\""),
        },
        "endpoints": ["GET /v1/health", "POST /v1/memory/search", "POST /v1/memory/write", "POST /v1/daily/append", "GET|POST /v1/wiki", "GET /v1/profile"],
    })
}

// ─── 服务 ────────────────────────────────────────────────────────────────────

/// 按设置启动 / 停止 / 换端口
pub fn apply() {
    let cfg = crate::settings::load().memory.rest;
    let want = cfg.enabled.then_some(cfg.port);
    let mut state = STATE.lock_recover();
    if state.0 == want && (want.is_none() || state.1.running) {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    state.0 = want;
    state.1 = RestStatus::default();
    let Some(port) = want else { return };
    let addr = format!("127.0.0.1:{port}");
    let mut listener = None;
    let mut last_err = None;
    for _ in 0..15 {
        match TcpListener::bind(&addr) {
            Ok(l) => {
                listener = Some(l);
                break;
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let Some(listener) = listener else {
        let e = last_err.map(|e| e.to_string()).unwrap_or_default();
        log::warn!("REST API 启动失败（{addr}）：{e}");
        state.1.error = Some(if e.contains("in use") { format!("端口 {port} 已被占用") } else { e });
        return;
    };
    let _ = listener.set_nonblocking(true);
    state.1.running = true;
    state.1.bind = Some(addr.clone());
    state.1.port = Some(port);
    drop(state);
    let _ = token();
    log::info!("REST API 监听 http://{addr}/v1");
    std::thread::spawn(move || {
        while GENERATION.load(Ordering::SeqCst) == generation {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    std::thread::spawn(move || {
                        let _ = serve(stream);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    });
}

pub fn settings_changed() {
    std::thread::spawn(apply);
}

fn serve(stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let Some(req) = read_request(&mut reader)? else { return Ok(()) };
        let keep_alive = !req.headers.get("connection").is_some_and(|c| c.eq_ignore_ascii_case("close"));
        let origin = req.headers.get("origin").cloned();
        let mut resp = route(&req);
        if let Some(o) = origin {
            resp.headers.push(("Access-Control-Allow-Origin".into(), o));
            resp.headers.push(("Vary".into(), "Origin".into()));
        }
        write_response(&mut writer, &resp, keep_alive)?;
        if !keep_alive {
            return Ok(());
        }
    }
}

fn err(status: &'static str, msg: &str) -> Response {
    Response::json(status, json!({ "ok": false, "error": msg }))
}

/// 查询参数 + JSON 请求体合成一个参数对象
fn args_of(req: &Request) -> Result<Value, String> {
    let mut v = if req.body.is_empty() { json!({}) } else { serde_json::from_slice::<Value>(&req.body).map_err(|e| format!("请求体不是 JSON：{e}"))? };
    if !v.is_object() {
        return Err("请求体要是 JSON 对象".into());
    }
    let q: HashMap<String, String> = url::form_urlencoded::parse(req.query.as_bytes()).into_owned().collect();
    for (k, val) in q {
        if v.get(&k).is_none() {
            v[&k] = match val.as_str() {
                "true" => json!(true),
                "false" => json!(false),
                _ => json!(val),
            };
        }
    }
    if v.get("cwd").is_none() {
        if let Some(c) = req.headers.get("x-mnemo-cwd").filter(|c| !c.is_empty()) {
            v["cwd"] = json!(c);
        }
    }
    Ok(v)
}

pub(crate) fn route(req: &Request) -> Response {
    if req.method == "OPTIONS" {
        let mut r = Response::empty("204 No Content");
        r.headers.push(("Access-Control-Allow-Methods".into(), "GET, POST, OPTIONS".into()));
        r.headers.push(("Access-Control-Allow-Headers".into(), "content-type, authorization, x-mnemo-cwd, x-mnemo-client".into()));
        return r;
    }
    if !req.path.starts_with("/v1") {
        return err("404 Not Found", "REST API 的路径以 /v1 开头");
    }
    let given = req.headers.get("authorization").and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer "))).map(str::trim);
    if !given.is_some_and(|g| same_secret(g, &token())) {
        let mut r = err("401 Unauthorized", "需要认证：请求头带 Authorization: Bearer <智忆 设置 → 连接器中心 里的 REST Token>");
        r.headers.push(("WWW-Authenticate".into(), "Bearer realm=\"mnemo-rest\"".into()));
        return r;
    }
    REQUESTS.fetch_add(1, Ordering::Relaxed);
    let args = match args_of(req) {
        Ok(a) => a,
        Err(e) => return err("400 Bad Request", &e),
    };
    let client = req.headers.get("x-mnemo-client").cloned().or_else(|| req.headers.get("origin").filter(|o| !is_local_origin(o)).cloned());
    let writer = format!("rest:{}", client.as_deref().unwrap_or("api"));
    let mut caller = Caller::from_args(&writer, client.as_deref(), &args, None);
    caller.conn_id = Some(mcp_tools::external_conn_id(&writer, caller.cwd.as_deref()));
    let out = handle_tracked(req.method.as_str(), req.path.as_str(), &args, &caller);
    match out {
        Ok(v) => Response::json("200 OK", json!({ "ok": true, "data": v })),
        Err((status, e)) => err(status, &e),
    }
}

/// 批量写入：每条可以单独带 force（和 MCP memory_write 一致）；全部失败时返回 422，不再当成功
fn write_items(conn: &rusqlite::Connection, args: &Value, c: &Caller) -> Result<Value, (&'static str, String)> {
    let items: Vec<Value> = match args["items"].as_array() {
        Some(a) if !a.is_empty() => a.clone(),
        _ => vec![args.clone()],
    };
    if items.len() > 10 {
        return Err(("400 Bad Request", "items 一次最多 10 条".into()));
    }
    let force = args["force"].as_bool().unwrap_or(false);
    let results: Vec<Value> = items
        .iter()
        .map(|it| {
            mcp_tools::write_one_in(conn, it, &c.writer, c.agent.clone(), c.cwd.clone(), c.session.clone(), c.conn_id.clone(), force || it["force"].as_bool() == Some(true))
                .unwrap_or_else(|e| json!({ "title": it["title"], "error": e }))
        })
        .collect();
    let errors: Vec<&str> = results.iter().filter_map(|r| r["error"].as_str()).collect();
    if errors.len() == results.len() {
        return Err(("422 Unprocessable Entity", format!("全部写入失败：{}", errors.join("；"))));
    }
    Ok(json!({ "results": results, "failed": errors.len() }))
}

/// 读写类端点也记进 tool_call（回声防护、使用统计和 MCP 一视同仁，08 第五节第 4 小节）
fn handle_tracked(method: &str, path: &str, args: &Value, c: &Caller) -> Result<Value, (&'static str, String)> {
    let tool = match (method, path) {
        ("POST", "/v1/memory/search") => "memory_search",
        ("POST", "/v1/memory/write") => "memory_write",
        ("POST", "/v1/daily/append") => "daily_append",
        ("GET" | "POST", "/v1/wiki") => "wiki_read",
        _ => return handle(method, path, args, c),
    };
    let Some(conn_id) = c.conn_id.clone() else { return handle(method, path, args, c) };
    let query = (tool == "memory_search").then(|| mcp_tools::queries_of(args).join(" | "));
    let mut status: &'static str = "400 Bad Request";
    mcp_tools::track_external(&conn_id, &c.writer, c.cwd.as_deref(), tool, args, args["topic"].as_str(), query.as_deref(), || {
        handle(method, path, args, c).map_err(|(st, e)| {
            status = st;
            e
        })
    })
    .map_err(|e| (status, e))
}

fn handle(method: &str, path: &str, args: &Value, c: &Caller) -> Result<Value, (&'static str, String)> {
    let bad = |e: String| ("400 Bad Request", e);
    let conn = || store::open().map_err(|e| ("500 Internal Server Error", e));
    match (method, path) {
        ("GET", "/v1/health") => Ok(json!({ "service": "mnemo", "version": env!("CARGO_PKG_VERSION") })),
        ("POST", "/v1/memory/search") => {
            let queries = mcp_tools::queries_of(args);
            if queries.is_empty() {
                return Err(bad("query 不能为空（或用 queries 给 1～3 种问法）".into()));
            }
            mcp_tools::search_core(&conn()?, &queries, args, c.cwd.clone()).map_err(bad)
        }
        ("POST", "/v1/memory/write") => {
            let out = write_items(&conn()?, args, c)?;
            std::thread::spawn(super::recall::embed_pending);
            Ok(out)
        }
        ("POST", "/v1/daily/append") => connect::daily_append(&conn()?, args, c).map_err(bad),
        ("GET" | "POST", "/v1/wiki") => connect::wiki_read(&conn()?, args, c).map_err(bad),
        ("GET", "/v1/profile") => {
            let category = match args["agent"].as_str() {
                Some(a) => profile::category_of(a),
                None => if args["category"].as_str() == Some("chat") { "chat" } else { "coding" },
            };
            let mut v = json!({ "category": category, "content": profile::compile(category) });
            let db = conn()?;
            // 目录范围（08 第九节）：范围外的调用方不给空间规则
            let allowed = super::connector::access(c.cwd.as_deref()) != super::connector::Access::Denied;
            if let Some(sp) = c.cwd.as_deref().filter(|_| allowed).and_then(|d| super::space::space_of_existing(&db, d)) {
                v["space"] = json!(sp);
                v["spaceRules"] = json!(profile::space_rules(&sp));
            }
            Ok(v)
        }
        (_, p) if ["/v1/health", "/v1/memory/search", "/v1/memory/write", "/v1/daily/append", "/v1/wiki", "/v1/profile"].contains(&p) => Err(("405 Method Not Allowed", format!("{p} 不支持 {method}"))),
        (_, p) => Err(("404 Not Found", format!("没有这个端点：{p}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller() -> Caller {
        Caller { writer: "rest:test".into(), agent: None, cwd: None, session: None, conn_id: None }
    }

    #[test]
    fn write_honors_item_force_and_fails_when_all_fail() {
        let conn = store::test_conn();
        let it = |title: &str| json!({ "kind": "project", "title": title, "description": format!("{title}，重试三次后放弃"), "body": "Why: 测试" });
        let first = write_items(&conn, &json!({ "items": [it("登录接口超时重试策略")] }), &caller()).unwrap();
        assert_eq!(first["results"][0]["status"], "added");
        // 相近的一条：不带 force 先问；条级 force 照样新增
        let mut near = it("登录接口超时的重试策略");
        near["description"] = json!("登录接口超时的重试策略，重试五次后放弃");
        let asked = write_items(&conn, &json!({ "items": [near.clone()] }), &caller()).unwrap();
        assert_eq!(asked["results"][0]["status"], "duplicate");
        near["force"] = json!(true);
        let forced = write_items(&conn, &json!({ "items": [near] }), &caller()).unwrap();
        assert_eq!(forced["results"][0]["status"], "added", "条级 force 生效");
        // 全部失败 → 422
        let bad = json!({ "items": [{ "kind": "random", "title": "x", "description": "y" }] });
        let e = write_items(&conn, &bad, &caller()).unwrap_err();
        assert_eq!(e.0, "422 Unprocessable Entity");
        // 部分失败仍 200，带失败数
        let mixed = json!({ "items": [{ "kind": "random", "title": "x", "description": "y" }, it("部署前先跑迁移脚本")] });
        assert_eq!(write_items(&conn, &mixed, &caller()).unwrap()["failed"], 1);
    }
}
