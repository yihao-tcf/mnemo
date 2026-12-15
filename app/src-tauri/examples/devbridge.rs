//! 开发用：把真实的会话后端以 HTTP 暴露在 127.0.0.1:1421，供浏览器里预览界面时使用
//! （前端开发模式下没有 Tauri 时，`src/dev/tauriShim.ts` 会把命令转发到这里）。
//! 只监听本机回环地址，只读，不随应用发布。运行：`cargo run --example devbridge`
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use mnemo_lib::session_manager::{self, cache::chunk_ranges, content, model::TranscriptChunk};
use serde_json::{json, Value};

fn main() {
    // 端口默认 1421，可用 MNEMO_DEVBRIDGE_PORT 改（前端对应 VITE_DEVBRIDGE_PORT）
    let port = std::env::var("MNEMO_DEVBRIDGE_PORT").unwrap_or_else(|_| "1421".into());
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap_or_else(|_| panic!("端口 {port} 被占用"));
    println!("devbridge 监听 http://127.0.0.1:{port}");
    // 和桌面版一样：定时同步检索索引、按设置开启 HTTP 方式的 MCP 服务
    mnemo_lib::diag_log::init("devbridge");
    mnemo_lib::retrieval::service::start(None);
    mnemo_lib::memory::start_background();
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle(stream);
        });
    }
}

fn handle(mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    // 只允许本机的预览页面；改了前端端口时用 MNEMO_DEVBRIDGE_ORIGIN 指定
    let origin = std::env::var("MNEMO_DEVBRIDGE_ORIGIN").unwrap_or_else(|_| "http://localhost:1420".into());
    let cors = format!("Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Headers: content-type\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\n");
    if request_line.starts_with("OPTIONS") {
        return stream.write_all(format!("HTTP/1.1 204 No Content\r\n{cors}Content-Length: 0\r\n\r\n").as_bytes());
    }
    let cmd = request_line
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.strip_prefix("/invoke/"))
        .unwrap_or("")
        .to_string();
    let args: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let (status, payload) = match dispatch(&cmd, &args) {
        Ok(v) => ("200 OK", v),
        Err(e) => ("500 Internal Server Error", json!(e)),
    };
    let text = payload.to_string();
    stream.write_all(
        format!(
            "HTTP/1.1 {status}\r\n{cors}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        )
        .as_bytes(),
    )
}

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

fn dispatch(cmd: &str, args: &Value) -> Result<Value, String> {
    // 用量统计（移植自 cc-switch）
    if let Some(result) = mnemo_lib::usage_commands::dispatch(cmd, args) {
        return result;
    }
    // MCP / Skill 管理（移植自 cc-switch）
    if let Some(result) = mnemo_lib::ext_commands::devbridge_dispatch(cmd, args) {
        return result;
    }
    let to_value = |v: &dyn erased::Ser| v.to_value();
    match cmd {
        "list_sessions" => {
            let sessions = session_manager::scan_sessions();
            let workspaces = mnemo_lib::workspace::resolve_all(sessions.iter().filter_map(|s| s.project_dir.clone()));
            Ok(json!({ "sessions": sessions, "workspaces": workspaces }))
        }
        // 流式读取：一次返回全部分块，前端垫片依次派发
        "stream_session_messages" => {
            let mut chunks = Vec::new();
            match session_manager::load_transcript(arg(args, "providerId"), arg(args, "sourcePath")) {
                Err(message) => chunks.push(to_value(&TranscriptChunk::Error { message: &message })),
                Ok(loaded) => {
                    let t = &loaded.transcript;
                    chunks.push(to_value(&TranscriptChunk::Header {
                        total: t.messages.len(),
                        turns: &t.turns,
                        cached: loaded.cached,
                        parse_ms: loaded.parse_ms,
                    }));
                    for (start, end) in chunk_ranges(&t.message_bytes) {
                        chunks.push(to_value(&TranscriptChunk::Messages { start, messages: &t.messages[start..end] }));
                    }
                    chunks.push(to_value(&TranscriptChunk::Done { payload_bytes: t.approx_bytes as u64 }));
                }
            }
            Ok(Value::Array(chunks))
        }
        "get_session_block_content" => {
            let source = content::validate_source(arg(args, "providerId"), arg(args, "sourcePath"))?;
            let r = serde_json::from_value(args["contentRef"].clone()).map_err(|e| e.to_string())?;
            let full = content::resolve_content_ref(&source, &r)?;
            let offset = args.get("offset").and_then(Value::as_u64).map(|v| v as u32);
            let limit = args.get("limit").and_then(Value::as_u64).map(|v| v as u32);
            Ok(serde_json::to_value(content::paginate(&full, offset, limit)).unwrap())
        }
        "sync_session_index" => Ok(serde_json::to_value(session_manager::search::start_sync(|_| {})).unwrap()),
        "search_session_content" => {
            let providers = args.get("providerIds").and_then(|v| serde_json::from_value(v.clone()).ok());
            Ok(serde_json::to_value(session_manager::search::search(
                arg(args, "query"),
                providers,
                session_manager::search::DEFAULT_LIMIT,
            ))
            .unwrap())
        }
        "get_app_settings" | "save_app_settings" => {
            if cmd == "save_app_settings" {
                let next = serde_json::from_value(args["settings"].clone()).map_err(|e| e.to_string())?;
                mnemo_lib::settings::save(next)?;
                mnemo_lib::retrieval::service::settings_changed();
                mnemo_lib::memory::settings_changed();
            }
            Ok(mnemo_lib::settings_payload_json())
        }
        "list_agent_memories" => Ok(serde_json::to_value(mnemo_lib::agent_memory::list()).unwrap()),
        "read_agent_memory" => mnemo_lib::agent_memory::read(arg(args, "path")).map(|d| serde_json::to_value(d).unwrap()),
        "retrieval_call" => mnemo_lib::retrieval::api::dispatch(arg(args, "action"), &args["args"], None),
        "memory_call" => mnemo_lib::memory::api::dispatch(arg(args, "action"), &args["args"]),
        "data_call" => mnemo_lib::data_store::dispatch(arg(args, "action"), &args["args"]),
        // 写操作（剪贴板、保存对话框、终端、外链）在浏览器预览里不执行
        other => Err(format!("devbridge 不支持 {other}（只在桌面应用里可用）")),
    }
}

mod erased {
    pub trait Ser {
        fn to_value(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Ser for T {
        fn to_value(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap()
        }
    }
}
