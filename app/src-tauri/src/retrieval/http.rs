//! HTTP 方式的 MCP 服务（MCP「Streamable HTTP」传输，协议 2025-06-18），由智忆本体托管。
//!
//! - 只有一个端点 `/mcp`：`POST` 发 JSON-RPC，回 `application/json`；`DELETE` 结束会话；不提供 SSE（`GET` 回 405）；
//! - `initialize` 的响应头带 `Mcp-Session-Id`，之后的请求都要带上；一个会话 = 一个 MCP 连接（调用记录按它归组），
//!   闲置 1 小时自动结束；
//! - 认证：开启时要求 `Authorization: Bearer <token>`，Token 见 `service::token`；
//! - 默认只监听 127.0.0.1；允许局域网时监听 0.0.0.0，此时强制认证（见 settings）；
//! - 浏览器发来的跨站请求（带非本机 `Origin`）在没开认证时拒绝，防 DNS 重绑定；
//! - 调用方目录：工具参数 `cwd`，或请求头 `X-Mnemo-Cwd`（在 initialize 时给出，整个会话沿用）。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use super::mcp::Server;
use crate::sync_utils::MutexExt;

const SESSION_IDLE: Duration = Duration::from_secs(60 * 60);
const MAX_BODY: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpStatus {
    pub running: bool,
    /// 实际监听的地址，如 127.0.0.1:7821
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub error: Option<String>,
    pub sessions: usize,
}

/// 当前在跑的监听：配置（是否局域网 + 端口）和代号；代号变了旧的监听自己退出
#[derive(Clone, PartialEq)]
struct Running {
    allow_lan: bool,
    port: u16,
}

static GENERATION: AtomicU64 = AtomicU64::new(0);
static STATE: LazyLock<Mutex<(Option<Running>, HttpStatus)>> = LazyLock::new(|| Mutex::new((None, HttpStatus::default())));

struct Session {
    server: Arc<Mutex<Server>>,
    last: Instant,
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn status() -> HttpStatus {
    let mut s = STATE.lock_recover().1.clone();
    s.sessions = SESSIONS.lock_recover().len();
    s
}

/// 按设置启动 / 停止 / 换端口。端口和监听范围没变时什么都不做（认证每次请求现读设置）
pub fn apply() {
    let cfg = crate::settings::load().retrieval.mcp;
    let want = cfg.http_enabled.then(|| Running { allow_lan: cfg.allow_lan, port: cfg.port });
    let mut state = STATE.lock_recover();
    if state.0 == want && (want.is_none() || state.1.running) {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    state.0 = want.clone();
    state.1 = HttpStatus::default();
    let Some(want) = want else {
        drop(state);
        close_all_sessions();
        return;
    };
    let host = if want.allow_lan { "0.0.0.0" } else { "127.0.0.1" };
    let addr = format!("{host}:{}", want.port);
    // 旧监听最多 100 毫秒后才释放端口，绑定失败时重试一会儿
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
        log::warn!("MCP HTTP 服务启动失败（{addr}）：{e}");
        state.1.error = Some(if e.contains("in use") || e.contains("占用") { format!("端口 {} 已被占用", want.port) } else { e });
        return;
    };
    let _ = listener.set_nonblocking(true);
    state.1.running = true;
    state.1.bind = Some(addr.clone());
    state.1.port = Some(want.port);
    drop(state);
    log::info!("MCP HTTP 服务监听 http://{addr}/mcp");
    std::thread::spawn(move || accept_loop(listener, generation));
}

fn accept_loop(listener: TcpListener, generation: u64) {
    while GENERATION.load(Ordering::SeqCst) == generation {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                std::thread::spawn(move || {
                    let _ = serve_connection(stream);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                log::warn!("MCP HTTP accept 失败：{e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn close_all_sessions() {
    let all: Vec<Session> = SESSIONS.lock_recover().drain().map(|(_, s)| s).collect();
    for s in all {
        s.server.lock_recover().close();
    }
}

fn sweep_idle_sessions() {
    let idle: Vec<Session> = {
        let mut map = SESSIONS.lock_recover();
        let ids: Vec<String> = map.iter().filter(|(_, s)| s.last.elapsed() > SESSION_IDLE).map(|(k, _)| k.clone()).collect();
        ids.into_iter().filter_map(|k| map.remove(&k)).collect()
    };
    for s in idle {
        s.server.lock_recover().close();
    }
}

// ─── HTTP ──────────────────────────────────────────────────────────────────

pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) headers: HashMap<String, String>,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct Response {
    pub(crate) status: &'static str,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

impl Response {
    pub(crate) fn json(status: &'static str, body: Value) -> Self {
        Response { status, headers: vec![("Content-Type".into(), "application/json".into())], body: body.to_string() }
    }

    pub(crate) fn empty(status: &'static str) -> Self {
        Response { status, headers: vec![], body: String::new() }
    }

    fn rpc_error(status: &'static str, code: i64, message: &str) -> Self {
        Self::json(status, json!({ "jsonrpc": "2.0", "id": null, "error": { "code": code, "message": message } }))
    }
}

/// 一条 TCP 连接上可以连续发多个请求（keep-alive）
fn serve_connection(stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let Some(req) = read_request(&mut reader)? else { return Ok(()) };
        let keep_alive = !req.headers.get("connection").is_some_and(|c| c.eq_ignore_ascii_case("close"));
        let origin = req.headers.get("origin").cloned();
        let mut resp = route(&req);
        // 浏览器里的 MCP 客户端（如 Inspector）要跨域头
        if let Some(o) = origin {
            resp.headers.push(("Access-Control-Allow-Origin".into(), o));
            resp.headers.push(("Access-Control-Expose-Headers".into(), "Mcp-Session-Id".into()));
            resp.headers.push(("Vary".into(), "Origin".into()));
        }
        write_response(&mut writer, &resp, keep_alive)?;
        if !keep_alive {
            return Ok(());
        }
    }
}

pub(crate) fn read_request(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default().trim_end_matches('/').to_string();
    let query = target.split_once('?').map(|(_, q)| q.to_string()).unwrap_or_default();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if length > MAX_BODY {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "请求体太大"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(Request { method, path, query, headers, body }))
}

pub(crate) fn write_response(w: &mut TcpStream, resp: &Response, keep_alive: bool) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\n", resp.status, resp.body.len());
    head.push_str(if keep_alive { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    for (k, v) in &resp.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes())?;
    w.write_all(resp.body.as_bytes())?;
    w.flush()
}

pub(crate) fn is_local_origin(origin: &str) -> bool {
    let host = url::Url::parse(origin).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1") || host.ends_with(".localhost")
}

/// 常量时间比较，避免按响应时间猜 Token
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn route(req: &Request) -> Response {
    if req.path != "/mcp" {
        return Response::json("404 Not Found", json!({ "error": "MCP 端点是 /mcp" }));
    }
    if req.method == "OPTIONS" {
        let mut r = Response::empty("204 No Content");
        r.headers.push(("Access-Control-Allow-Methods".into(), "POST, DELETE, OPTIONS".into()));
        r.headers.push(("Access-Control-Allow-Headers".into(), "content-type, authorization, mcp-session-id, mcp-protocol-version, x-mnemo-cwd".into()));
        return r;
    }
    let cfg = crate::settings::load().retrieval.mcp;
    let auth = cfg.auth_enabled || cfg.allow_lan;
    if let Some(origin) = req.headers.get("origin") {
        if !auth && !is_local_origin(origin) {
            return Response::rpc_error("403 Forbidden", -32001, "不接受来自其他网站的请求（开启认证后可以）");
        }
    }
    if auth {
        let given = req.headers.get("authorization").and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer "))).map(str::trim);
        if !given.is_some_and(|g| same_secret(g, &super::service::token())) {
            let mut r = Response::rpc_error("401 Unauthorized", -32001, "需要认证：请求头带 Authorization: Bearer <智忆设置里的 Token>");
            r.headers.push(("WWW-Authenticate".into(), "Bearer realm=\"mnemo\"".into()));
            return r;
        }
    }
    match req.method.as_str() {
        "POST" => post(req),
        "DELETE" => {
            let Some(id) = req.headers.get("mcp-session-id") else { return Response::rpc_error("400 Bad Request", -32600, "缺少 Mcp-Session-Id") };
            match SESSIONS.lock_recover().remove(id) {
                Some(s) => {
                    s.server.lock_recover().close();
                    Response::empty("200 OK")
                }
                None => Response::rpc_error("404 Not Found", -32001, "会话不存在或已过期"),
            }
        }
        _ => {
            let mut r = Response::rpc_error("405 Method Not Allowed", -32600, "只支持 POST / DELETE（不提供 SSE 流）");
            r.headers.push(("Allow".into(), "POST, DELETE, OPTIONS".into()));
            r
        }
    }
}

fn post(req: &Request) -> Response {
    let msg: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return Response::rpc_error("400 Bad Request", -32700, &format!("解析失败：{e}")),
    };
    let messages: Vec<Value> = match &msg {
        Value::Array(a) => a.clone(),
        _ => vec![msg.clone()],
    };
    if messages.is_empty() {
        return Response::rpc_error("400 Bad Request", -32600, "空请求");
    }
    let initializing = messages.iter().any(|m| m["method"] == "initialize");
    let (session_id, server) = if initializing {
        sweep_idle_sessions();
        let cwd = req.headers.get("x-mnemo-cwd").filter(|c| !c.is_empty()).cloned();
        let server = match Server::with_cwd(cwd) {
            Ok(s) => Arc::new(Mutex::new(s)),
            Err(e) => return Response::rpc_error("500 Internal Server Error", -32603, &format!("打开调用记录库失败：{e}")),
        };
        let id = super::service::random_hex(16);
        SESSIONS.lock_recover().insert(id.clone(), Session { server: server.clone(), last: Instant::now() });
        (id, server)
    } else {
        let Some(id) = req.headers.get("mcp-session-id") else {
            return Response::rpc_error("400 Bad Request", -32600, "缺少 Mcp-Session-Id：请先发 initialize");
        };
        let mut map = SESSIONS.lock_recover();
        let Some(s) = map.get_mut(id) else {
            return Response::rpc_error("404 Not Found", -32001, "会话不存在或已过期，请重新 initialize");
        };
        s.last = Instant::now();
        (id.clone(), s.server.clone())
    };
    let replies: Vec<Value> = {
        let mut server = server.lock_recover();
        messages.iter().filter_map(|m| server.handle(m)).collect()
    };
    let mut resp = if replies.is_empty() {
        // 只有通知 / 响应
        Response::empty("202 Accepted")
    } else if msg.is_array() {
        Response::json("200 OK", Value::Array(replies))
    } else {
        Response::json("200 OK", replies.into_iter().next().unwrap_or(Value::Null))
    };
    if initializing {
        resp.headers.push(("Mcp-Session-Id".into(), session_id));
    }
    resp
}
