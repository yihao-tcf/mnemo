//! 界面（Tauri 命令 / devbridge）调用检索功能的统一入口：`dispatch(action, args)`。
//! 界面里的检索不写调用记录（调用记录只记 Agent 通过 MCP 的调用）。

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use super::embed::{self, ModelConfig};
use super::search::{self, SearchRequest};
use super::{index, journal};

pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("缺少参数 {key}"))
}

pub fn dispatch(action: &str, args: &Value, emit: Option<Emit>) -> Result<Value, String> {
    match action {
        "status" => Ok(status()),
        "sync" => {
            start_sync(emit);
            Ok(status())
        }
        "search" => {
            let req: SearchRequest = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            search::search(&req).map(|o| json!(o))
        }
        "inspect" => search::inspect(arg_str(args, "targetId")?, args["includeRaw"].as_bool().unwrap_or(false)),
        "traces" => {
            let conn = journal::open().map_err(|e| e.to_string())?;
            let list = journal::list_traces(&conn, args["limit"].as_i64().unwrap_or(100), args["offset"].as_i64().unwrap_or(0)).map_err(|e| e.to_string())?;
            Ok(json!(list))
        }
        "trace" => {
            let conn = journal::open().map_err(|e| e.to_string())?;
            let (summary, calls) = journal::trace_detail(&conn, arg_str(args, "traceId")?).map_err(|e| e.to_string())?.ok_or("没有这条链路")?;
            let previews = previews(calls.iter().flat_map(|c| c.results.iter().map(|r| r.target_id.clone())).collect());
            Ok(json!({ "trace": summary, "calls": calls, "previews": previews }))
        }
        "rebuild" => {
            index::forget_sources().map_err(|e| e.to_string())?;
            start_sync(emit);
            Ok(status())
        }
        "mcpInfo" => Ok(super::service::mcp_info(args["reveal"].as_bool().unwrap_or(false))),
        "regenerateToken" => {
            super::service::regenerate_token()?;
            Ok(super::service::mcp_info(true))
        }
        "presets" => Ok(json!(embed::presets())),
        "models" => Ok(json!(models())),
        "addModel" => {
            let model: ModelConfig = serde_json::from_value(args["model"].clone()).map_err(|e| e.to_string())?;
            embed::add_model(model, args["apiKey"].as_str().map(str::to_string)).map(|m| json!(m))
        }
        "updateModel" => update_model(arg_str(args, "modelId")?, &args["patch"]),
        "removeModel" => embed::remove_model(arg_str(args, "modelId")?).map(|_| json!(true)).map_err(|e| e.to_string()),
        "setApiKey" => {
            let id = arg_str(args, "modelId")?;
            embed::set_api_key(id, arg_str(args, "key")?)?;
            let mut m = embed::get_model(id).ok_or("没有这个模型")?;
            m.has_key = true;
            embed::save_model(&m).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        other => Err(format!("不支持的操作：{other}")),
    }
}

pub fn start_sync(emit: Option<Emit>) {
    std::thread::spawn(move || {
        let notify = |s: &index::SyncStatus| {
            if let Some(e) = &emit {
                e(json!(s));
            }
        };
        index::sync(&notify);
    });
}

/// MCP 程序的位置（和智忆本体放在一起；开发时在 target/debug 下）
pub fn mcp_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "mnemo-mcp.exe" } else { "mnemo-mcp" };
    exe.ancestors().skip(1).take(3).map(|d| d.join(name)).find(|p| p.is_file())
}

pub fn status() -> Value {
    let idx = index::status();
    let traces = journal::open().map(|c| c.query_row("SELECT COUNT(*) FROM retrieval_trace", [], |r| r.get::<_, i64>(0)).unwrap_or(0)).unwrap_or(0);
    let http = super::http::status();
    json!({ "index": idx, "traceCount": traces, "models": models(), "mcpHttp": http })
}

fn models() -> Vec<Value> {
    let role = embed::role_model_id();
    embed::list_models()
        .into_iter()
        .map(|m| {
            let active = role.as_deref() == Some(m.model_id.as_str());
            let local = m.is_local();
            let host = m.host();
            let mut v = json!(m);
            v["local"] = json!(local);
            v["host"] = json!(host);
            v["fingerprint"] = Value::Null;
            // 模型分工里选中的向量检索模型
            v["active"] = json!(active);
            v
        })
        .collect()
}

fn update_model(model_id: &str, patch: &Value) -> Result<Value, String> {
    let mut m = embed::get_model(model_id).ok_or("没有这个模型")?;
    if let Some(v) = patch["enabled"].as_bool() {
        if v && !m.is_local() && m.consent_at.is_none() {
            return Err("远程模型要先确认「内容会发送到这个服务」".into());
        }
        m.enabled = v;
    }
    if patch["consent"].as_bool() == Some(true) {
        m.consent_at = Some(journal::now_ms());
        m.enabled = true;
    }
    if let Some(w) = patch["weight"].as_f64() {
        m.weight = w.clamp(0.1, 2.0);
    }
    if let Some(c) = patch["minCosine"].as_f64() {
        m.min_cosine = c.clamp(0.0, 0.99);
    }
    if let Some(p) = patch["pricePerMtok"].as_f64() {
        m.price_per_mtok = Some(p.max(0.0));
    }
    if let Some(r) = patch["rpmLimit"].as_u64() {
        m.rpm_limit = (r > 0).then_some(r as u32);
    }
    if let Some(r) = patch["redact"].as_bool() {
        // 远程模型始终脱敏
        m.redact = r || !m.is_local();
    }
    if let Some(v) = patch["queryPrefix"].as_str() {
        m.query_prefix = v.to_string();
    }
    if let Some(v) = patch["docPrefix"].as_str() {
        m.doc_prefix = v.to_string();
    }
    if let Some(v) = patch["maxChars"].as_u64() {
        m.max_chars = (v as usize).clamp(200, 32_000);
    }
    if let Some(v) = patch["batchSize"].as_u64() {
        m.batch_size = (v as usize).clamp(1, 256);
    }
    embed::save_model(&m).map_err(|e| e.to_string())?;
    Ok(json!(m))
}

/// 片段的简要信息（链路时间线用）
pub fn previews(ids: Vec<String>) -> Value {
    let mut out = serde_json::Map::new();
    let Ok(conn) = index::open() else { return Value::Object(out) };
    for id in ids {
        if out.contains_key(&id) {
            continue;
        }
        let v = if id.starts_with("seg_") {
            conn.query_row(
                &format!(
                    "SELECT g.ask, g.reply, g.provider, g.project_dir, g.ended_at, g.first_msg_index, g.files_json, s.title, {}, g.session_id,
                        COALESCE(g.context, '')
                 FROM segment g LEFT JOIN session s ON s.session_id = g.session_id WHERE g.segment_id = ?1",
                    index::SEGMENT_SESSION_KEY
                ),
                [&id],
                |r| {
                    Ok(json!({
                        "ask": super::text::truncate_chars(&r.get::<_, Option<String>>(0)?.unwrap_or_default(), 400),
                        "reply": super::text::truncate_chars(&r.get::<_, Option<String>>(1)?.unwrap_or_default(), 600),
                        "agent": r.get::<_, String>(2)?, "projectDir": r.get::<_, Option<String>>(3)?,
                        "time": r.get::<_, Option<i64>>(4)?, "firstMsgIndex": r.get::<_, Option<i64>>(5)?,
                        "files": r.get::<_, Option<String>>(6)?.and_then(|j| serde_json::from_str::<Value>(&j).ok()),
                        "title": r.get::<_, Option<String>>(7)?, "sessionKey": r.get::<_, Option<String>>(8)?,
                        "sessionId": r.get::<_, String>(9)?,
                        "context": Some(r.get::<_, String>(10)?).filter(|c| !c.is_empty()),
                    }))
                },
            )
            .ok()
        } else {
            conn.query_row(
                "SELECT title, first_ask, last_reply, provider, project_dir, ended_at, session_key FROM session WHERE session_id = ?1",
                [&id],
                |r| {
                    Ok(json!({
                        "title": r.get::<_, Option<String>>(0)?, "ask": r.get::<_, Option<String>>(1)?, "reply": r.get::<_, Option<String>>(2)?,
                        "agent": r.get::<_, String>(3)?, "projectDir": r.get::<_, Option<String>>(4)?, "time": r.get::<_, Option<i64>>(5)?,
                        "sessionKey": r.get::<_, Option<String>>(6)?, "sessionId": id,
                    }))
                },
            )
            .ok()
        };
        if let Some(v) = v {
            out.insert(id, v);
        }
    }
    Value::Object(out)
}
