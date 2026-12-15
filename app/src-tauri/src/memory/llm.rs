//! 模型服务（大模型）：每日整理、报告、Dreaming、对话助手都用它。
//!
//! - 服务存 `mnemo.db` 的 `llm_provider`（配置 JSON），API Key 存系统钥匙串（`mnemo-llm`，账号 = 服务 ID），不返回给界面；
//! - 协议：ANTHROPIC 走 Messages API（`{base}/v1/messages`），OPENAI / OPENAI_COMPAT / OLLAMA 走 Chat Completions（`{base}/chat/completions`）；
//! - 深度思考参数按「发送方式」（thinking style）发；
//! - 模型配置（上下文窗口、能力、思考档位、检测结果）由界面维护，这里只校验关键字段、原样保存。

use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::retrieval::journal;

const KEYRING_SERVICE: &str = "mnemo-llm";
const TYPES: [&str; 4] = ["ANTHROPIC", "OPENAI", "OPENAI_COMPAT", "OLLAMA"];
const STYLES: [&str; 8] = ["anthropic", "openai-effort", "qwen", "thinking-type", "minimax", "openrouter", "tags", "none"];
const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// ANTHROPIC / OPENAI / OPENAI_COMPAT / OLLAMA
    #[serde(rename = "type")]
    pub kind: String,
    pub base_url: String,
    pub has_key: bool,
    /// 模型配置（结构见前端 `AiModelConfig`）
    pub models: Vec<Value>,
    pub enabled: bool,
    pub vendor: Option<String>,
    pub thinking_style: String,
    pub echo_reasoning: bool,
    pub updated_at: i64,
}

/// 界面提交的表单。`apiKey`：缺省 = 不修改，null / 空串 = 清除
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderInput {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub base_url: String,
    #[serde(deserialize_with = "double_option")]
    pub api_key: Option<Option<String>>,
    pub models: Vec<Value>,
    pub enabled: Option<bool>,
    pub vendor: Option<String>,
    pub thinking_style: Option<String>,
    pub echo_reasoning: Option<bool>,
}

fn double_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

pub fn default_base_url(kind: &str) -> &'static str {
    match kind {
        "ANTHROPIC" => "https://api.anthropic.com",
        "OPENAI" => "https://api.openai.com/v1",
        "OLLAMA" => "http://localhost:11434/v1",
        _ => "",
    }
}

fn default_style(kind: &str) -> &'static str {
    match kind {
        "ANTHROPIC" => "anthropic",
        "OPENAI" => "openai-effort",
        "OLLAMA" => "openai-effort",
        _ => "none",
    }
}

pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS llm_provider (
             provider_id TEXT PRIMARY KEY, config_json TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );",
    )
}

fn open() -> Result<Connection, String> {
    let conn = journal::open().map_err(|e| e.to_string())?;
    ensure_schema(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

pub fn list() -> Result<Vec<Provider>, String> {
    let conn = open()?;
    let mut stmt = conn.prepare("SELECT config_json FROM llm_provider ORDER BY created_at").map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect();
    Ok(rows.into_iter().filter_map(|j| serde_json::from_str(&j).ok()).collect())
}

pub fn get(id: &str) -> Result<Option<Provider>, String> {
    let conn = open()?;
    let row: Option<String> = conn
        .query_row("SELECT config_json FROM llm_provider WHERE provider_id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row.and_then(|j| serde_json::from_str(&j).ok()))
}

fn validate(input: &ProviderInput) -> Result<Provider, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("请填写名称".into());
    }
    if !TYPES.contains(&input.kind.as_str()) {
        return Err("不支持的提供商类型".into());
    }
    let base = input.base_url.trim();
    let base = if base.is_empty() { default_base_url(&input.kind) } else { base };
    let base_url = base.trim_end_matches('/').to_string();
    let parsed_url = url::Url::parse(&base_url).map_err(|_| "接口地址格式不对，必须以 http:// 或 https:// 开头".to_string())?;
    if !matches!(parsed_url.scheme(), "http" | "https") || parsed_url.host_str().is_none() || parsed_url.query().is_some() || parsed_url.fragment().is_some() || base_url.contains(char::is_whitespace) {
        return Err("接口地址必须以 http:// 或 https:// 开头（不能带查询参数或空白）".into());
    }
    if input.models.is_empty() {
        return Err("至少添加一个模型".into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut models = Vec::new();
    for m in &input.models {
        let mut m = m.as_object().cloned().ok_or("模型配置格式不对")?;
        let id = m.get("id").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
        if id.is_empty() {
            return Err("模型 ID 不能为空".into());
        }
        if !ids.insert(id.clone()) {
            return Err(format!("模型 {id} 重复"));
        }
        let ctx = m.get("contextWindow").and_then(Value::as_f64).unwrap_or(0.0).floor();
        let out = m.get("maxOutput").and_then(Value::as_f64).unwrap_or(0.0).floor();
        if !(1000.0..=100_000_000.0).contains(&ctx) {
            return Err(format!("模型 {id} 的上下文窗口不合法"));
        }
        if !(256.0..=ctx).contains(&out) {
            return Err(format!("模型 {id} 的最大输出不合法"));
        }
        m.insert("id".into(), json!(id));
        m.insert("contextWindow".into(), json!(ctx as i64));
        m.insert("maxOutput".into(), json!(out as i64));
        if m.get("reasoning").and_then(Value::as_str).is_none() {
            m.insert("reasoning".into(), json!(infer_reasoning(&input.kind, &id)));
        }
        models.push(Value::Object(m));
    }
    let style = input
        .thinking_style
        .as_deref()
        .filter(|s| STYLES.contains(s))
        .unwrap_or_else(|| default_style(&input.kind))
        .to_string();
    Ok(Provider {
        id: String::new(),
        name,
        kind: input.kind.clone(),
        base_url,
        has_key: false,
        models,
        enabled: input.enabled != Some(false),
        vendor: input.vendor.clone().filter(|v| !v.trim().is_empty()),
        thinking_style: style,
        echo_reasoning: input.echo_reasoning.unwrap_or(false),
        updated_at: journal::now_ms(),
    })
}

/// 按模型 ID 推断是否支持思考
fn infer_reasoning(kind: &str, id: &str) -> &'static str {
    let l = id.to_lowercase();
    if kind == "ANTHROPIC" && (l.contains("opus") || l.contains("sonnet") || l.contains("haiku-5") || l.contains("fable")) {
        return "optional";
    }
    if l.contains("reasoner") || l.contains("-r1") || l.contains("qwq") || l.contains("thinking") {
        return "always";
    }
    "none"
}

fn key_entry(id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, id).map_err(|e| e.to_string())
}

// 测试环境（`MNEMO_NO_KEYCHAIN=1`，HOME 指到临时目录时系统钥匙串不可用）：Key 存在 ~/.mnemo/llm-keys.json（仅本人可读）
fn key_file() -> std::path::PathBuf {
    crate::config::get_app_config_dir().join("llm-keys.json")
}

fn file_keys() -> serde_json::Map<String, Value> {
    file_keys_at(&key_file())
}

fn file_keys_at(p: &std::path::Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_file_keys(keys: &serde_json::Map<String, Value>) -> Result<(), String> {
    write_file_keys_at(&key_file(), keys)
}

fn write_file_keys_at(p: &std::path::Path, keys: &serde_json::Map<String, Value>) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(p, serde_json::to_string(keys).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn set_key(id: &str, key: &str) -> Result<(), String> {
    if super::rest::keychain_on() {
        return key_entry(id)?.set_password(key).map_err(|e| format!("API Key 保存到钥匙串失败：{e}"));
    }
    let mut keys = file_keys();
    keys.insert(id.to_string(), json!(key));
    write_file_keys(&keys)
}

fn delete_key(id: &str) {
    if super::rest::keychain_on() {
        let _ = key_entry(id).and_then(|e| e.delete_credential().map_err(|e| e.to_string()));
        return;
    }
    remove_file_key_at(&key_file(), id);
}

fn remove_file_key_at(p: &std::path::Path, id: &str) {
    let mut keys = file_keys_at(p);
    if keys.remove(id).is_some() {
        let _ = write_file_keys_at(p, &keys);
    }
}

pub fn read_key(id: &str) -> Option<String> {
    if !super::rest::keychain_on() {
        return file_keys().get(id).and_then(Value::as_str).map(str::to_string).filter(|k| !k.is_empty());
    }
    key_entry(id).ok()?.get_password().ok().filter(|k| !k.is_empty())
}

pub fn save(id: Option<&str>, input: &ProviderInput) -> Result<Provider, String> {
    let mut p = validate(input)?;
    let conn = open()?;
    let now = journal::now_ms();
    let (id, created) = match id.filter(|s| !s.is_empty()) {
        Some(id) => {
            let current = get(id)?.ok_or("模型服务不存在")?;
            p.has_key = current.has_key;
            (id.to_string(), None)
        }
        None => (journal::new_id("p_"), Some(now)),
    };
    p.id = id.clone();
    match &input.api_key {
        None => {}
        Some(Some(k)) if !k.trim().is_empty() => {
            set_key(&id, k.trim())?;
            p.has_key = true;
        }
        Some(_) => {
            delete_key(&id);
            p.has_key = false;
        }
    }
    let json = serde_json::to_string(&p).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO llm_provider (provider_id, config_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT(provider_id) DO UPDATE SET config_json = excluded.config_json, updated_at = excluded.updated_at",
        params![id, json, created.unwrap_or(now)],
    )
    .map_err(|e| e.to_string())?;
    Ok(p)
}

pub fn delete(id: &str) -> Result<(), String> {
    let conn = open()?;
    conn.execute("DELETE FROM llm_provider WHERE provider_id = ?1", [id]).map_err(|e| e.to_string())?;
    delete_key(id);
    // 清理设置里引用了这个服务的模型分工，避免残留失效引用导致无法回退到默认模型
    let mut s = crate::settings::load();
    let mut changed = false;
    for slot in [
        &mut s.memory.summary_model,
        &mut s.memory.report_model,
        &mut s.memory.vector_model,
        &mut s.memory.dream_model,
        &mut s.memory.assistant_model,
    ] {
        if slot.as_ref().is_some_and(|m| m.provider_id == id) {
            *slot = None;
            changed = true;
        }
    }
    if s.memory.provider_order.iter().any(|p| p == id) {
        s.memory.provider_order.retain(|p| p != id);
        changed = true;
    }
    if changed {
        let _ = crate::settings::save(s);
    }
    Ok(())
}

/// 调用时用的模型：服务 + Key + 模型配置
#[derive(Debug, Clone)]
pub struct Resolved {
    pub provider: Provider,
    pub api_key: Option<String>,
    pub model: Value,
}

impl Resolved {
    pub fn model_id(&self) -> &str {
        self.model["id"].as_str().unwrap_or_default()
    }
    pub fn label(&self) -> String {
        format!("{}/{}", self.provider.name, self.model_id())
    }
    fn anthropic(&self) -> bool {
        self.provider.kind == "ANTHROPIC"
    }
    /// 本机服务（发送前只做基础脱敏）
    pub fn is_local(&self) -> bool {
        let host = url::Url::parse(&self.provider.base_url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]") || host.ends_with(".local")
    }
    /// 模型能给的最大输出上限（打开思考时思考也算输出，4096 这种默认值会被用光）
    pub fn output_cap(&self, floor: u32) -> u64 {
        const DEFAULT_OUTPUT_CAP: u64 = 16_384;
        self.model["maxOutput"].as_u64().unwrap_or(DEFAULT_OUTPUT_CAP).max(floor as u64)
    }
}

/// 按设置里选的模型解析（带 Key）；找不到或停用时报错
pub fn resolve(provider_id: &str, model_id: &str) -> Result<Resolved, String> {
    let provider = get(provider_id)?.ok_or("选择的模型服务不存在，请在「设置 → 模型」里重新选择")?;
    if !provider.enabled {
        return Err(format!("模型服务「{}」已停用", provider.name));
    }
    let model = provider.models.iter().find(|m| m["id"].as_str() == Some(model_id)).cloned().ok_or_else(|| format!("「{}」里没有模型 {model_id}", provider.name))?;
    Ok(Resolved { api_key: read_key(provider_id), provider, model })
}

fn same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (url::Url::parse(a), url::Url::parse(b)) else {
        return false;
    };
    ua.scheme() == ub.scheme() && ua.host_str() == ub.host_str() && ua.port_or_known_default() == ub.port_or_known_default()
}

/// 测试连接 / 拉取模型 / 检测能力：按表单（可能还没保存）构造，没填 Key 时仅在同源（scheme/host/port 一致）下沿用已保存的
pub fn resolve_draft(id: Option<&str>, input: &ProviderInput, model_id: Option<&str>) -> Result<Resolved, String> {
    let mut input = input.clone();
    if input.models.is_empty() {
        input.models = vec![json!({ "id": model_id.unwrap_or("__probe__"), "contextWindow": 8000, "maxOutput": 1000 })];
    }
    let mut provider = validate(&input)?;
    provider.id = id.unwrap_or("__draft__").to_string();
    let api_key = match &input.api_key {
        Some(Some(k)) if !k.trim().is_empty() => Some(k.trim().to_string()),
        Some(_) => None,
        None => match id.and_then(|pid| get(pid).ok().flatten()) {
            Some(saved) if same_origin(&saved.base_url, &provider.base_url) => read_key(&saved.id),
            Some(saved) if saved.has_key => {
                return Err("接口地址已变更，为防止泄露原 API Key，请重新填写 API Key 后再测试".into());
            }
            _ => None,
        },
    };
    provider.has_key = api_key.is_some();
    let model = model_id
        .and_then(|mid| provider.models.iter().find(|m| m["id"].as_str() == Some(mid)).cloned())
        .or_else(|| model_id.map(|mid| json!({ "id": mid, "contextWindow": 8000, "maxOutput": 1000 })))
        .unwrap_or_else(|| provider.models[0].clone());
    Ok(Resolved { provider, api_key, model })
}

// ─── 请求 ────────────────────────────────────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct Reply {
    /// 0 = 没连上
    pub status: u16,
    pub error: String,
    pub text: String,
    pub reasoning: String,
    pub tool_calls: usize,
    /// 输入 Token（含命中缓存的部分）
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// 输入里命中缓存的部分 / 写入缓存的部分（接口不报时为 0）
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// 达到输出上限被截断（OpenAI `finish_reason: length`、Anthropic `stop_reason: max_tokens`）
    pub truncated: bool,
}

/// OpenAI 兼容接口的缓存命中：OpenAI `prompt_tokens_details.cached_tokens`、DeepSeek `prompt_cache_hit_tokens`
fn openai_cache_read(u: &Value) -> u64 {
    u["prompt_tokens_details"]["cached_tokens"].as_u64().or_else(|| u["prompt_cache_hit_tokens"].as_u64()).unwrap_or(0)
}

/// Anthropic 的用量：`input_tokens` 不含缓存，这里换算成含缓存的总输入；返回 (总输入, 缓存读取, 缓存写入)
fn anthropic_input(u: &Value) -> (u64, u64, u64) {
    let read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let write = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    (u["input_tokens"].as_u64().unwrap_or(0) + read + write, read, write)
}

#[derive(Default)]
struct Request<'a> {
    prompt: &'a str,
    system: Option<&'a str>,
    /// (base64, 是否纯 base64)
    image: Option<(&'a str, bool)>,
    tools: bool,
    max_tokens: u64,
    extra: Option<Value>,
}

const TOOL_NAME: &str = "get_magic_number";
const TOOL_DESC: &str = "返回今天的幸运数字。用户问幸运数字时必须调用这个工具。";

fn send(r: &Resolved, q: &Request, timeout: Duration) -> Reply {
    let base = r.provider.base_url.trim_end_matches('/');
    let mut body: Map<String, Value>;
    let url;
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();
    let mut req;
    if r.anthropic() {
        url = format!("{base}/v1/messages");
        req = agent.post(&url).set("anthropic-version", "2023-06-01").set("content-type", "application/json");
        if let Some(k) = &r.api_key {
            req = req.set("x-api-key", k);
        }
        let mut content = vec![json!({ "type": "text", "text": q.prompt })];
        if let Some((data, _)) = q.image {
            content.insert(0, json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } }));
        }
        body = json!({ "model": r.model_id(), "max_tokens": q.max_tokens, "messages": [{ "role": "user", "content": content }] }).as_object().cloned().unwrap_or_default();
        if let Some(s) = q.system {
            body.insert("system".into(), json!(s));
        }
        if q.tools {
            body.insert("tools".into(), json!([{ "name": TOOL_NAME, "description": TOOL_DESC, "input_schema": { "type": "object", "properties": {}, "required": [] } }]));
        }
    } else {
        url = format!("{base}/chat/completions");
        req = agent.post(&url).set("content-type", "application/json");
        if let Some(k) = &r.api_key {
            req = req.set("authorization", &format!("Bearer {k}"));
        }
        let content = match q.image {
            Some((data, raw)) => json!([
                { "type": "text", "text": q.prompt },
                { "type": "image_url", "image_url": { "url": if raw { data.to_string() } else { format!("data:image/png;base64,{data}") } } }
            ]),
            None => json!(q.prompt),
        };
        let mut messages = Vec::new();
        if let Some(s) = q.system {
            messages.push(json!({ "role": "system", "content": s }));
        }
        messages.push(json!({ "role": "user", "content": content }));
        body = json!({ "model": r.model_id(), "max_tokens": q.max_tokens, "stream": false, "messages": messages }).as_object().cloned().unwrap_or_default();
        if q.tools {
            body.insert(
                "tools".into(),
                json!([{ "type": "function", "function": { "name": TOOL_NAME, "description": TOOL_DESC, "parameters": { "type": "object", "properties": {}, "required": [] } } }]),
            );
        }
    }
    if let Some(Value::Object(extra)) = &q.extra {
        for (k, v) in extra {
            body.insert(k.clone(), v.clone());
        }
    }
    match req.send_json(Value::Object(body)) {
        Ok(resp) => {
            let status = resp.status();
            let j: Value = resp.into_json().unwrap_or(Value::Null);
            let mut reply = if r.anthropic() { parse_anthropic(&j) } else { parse_openai(&j) };
            reply.status = status;
            reply
        }
        Err(ureq::Error::Status(code, resp)) => {
            let raw = resp.into_string().unwrap_or_default();
            let j: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            Reply { status: code, error: error_of(&j, &raw), ..Default::default() }
        }
        Err(ureq::Error::Transport(t)) => {
            let msg = t.to_string();
            let error = if msg.to_lowercase().contains("timed out") { format!("等待超时（{} 秒）", timeout.as_secs()) } else { format!("连不上接口：{msg}") };
            Reply { status: 0, error, ..Default::default() }
        }
    }
}

fn parse_openai(j: &Value) -> Reply {
    let msg = &j["choices"][0]["message"];
    let mut text = match &msg["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<String>(),
        _ => String::new(),
    };
    let mut reasoning = msg["reasoning_content"].as_str().or_else(|| msg["reasoning"].as_str()).unwrap_or_default().to_string();
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<think>") {
        match rest.find("</think>") {
            Some(end) => {
                if reasoning.is_empty() {
                    reasoning = rest[..end].to_string();
                }
                text = rest[end + "</think>".len()..].trim_start().to_string();
            }
            // 没闭合：整段都是思考，正文留空（和流式的 finish 一致）
            None => {
                if reasoning.is_empty() {
                    reasoning = rest.trim().to_string();
                }
                text = String::new();
            }
        }
    }
    if reasoning.is_empty() && j["usage"]["completion_tokens_details"]["reasoning_tokens"].as_u64().unwrap_or(0) > 0 {
        reasoning = "（接口没有返回思考内容，但用量里有思考 token）".into();
    }
    Reply {
        text,
        reasoning,
        tool_calls: msg["tool_calls"].as_array().map(Vec::len).unwrap_or(0),
        input_tokens: j["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: j["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: openai_cache_read(&j["usage"]),
        truncated: j["choices"][0]["finish_reason"] == "length",
        ..Default::default()
    }
}

fn parse_anthropic(j: &Value) -> Reply {
    let blocks = j["content"].as_array().cloned().unwrap_or_default();
    let (input_tokens, cache_read_tokens, cache_write_tokens) = anthropic_input(&j["usage"]);
    let of = |t: &[&str]| blocks.iter().filter(|b| t.contains(&b["type"].as_str().unwrap_or_default())).collect::<Vec<_>>();
    Reply {
        text: of(&["text"]).iter().filter_map(|b| b["text"].as_str()).collect(),
        reasoning: of(&["thinking", "redacted_thinking"]).iter().map(|b| b["thinking"].as_str().unwrap_or("（加密的思考内容）")).collect(),
        tool_calls: of(&["tool_use"]).len(),
        input_tokens,
        output_tokens: j["usage"]["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens,
        cache_write_tokens,
        truncated: j["stop_reason"] == "max_tokens",
        ..Default::default()
    }
}

fn error_of(j: &Value, raw: &str) -> String {
    let m = j["error"]["message"].as_str().or_else(|| j["error"].as_str()).or_else(|| j["message"].as_str()).or_else(|| j["msg"].as_str());
    crate::retrieval::text::truncate_chars(m.unwrap_or(raw.trim()), 200)
}

pub fn describe_status(a: &Reply) -> String {
    let tail = if a.error.is_empty() { String::new() } else { format!("：{}", a.error) };
    match a.status {
        0 => a.error.clone(),
        401 | 403 => format!("API Key 无效或没有权限（{}）{tail}", a.status),
        404 => format!("模型或接口地址不存在（404）{tail}"),
        429 => format!("请求太频繁或额度不足（429）{tail}"),
        s => format!("HTTP {s}{tail}"),
    }
}

// ─── 各厂商的思考参数 ────────────────────────────────────────

fn off_params(style: &str, model_id: &str) -> Option<Value> {
    Some(match style {
        "openai-effort" => json!({ "reasoning_effort": "none" }),
        "qwen" => json!({ "enable_thinking": false }),
        "thinking-type" | "minimax" => json!({ "thinking": { "type": "disabled" } }),
        "openrouter" => json!({ "reasoning": { "effort": "none" } }),
        "anthropic" => {
            if model_id.contains("claude-sonnet-5-5") {
                json!({ "thinking": { "type": "between_tools" } })
            } else {
                json!({ "thinking": { "type": "disabled" } })
            }
        }
        _ => return None,
    })
}

fn on_params(style: &str, model_id: &str) -> Option<Value> {
    Some(match style {
        "qwen" => json!({ "enable_thinking": true }),
        "thinking-type" => json!({ "thinking": { "type": "enabled" } }),
        "minimax" => json!({ "thinking": { "type": "adaptive" }, "reasoning_split": true }),
        "openrouter" => json!({ "reasoning": { "enabled": true } }),
        "anthropic" => {
            let adaptive = regex::Regex::new(r"claude-(opus|sonnet)-(4-[678]|5)|claude-haiku-5|claude-(fable|mythos)").map(|re| re.is_match(model_id)).unwrap_or(false);
            if adaptive {
                json!({ "thinking": { "type": "adaptive" } })
            } else {
                json!({ "thinking": { "type": "enabled", "budget_tokens": 1024 } })
            }
        }
        _ => return None,
    })
}

fn effort_params(style: &str, effort: &str, on: &Option<Value>) -> Option<Value> {
    let mut base = on.clone().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    match style {
        "openai-effort" | "qwen" | "thinking-type" | "minimax" => {
            base.insert("reasoning_effort".into(), json!(effort));
        }
        "openrouter" => return Some(json!({ "reasoning": { "effort": effort } })),
        "anthropic" => {
            base.insert("output_config".into(), json!({ "effort": effort }));
        }
        _ => return None,
    }
    Some(Value::Object(base))
}

// ─── 汇总调用 ────────────────────────────────────────────────────────────────

pub struct Completion {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// 一问一答（汇总、周报用）。`thinking` 关闭时按发送方式发关闭参数，被拒绝就不带参数重试
pub fn complete(r: &Resolved, system: &str, prompt: &str, max_tokens: u64, thinking: bool) -> Result<Completion, String> {
    let style = r.provider.thinking_style.as_str();
    let model_max = r.model["maxOutput"].as_u64().unwrap_or(max_tokens).max(256);
    let max_tokens = max_tokens.min(model_max);
    let extra = if thinking { on_params(style, r.model_id()) } else { off_params(style, r.model_id()) };
    let timeout = Duration::from_secs(300);
    let mut q = Request { prompt, system: Some(system), max_tokens, extra: extra.clone(), ..Default::default() };
    let mut a = send(r, &q, timeout);
    if (400..500).contains(&a.status) && a.status != 401 && a.status != 403 && a.status != 429 && extra.is_some() {
        q.extra = None;
        a = send(r, &q, timeout);
    }
    if a.status != 200 {
        return Err(format!("{} 调用失败：{}", r.label(), describe_status(&a)));
    }
    if a.text.trim().is_empty() {
        return Err(format!("{} 没有返回内容（可能输出上限太小，思考用光了 Token）", r.label()));
    }
    if a.truncated {
        return Err(format!("{} 的回复达到输出上限（{max_tokens} Token）{TRUNCATED_ERR}：请在「设置 → 模型」里调大这个模型的最大输出，或减小单次输入", r.label()));
    }
    Ok(Completion { text: a.text, input_tokens: a.input_tokens, output_tokens: a.output_tokens })
}

// ─── 多轮工具调用（Dreaming 用） ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

/// 与厂商无关的对话消息
#[derive(Debug, Clone)]
pub enum Msg {
    User(String),
    /// `reasoning`：这一步的思考内容，提供方要求回传（`echo_reasoning`）时随消息发回去
    Assistant { text: String, calls: Vec<ToolCall>, reasoning: String },
    /// (tool_call_id, 工具名, 结果文本)
    Tool(Vec<(String, String, String)>),
}

#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

#[derive(Debug, Clone, Default)]
pub struct Turn {
    pub text: String,
    pub reasoning: String,
    pub calls: Vec<ToolCall>,
    /// 输入 Token（含命中缓存的部分）
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// 达到输出上限被截断（工具参数可能不完整）
    pub truncated: bool,
}

impl Turn {
    fn from_reply(base: Reply, calls: Vec<ToolCall>) -> Turn {
        Turn {
            text: base.text,
            reasoning: base.reasoning,
            calls,
            input_tokens: base.input_tokens,
            output_tokens: base.output_tokens,
            cache_read_tokens: base.cache_read_tokens,
            cache_write_tokens: base.cache_write_tokens,
            truncated: base.truncated,
        }
    }
}

/// 截断时补在回复末尾的提示
/// complete 在输出被截断时报错里的固定字样（每日整理靠它判断要不要拆小重跑）
pub const TRUNCATED_ERR: &str = "被截断了";
pub const TRUNCATED_NOTE: &str = "\n\n（回复达到输出上限，被截断了）";

fn chat_body(r: &Resolved, system: &str, msgs: &[Msg], tools: &[ToolDef], max_tokens: u64) -> Value {
    if r.anthropic() {
        let mut messages = Vec::new();
        for m in msgs {
            match m {
                Msg::User(t) => messages.push(json!({ "role": "user", "content": [{ "type": "text", "text": t }] })),
                Msg::Assistant { text, calls, .. } => {
                    let mut content = Vec::new();
                    if !text.trim().is_empty() {
                        content.push(json!({ "type": "text", "text": text }));
                    }
                    for c in calls {
                        content.push(json!({ "type": "tool_use", "id": c.id, "name": c.name, "input": c.args }));
                    }
                    if content.is_empty() {
                        content.push(json!({ "type": "text", "text": "（继续）" }));
                    }
                    messages.push(json!({ "role": "assistant", "content": content }));
                }
                Msg::Tool(results) => {
                    let content: Vec<Value> = results.iter().map(|(id, _, c)| json!({ "type": "tool_result", "tool_use_id": id, "content": c })).collect();
                    messages.push(json!({ "role": "user", "content": content }));
                }
            }
        }
        // 在最后一条 user / tool 消息的最后一个内容块打临时缓存断点，多轮调用可复用前缀缓存
        if let Some(last_user) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
            if let Some(last_block) = last_user["content"].as_array_mut().and_then(|arr| arr.last_mut()) {
                last_block["cache_control"] = json!({ "type": "ephemeral" });
            }
        }
        let sys_blocks = if system.trim().is_empty() {
            json!(system)
        } else {
            json!([{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }])
        };
        let mut body = json!({ "model": r.model_id(), "max_tokens": max_tokens, "system": sys_blocks, "messages": messages });
        if !tools.is_empty() {
            let mut tool_list: Vec<Value> = tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.schema })).collect();
            if let Some(last_tool) = tool_list.last_mut() {
                last_tool["cache_control"] = json!({ "type": "ephemeral" });
            }
            body["tools"] = json!(tool_list);
        }
        body
    } else {
        let mut messages = vec![json!({ "role": "system", "content": system })];
        for m in msgs {
            match m {
                Msg::User(t) => messages.push(json!({ "role": "user", "content": t })),
                Msg::Assistant { text, calls, reasoning } => {
                    let mut v = json!({ "role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) } });
                    // 有的接口（DeepSeek 思考模式带工具）要求把同一轮里的思考内容原样发回去
                    if r.provider.echo_reasoning && !reasoning.is_empty() {
                        v["reasoning_content"] = json!(reasoning);
                    }
                    if !calls.is_empty() {
                        v["tool_calls"] = json!(calls
                            .iter()
                            .map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.args.to_string() } }))
                            .collect::<Vec<_>>());
                    }
                    messages.push(v);
                }
                Msg::Tool(results) => {
                    for (id, _, c) in results {
                        messages.push(json!({ "role": "tool", "tool_call_id": id, "content": c }));
                    }
                }
            }
        }
        let mut body = json!({ "model": r.model_id(), "max_tokens": max_tokens, "stream": false, "messages": messages });
        if !tools.is_empty() {
            body["tools"] = json!(tools
                .iter()
                .map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.schema } }))
                .collect::<Vec<_>>());
        }
        body
    }
}

fn parse_turn(r: &Resolved, j: &Value) -> Turn {
    if r.anthropic() {
        let base = parse_anthropic(j);
        let calls = j["content"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|b| b["type"] == "tool_use")
                    .map(|b| ToolCall { id: b["id"].as_str().unwrap_or_default().into(), name: b["name"].as_str().unwrap_or_default().into(), args: b["input"].clone() })
                    .collect()
            })
            .unwrap_or_default();
        Turn::from_reply(base, calls)
    } else {
        let base = parse_openai(j);
        let calls = j["choices"][0]["message"]["tool_calls"]
            .as_array()
            .map(|a| {
                a.iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let raw = &c["function"]["arguments"];
                        let args = match raw {
                            Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({ "_raw": s })),
                            v => v.clone(),
                        };
                        ToolCall { id: c["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("call_{i}")), name: c["function"]["name"].as_str().unwrap_or_default().into(), args }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Turn::from_reply(base, calls)
    }
}

/// 一轮带工具的对话：发送全部历史，返回模型这一轮的文字和工具调用（临时故障按默认次数重试）
pub fn chat(r: &Resolved, system: &str, msgs: &[Msg], tools: &[ToolDef], max_tokens: u64) -> Result<Turn, String> {
    chat_retrying(r, system, msgs, tools, max_tokens, CHAT_RETRIES, &|_, _, _| {}, &|| false)
}

/// 同 `chat`，可指定最多重试几次：每次重试前回调 `on_retry(第几次重试, 错误, 等几秒)`；
/// 等待时每 300 毫秒看一次 `stop()`，为 true 就不再重试、直接返回错误
#[allow(clippy::too_many_arguments)]
pub fn chat_retrying(r: &Resolved, system: &str, msgs: &[Msg], tools: &[ToolDef], max_tokens: u64, retries: u32, on_retry: &dyn Fn(u32, &str, u64), stop: &dyn Fn() -> bool) -> Result<Turn, String> {
    let style = r.provider.thinking_style.as_str();
    let model_max = r.model["maxOutput"].as_u64().unwrap_or(max_tokens).max(256);
    let max_tokens = max_tokens.min(model_max);
    let base = r.provider.base_url.trim_end_matches('/');
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(300)).build();
    let body = chat_body(r, system, msgs, tools, max_tokens);
    // 工具调用回合关掉思考（Anthropic 开思考时要回传思考块，这里不保存）
    let extra = off_params(style, r.model_id());
    let send = |body: &Value| {
        let req = if r.anthropic() {
            let mut q = agent.post(&format!("{base}/v1/messages")).set("anthropic-version", "2023-06-01").set("content-type", "application/json");
            if let Some(k) = &r.api_key {
                q = q.set("x-api-key", k);
            }
            q
        } else {
            let mut q = agent.post(&format!("{base}/chat/completions")).set("content-type", "application/json");
            if let Some(k) = &r.api_key {
                q = q.set("authorization", &format!("Bearer {k}"));
            }
            q
        };
        match req.send_json(body.clone()) {
            Ok(resp) => match resp.into_json::<Value>() {
                // 200 但正文是错误对象（有的网关限流时这样回）：当成出错，按可重试处理
                Ok(j) if !j["error"].is_null() && j.get("choices").is_none() && j.get("content").is_none() => Err((0, error_of(&j, &j.to_string()), None)),
                Ok(j) => Ok(j),
                Err(e) => Err((0, format!("回复不是合法的 JSON：{e}"), None)),
            },
            Err(ureq::Error::Status(code, resp)) => {
                let retry_after = resp.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok());
                let raw = resp.into_string().unwrap_or_default();
                let j: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                Err((code, error_of(&j, &raw), retry_after))
            }
            Err(ureq::Error::Transport(t)) => Err((0, format!("连不上接口：{t}"), None)),
        }
    };
    let mut with_extra = body.clone();
    if let Some(Value::Object(x)) = &extra {
        for (k, v) in x {
            with_extra[k] = v.clone();
        }
    }
    let attempt = || match send(&with_extra) {
        Err((code, _, _)) if (400..500).contains(&code) && ![401, 403, 408, 425, 429].contains(&code) && extra.is_some() => send(&body),
        other => other,
    };
    // 限流、服务端临时故障、网络抖动：退避后重试（最多 retries 次）；等满超时的最多再试 CHAT_TIMEOUT_RETRIES 次（每次要等 5 分钟）
    let mut retried = 0u32;
    let mut timeouts = 0u32;
    let result = loop {
        match attempt() {
            Err((code, e, after)) if retried < retries && retryable(code, &e) && !stop() => {
                if is_timeout(&e) {
                    timeouts += 1;
                    if timeouts > CHAT_TIMEOUT_RETRIES {
                        break Err((code, e, after));
                    }
                }
                retried += 1;
                let wait = after.unwrap_or(CHAT_BACKOFF_SECS[(retried as usize - 1).min(CHAT_BACKOFF_SECS.len() - 1)]).min(60);
                log::info!("{} 调用失败（{code}：{}），{wait} 秒后第 {retried} 次重试", r.label(), crate::retrieval::text::truncate_chars(&e, 120));
                on_retry(retried, &describe_status(&Reply { status: code, error: e.clone(), ..Default::default() }), wait);
                let until = std::time::Instant::now() + Duration::from_secs(wait);
                while std::time::Instant::now() < until && !stop() {
                    std::thread::sleep(Duration::from_millis(300));
                }
                if stop() {
                    break Err((code, e, after));
                }
            }
            other => break other,
        }
    };
    match result {
        Ok(j) => Ok(parse_turn(r, &j)),
        Err((code, e, _)) => Err(format!(
            "{} 调用失败{}：{}",
            r.label(),
            if retried > 0 { format!("（已重试 {retried} 次）") } else { String::new() },
            describe_status(&Reply { status: code, error: e, ..Default::default() })
        )),
    }
}

/// 带工具对话默认最多重试几次；每次重试前等几秒（逐次加长；接口给了 Retry-After 就按它，最多 60 秒）
pub const CHAT_RETRIES: u32 = 2;
const CHAT_BACKOFF_SECS: [u64; 6] = [2, 4, 8, 15, 30, 30];
/// 等满超时（5 分钟）的最多再试几次
const CHAT_TIMEOUT_RETRIES: u32 = 1;

fn is_timeout(err: &str) -> bool {
    let e = err.to_lowercase();
    e.contains("timed out") || e.contains("timeout")
}

/// 值得重试的失败：限流、服务端临时故障、网络抖动（连接被重置、TLS 握手失败、DNS）/ 回复不完整、超时
fn retryable(code: u16, _err: &str) -> bool {
    matches!(code, 0 | 408 | 425 | 429 | 500 | 502 | 503 | 504 | 520..=529)
}

/// 流式输出的累加器：把 SSE 里的增量拼成一轮回复（OpenAI 兼容 / Anthropic 两种格式）
#[derive(Default)]
pub struct StreamAcc {
    raw: String,
    /// 已经回调出去的正文（可见部分的前缀）
    sent: String,
    truncated: bool,
    reasoning: String,
    /// (id, 名字, 参数 JSON 片段)，按序号
    calls: Vec<(String, String, String)>,
    /// Anthropic：content block 序号 → calls 里的位置
    block_call: std::collections::HashMap<u64, usize>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
}

impl StreamAcc {
    /// 去掉开头的 `<think>…</think>`（有的模型把思考写在正文里）。
    /// 流式时 `<think>` 可能被切在两个分片里（先来 `<th`）：开头只有空白或是 `<think>` 的前缀时先不显示，等下一片再定
    fn visible(&self, done: bool) -> &str {
        let t = self.raw.trim_start();
        if !done && "<think>".starts_with(t) {
            return "";
        }
        match t.strip_prefix("<think>") {
            Some(rest) => rest.find("</think>").map(|i| rest[i + 8..].trim_start()).unwrap_or(if done { rest.trim_start() } else { "" }),
            None => t,
        }
    }

    fn push_text(&mut self, piece: &str, on_text: &mut dyn FnMut(&str)) {
        self.raw.push_str(piece);
        let vis = self.visible(false);
        // 可见部分只会在后面追加；万一不是（不该发生），不重复回调已发出的部分
        if vis.len() > self.sent.len() && vis.starts_with(self.sent.as_str()) {
            let new = vis[self.sent.len()..].to_string();
            on_text(&new);
            self.sent.push_str(&new);
        }
    }

    pub fn feed(&mut self, anthropic: bool, j: &Value, on_text: &mut dyn FnMut(&str)) {
        if anthropic {
            match j["type"].as_str().unwrap_or_default() {
                "message_start" => {
                    (self.input_tokens, self.cache_read_tokens, self.cache_write_tokens) = anthropic_input(&j["message"]["usage"]);
                }
                "content_block_start" => {
                    let b = &j["content_block"];
                    if b["type"] == "tool_use" {
                        self.calls.push((b["id"].as_str().unwrap_or_default().into(), b["name"].as_str().unwrap_or_default().into(), String::new()));
                        self.block_call.insert(j["index"].as_u64().unwrap_or(0), self.calls.len() - 1);
                    }
                }
                "content_block_delta" => {
                    let d = &j["delta"];
                    match d["type"].as_str().unwrap_or_default() {
                        "text_delta" => self.push_text(d["text"].as_str().unwrap_or_default(), on_text),
                        "thinking_delta" => self.reasoning.push_str(d["thinking"].as_str().unwrap_or_default()),
                        "input_json_delta" => {
                            if let Some(&i) = self.block_call.get(&j["index"].as_u64().unwrap_or(0)) {
                                self.calls[i].2.push_str(d["partial_json"].as_str().unwrap_or_default());
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => {
                    self.output_tokens = j["usage"]["output_tokens"].as_u64().unwrap_or(self.output_tokens);
                    if j["delta"]["stop_reason"] == "max_tokens" {
                        self.truncated = true;
                    }
                }
                _ => {}
            }
        } else {
            if let Some(u) = j.get("usage").filter(|u| u.is_object()) {
                self.input_tokens = u["prompt_tokens"].as_u64().unwrap_or(self.input_tokens);
                self.output_tokens = u["completion_tokens"].as_u64().unwrap_or(self.output_tokens);
                self.cache_read_tokens = openai_cache_read(u).max(self.cache_read_tokens);
            }
            if j["choices"][0]["finish_reason"] == "length" {
                self.truncated = true;
            }
            let d = &j["choices"][0]["delta"];
            if let Some(t) = d["content"].as_str() {
                self.push_text(t, on_text);
            }
            if let Some(t) = d["reasoning_content"].as_str().or_else(|| d["reasoning"].as_str()) {
                self.reasoning.push_str(t);
            }
            const MAX_STREAM_TOOL_CALLS: usize = 64;
            for c in d["tool_calls"].as_array().into_iter().flatten() {
                let id_opt = c["id"].as_str().filter(|s| !s.is_empty());
                let i = match c["index"].as_u64() {
                    Some(idx) => {
                        if idx as usize >= MAX_STREAM_TOOL_CALLS {
                            continue;
                        }
                        idx as usize
                    }
                    None => {
                        // 某些兼容接口不发 index：若收到新的不同 id 则新开一个槽位，避免串扰覆盖第 0 条
                        if let Some(new_id) = id_opt {
                            if let Some(pos) = self.calls.iter().position(|slot| slot.0 == new_id) {
                                pos
                            } else if self.calls.len() < MAX_STREAM_TOOL_CALLS {
                                self.calls.len()
                            } else {
                                continue;
                            }
                        } else {
                            self.calls.len().saturating_sub(1)
                        }
                    }
                };
                while self.calls.len() <= i {
                    self.calls.push(Default::default());
                }
                let slot = &mut self.calls[i];
                if let Some(id) = id_opt {
                    slot.0 = id.into();
                }
                if let Some(n) = c["function"]["name"].as_str() {
                    slot.1.push_str(n);
                }
                if let Some(a) = c["function"]["arguments"].as_str() {
                    slot.2.push_str(a);
                }
            }
        }
    }

    /// 正文以 `<think>` 开头却没闭合
    fn unclosed_think(&self) -> bool {
        self.raw.trim_start().starts_with("<think>") && !self.raw.contains("</think>")
    }

    /// 流结束时最终的正文：没闭合的 `<think>` 剩下的都算思考，不当正文
    fn final_text(&self) -> String {
        if self.unclosed_think() {
            String::new()
        } else {
            self.visible(true).to_string()
        }
    }

    /// 流结束：把还没回调出去的正文补发一次（比如整条回复就是 `<th`，流式时一直在等下一片）
    pub fn flush(&mut self, on_text: &mut dyn FnMut(&str)) {
        let vis = self.final_text();
        if vis.len() > self.sent.len() && vis.starts_with(self.sent.as_str()) {
            on_text(&vis[self.sent.len()..]);
            self.sent = vis;
        }
    }

    pub fn finish(mut self) -> Turn {
        let text = self.final_text();
        if self.reasoning.trim().is_empty() {
            let trimmed = self.raw.trim_start();
            if let Some(rest) = trimmed.strip_prefix("<think>") {
                self.reasoning = match rest.find("</think>") {
                    Some(end) => rest[..end].trim().to_string(),
                    None => rest.trim().to_string(),
                };
            }
        }
        let calls = self
            .calls
            .into_iter()
            .enumerate()
            .filter(|(_, c)| !c.1.is_empty())
            .map(|(i, (id, name, args))| ToolCall {
                id: if id.is_empty() { format!("call_{i}") } else { id },
                name,
                args: if args.trim().is_empty() { json!({}) } else { serde_json::from_str(&args).unwrap_or_else(|_| json!({ "_raw": args })) },
            })
            .collect();
        Turn {
            text,
            reasoning: self.reasoning,
            calls,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            truncated: self.truncated,
        }
    }
}

/// 思考设置换成请求参数：`off`（或空）关闭；`on` 开启；其他当作思考强度（minimal / low / medium / high / xhigh / max），
/// 这种发送方式不支持强度时退回普通开启
pub fn thinking_params(r: &Resolved, thinking: &str) -> Option<Value> {
    let style = r.provider.thinking_style.as_str();
    match thinking {
        "" | "off" => off_params(style, r.model_id()),
        "on" => on_params(style, r.model_id()),
        effort if EFFORTS.contains(&effort) => {
            let on = on_params(style, r.model_id());
            effort_params(style, effort, &on).or(on)
        }
        _ => off_params(style, r.model_id()),
    }
}

/// 同 [`chat`]，但流式输出：正文一边生成一边回调 `on_text`；`cancel` 置位时尽快停下（已收到的部分照常返回）。
/// 接口不支持流式（返回普通 JSON）时照常解析。思考关闭
pub fn chat_stream(
    r: &Resolved,
    system: &str,
    msgs: &[Msg],
    tools: &[ToolDef],
    max_tokens: u64,
    on_text: &mut dyn FnMut(&str),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Turn, String> {
    chat_stream_with(r, system, msgs, tools, max_tokens, "off", on_text, cancel)
}

/// 同 [`chat_stream`]，带思考设置（见 [`thinking_params`]）。思考参数被接口拒绝时不带它重发
#[allow(clippy::too_many_arguments)]
pub fn chat_stream_with(
    r: &Resolved,
    system: &str,
    msgs: &[Msg],
    tools: &[ToolDef],
    max_tokens: u64,
    thinking: &str,
    on_text: &mut dyn FnMut(&str),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Turn, String> {
    use std::io::BufRead;
    use std::sync::atomic::Ordering;
    let model_max = r.model["maxOutput"].as_u64().unwrap_or(max_tokens).max(256);
    let max_tokens = max_tokens.min(model_max);
    let base = r.provider.base_url.trim_end_matches('/');
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout_read(Duration::from_secs(180)).build();
    let mut body = chat_body(r, system, msgs, tools, max_tokens);
    body["stream"] = json!(true);
    if !r.anthropic() {
        body["stream_options"] = json!({ "include_usage": true });
    }
    let extra = thinking_params(r, thinking);
    let send = |body: &Value| {
        let req = if r.anthropic() {
            let mut q = agent.post(&format!("{base}/v1/messages")).set("anthropic-version", "2023-06-01").set("content-type", "application/json");
            if let Some(k) = &r.api_key {
                q = q.set("x-api-key", k);
            }
            q
        } else {
            let mut q = agent.post(&format!("{base}/chat/completions")).set("content-type", "application/json");
            if let Some(k) = &r.api_key {
                q = q.set("authorization", &format!("Bearer {k}"));
            }
            q
        };
        match req.set("accept", "text/event-stream").send_json(body.clone()) {
            Ok(resp) => Ok(resp),
            Err(ureq::Error::Status(code, resp)) => {
                let raw = resp.into_string().unwrap_or_default();
                let j: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                Err((code, error_of(&j, &raw)))
            }
            Err(ureq::Error::Transport(t)) => Err((0, format!("连不上接口：{t}"))),
        }
    };
    let mut with_extra = body.clone();
    if let Some(Value::Object(x)) = &extra {
        for (k, v) in x {
            with_extra[k] = v.clone();
        }
    }
    let has_extra = extra.is_some();
    let has_stream_opts = !r.anthropic();
    let is_retryable_4xx = |code: u16| (400..500).contains(&code) && ![401, 403, 429].contains(&code);
    let mut with_extra_no_opts = with_extra.clone();
    if let Some(o) = with_extra_no_opts.as_object_mut() {
        o.remove("stream_options");
    }
    let mut plain = body.clone();
    if let Some(o) = plain.as_object_mut() {
        o.remove("stream_options");
    }
    let mut result = send(&with_extra);
    if let Err((code, _)) = &result {
        if is_retryable_4xx(*code) {
            if has_extra {
                // 先试去掉思考参数（保留 stream_options）
                result = send(&body);
            }
            if let Err((code2, _)) = &result {
                if has_stream_opts && is_retryable_4xx(*code2) {
                    // 有的兼容接口不认 stream_options：如果带思考参数也试一次不带 stream_options 的版本
                    result = if has_extra {
                        match send(&with_extra_no_opts) {
                            Err((c3, _)) if is_retryable_4xx(c3) => send(&plain),
                            other => other,
                        }
                    } else {
                        send(&plain)
                    };
                }
            }
        }
    }
    let resp = result.map_err(|(code, e)| format!("{} 调用失败：{}", r.label(), describe_status(&Reply { status: code, error: e, ..Default::default() })))?;
    if !resp.content_type().to_ascii_lowercase().contains("event-stream") {
        let j: Value = resp.into_json().unwrap_or(Value::Null);
        let mut turn = parse_turn(r, &j);
        if turn.truncated {
            turn.text.push_str(TRUNCATED_NOTE);
        }
        if !turn.text.is_empty() {
            on_text(&turn.text);
        }
        return Ok(turn);
    }
    let mut acc = StreamAcc::default();
    let reader = std::io::BufReader::new(resp.into_reader());
    for line in reader.lines() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let line = line.map_err(|e| format!("{} 读取流式回复失败：{e}", r.label()))?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            break;
        }
        let Ok(j) = serde_json::from_str::<Value>(data) else { continue };
        if j["type"] == "error" || (j.get("error").is_some_and(|e| !e.is_null()) && j.get("choices").is_none()) {
            return Err(format!("{} 调用失败：{}", r.label(), error_of(&j, data)));
        }
        acc.feed(r.anthropic(), &j, on_text);
    }
    acc.flush(on_text);
    let mut turn = acc.finish();
    if turn.truncated {
        on_text(TRUNCATED_NOTE);
        turn.text.push_str(TRUNCATED_NOTE);
    }
    Ok(turn)
}

// ─── 测试连接、模型列表、能力检测 ────────────────────────────────────────────

pub fn test(r: &Resolved) -> Result<Value, String> {
    let style = r.provider.thinking_style.clone();
    let started = Instant::now();
    let prompt = "这是一次连接测试，请只回复「OK」。";
    let off = off_params(&style, r.model_id());
    let mut a = send(r, &Request { prompt, max_tokens: 256, extra: off.clone(), ..Default::default() }, Duration::from_secs(60));
    if (400..500).contains(&a.status) && off.is_some() {
        a = send(r, &Request { prompt, max_tokens: 1024, ..Default::default() }, Duration::from_secs(60));
    }
    if a.status != 200 {
        return Err(describe_status(&a));
    }
    let reply = crate::retrieval::text::truncate_chars(a.text.trim(), 200);
    Ok(json!({ "latencyMs": started.elapsed().as_millis() as u64, "reply": if reply.is_empty() { "（模型没有返回文字）".to_string() } else { reply } }))
}

/// 获取模型列表：OpenAI 兼容 `GET {base}/models`，Anthropic `GET {base}/v1/models`。只读 ID 和上下文窗口
pub fn fetch_models(r: &Resolved) -> Result<Vec<Value>, String> {
    let base = r.provider.base_url.trim_end_matches('/');
    let url = if r.anthropic() { format!("{base}/v1/models?limit=100") } else { format!("{base}/models") };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
    let mut req = agent.get(&url).set("accept", "application/json");
    if r.anthropic() {
        req = req.set("anthropic-version", "2023-06-01");
        if let Some(k) = &r.api_key {
            req = req.set("x-api-key", k);
        }
    } else if let Some(k) = &r.api_key {
        req = req.set("authorization", &format!("Bearer {k}"));
    }
    let body: Value = match req.call() {
        Ok(resp) => resp.into_json().map_err(|_| "接口返回的不是 JSON".to_string())?,
        Err(ureq::Error::Status(401 | 403, _)) => return Err("API Key 无效或没有权限".into()),
        Err(ureq::Error::Status(404, _)) => return Err("这个接口不支持获取模型列表（404），请手动填写模型 ID".into()),
        Err(ureq::Error::Status(code, _)) => return Err(format!("获取模型列表失败（HTTP {code}）")),
        Err(e) => return Err(format!("无法连接到 {url}：{e}")),
    };
    let list = body["data"].as_array().or_else(|| body["models"].as_array()).ok_or("接口返回的格式不认识（没有 data 数组）")?;
    let mut out: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for x in list {
        let id = x["id"].as_str().map(str::to_string).or_else(|| x["name"].as_str().map(|n| n.trim_start_matches("models/").to_string())).unwrap_or_default();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let mut item = json!({ "id": id });
        if let Some(o) = x["owned_by"].as_str() {
            item["ownedBy"] = json!(o);
        }
        if let Some(c) = context_of(x) {
            item["contextWindow"] = json!(c);
        }
        out.push(item);
    }
    out.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    out.truncate(1000);
    Ok(out)
}

fn context_of(x: &Value) -> Option<u64> {
    for v in [&x["context_length"], &x["context_window"], &x["max_context_length"], &x["max_model_len"], &x["inputTokenLimit"], &x["input_token_limit"], &x["top_provider"]["context_length"]] {
        if let Some(n) = v.as_f64() {
            if (1000.0..=100_000_000.0).contains(&n) {
                return Some(n as u64);
            }
        }
    }
    None
}

/// 64×32 的 PNG：左半边红、右半边蓝
const TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAAAgCAIAAAAt/+nTAAAAOUlEQVR4nO3PMQ0AAAgDsEnDv4pJQQMHX5MaaJq8yvSXgICAgICAgICAgICAgICAgICAgICAgMDVAr0bAHnqlvROAAAAAElFTkSuQmCC";

/// 检测模型能力：连通 → 上下文窗口 → 图片 → 工具调用 → 思考开关与档位
pub fn probe(r: &Resolved) -> Value {
    let anthropic = r.anthropic();
    let style = r.provider.thinking_style.clone();
    let id = r.model_id().to_string();
    let mut notes = Map::new();
    let mut requests = 0u32;
    let timeout = Duration::from_secs(90);
    let mut chat = |q: Request| {
        requests += 1;
        send(r, &q, timeout)
    };

    let started = Instant::now();
    let hello_prompt = "这是一次连接测试，请只回复「OK」。";
    let off = off_params(&style, &id);
    let hello = chat(Request { prompt: hello_prompt, max_tokens: 256, extra: off.clone(), ..Default::default() });
    let retried = (400..500).contains(&hello.status) && off.is_some();
    let first = if retried { chat(Request { prompt: hello_prompt, max_tokens: 1024, ..Default::default() }) } else { hello };
    let latency = started.elapsed().as_millis() as u64;
    if first.status != 200 {
        notes.insert("connect".into(), json!(describe_status(&first)));
        return json!({ "ok": false, "latencyMs": latency, "reply": "", "requests": requests, "at": journal::now_ms(),
            "images": null, "tools": null, "reasoning": null, "notes": notes });
    }

    // 上下文窗口
    let mut context_window: Option<u64> = None;
    if let Ok(list) = fetch_models(r) {
        context_window = list.iter().find(|m| m["id"].as_str() == Some(&id)).and_then(|m| m["contextWindow"].as_u64());
    }
    if context_window.is_none() {
        notes.insert("context".into(), json!("接口没有给出上下文窗口，请按厂商文档填写"));
    }

    // 图片
    let quiet = if retried { None } else { off.clone() };
    let mut images: Option<bool> = None;
    let mut image_format: Option<&str> = None;
    let formats: &[bool] = if anthropic { &[false] } else { &[false, true] };
    for &raw in formats {
        let a = chat(Request {
            prompt: "图片左半边和右半边分别是什么颜色？只用中文回答，格式：左X右Y。",
            image: Some((TEST_PNG, raw)),
            max_tokens: if quiet.is_some() { 256 } else { 2048 },
            extra: quiet.clone(),
            ..Default::default()
        });
        if a.status == 200 {
            let t = a.text.to_lowercase();
            if (t.contains('红') || t.contains("red")) && (t.contains('蓝') || t.contains("blue")) {
                images = Some(true);
                image_format = Some(if raw { "base64" } else { "data-url" });
            } else {
                images = Some(false);
                let shown = crate::retrieval::text::truncate_chars(a.text.trim(), 80);
                notes.insert("images".into(), json!(if shown.is_empty() { "模型没有回复图片内容（可能不支持图片）".to_string() } else { format!("模型回复没有认出图片内容：{shown}") }));
            }
            break;
        }
        images = Some(false);
        notes.insert("images".into(), json!(format!("接口拒绝了图片（{}）", describe_status(&a))));
        if matches!(a.status, 0 | 401 | 429) {
            images = None;
            break;
        }
    }

    // 工具调用
    let t = chat(Request { prompt: "今天的幸运数字是多少？请调用工具查询。", tools: true, max_tokens: if quiet.is_some() { 256 } else { 2048 }, extra: quiet.clone(), ..Default::default() });
    let tools = if t.status == 200 {
        if t.tool_calls == 0 {
            notes.insert("tools".into(), json!("模型没有调用工具"));
        }
        Some(t.tool_calls > 0)
    } else if (400..500).contains(&t.status) && t.status != 401 && t.status != 429 {
        notes.insert("tools".into(), json!(format!("接口拒绝了工具定义（{}）", describe_status(&t))));
        Some(false)
    } else {
        notes.insert("tools".into(), json!(describe_status(&t)));
        None
    };

    // 思考
    let question = "17 × 23 等于多少？只回答数字。";
    let on = on_params(&style, &id);
    let with_on = chat(Request { prompt: question, max_tokens: 2048, extra: on.clone(), ..Default::default() });
    let thinks = with_on.status == 200 && !with_on.reasoning.trim().is_empty();
    let mut off_ok: Option<bool> = None;
    if let Some(off) = &off {
        let w = chat(Request { prompt: question, max_tokens: 256, extra: Some(off.clone()), ..Default::default() });
        if w.status == 200 {
            off_ok = Some(w.reasoning.trim().is_empty());
        } else if (400..500).contains(&w.status) && w.status != 401 && w.status != 429 {
            off_ok = Some(false);
        }
    }
    let reasoning: Option<&str> = if with_on.status != 200 {
        notes.insert("thinking".into(), json!(format!("开启思考的请求被拒绝（{}）", describe_status(&with_on))));
        ((400..500).contains(&with_on.status) && with_on.status != 429).then_some("none")
    } else if thinks {
        if off_ok == Some(false) || off.is_none() {
            Some("always")
        } else if off_ok == Some(true) {
            Some("optional")
        } else {
            None
        }
    } else {
        notes.insert("thinking".into(), json!(if style == "none" || style == "tags" { "回复里没有思考内容" } else { "开启思考后回复里没有思考内容" }));
        Some("none")
    };
    if matches!(reasoning, Some(r) if r != "none") && off_ok.is_none() && off.is_some() {
        notes.insert("thinking".into(), json!("没能判断思考能不能关闭"));
    }

    // 思考档位：先发一个不存在的档位，接口照样接受说明它不校验
    // 非 adaptive 的 Anthropic 模型开思考要求 max_tokens > budget_tokens (1024)
    let effort_max_tokens: u64 = if on.as_ref().and_then(|v| v["thinking"]["budget_tokens"].as_u64()).is_some() { 1536 } else { 64 };
    let mut efforts: Option<Vec<&str>> = None;
    if matches!(reasoning, Some(r) if r != "none") {
        if let Some(bogus) = effort_params(&style, "bogus-level", &on) {
            let b = chat(Request { prompt: "1+1=?", max_tokens: effort_max_tokens, extra: Some(bogus), ..Default::default() });
            if b.status == 200 {
                notes.insert("thinking".into(), json!("接口不校验思考强度参数，没法判断支持哪几档，请按厂商文档选择"));
            } else {
                // 三个一组并发
                let mut accepted = Vec::new();
                for group in EFFORTS.chunks(3) {
                    let replies: Vec<(&str, u16)> = std::thread::scope(|s| {
                        let handles: Vec<_> = group
                            .iter()
                            .map(|e| {
                                let extra = effort_params(&style, e, &on);
                                s.spawn(move || (*e, send(r, &Request { prompt: "1+1=?", max_tokens: effort_max_tokens, extra, ..Default::default() }, timeout).status))
                            })
                            .collect();
                        handles.into_iter().filter_map(|h| h.join().ok()).collect()
                    });
                    requests += group.len() as u32;
                    accepted.extend(replies.into_iter().filter(|(_, s)| *s == 200).map(|(e, _)| e));
                }
                // DeepSeek 官方会把 minimal → low、medium / xhigh → high，不算单独的档位
                if id.to_lowercase().starts_with("deepseek-") {
                    accepted.retain(|e| !matches!(*e, "minimal" | "medium" | "xhigh"));
                }
                let ordered: Vec<&str> = EFFORTS.iter().copied().filter(|e| accepted.contains(e)).collect();
                efforts = (!ordered.is_empty()).then_some(ordered);
            }
        }
    }

    let thinking_control = match reasoning {
        Some(r) if r != "none" => json!(if efforts.is_some() { "effort" } else { "toggle" }),
        _ => Value::Null,
    };
    let reply = crate::retrieval::text::truncate_chars(first.text.trim(), 200);
    json!({
        "ok": true, "latencyMs": latency, "reply": if reply.is_empty() { "（模型没有返回文字）".to_string() } else { reply },
        "requests": requests, "at": journal::now_ms(), "contextWindow": context_window,
        "images": images, "imageFormat": image_format, "tools": tools, "reasoning": reasoning,
        "thinkingControl": thinking_control, "efforts": efforts, "notes": notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_provider_input() {
        let bad = ProviderInput { name: "x".into(), kind: "OPENAI_COMPAT".into(), base_url: "ftp://a".into(), models: vec![json!({"id":"m","contextWindow":8000,"maxOutput":1000})], ..Default::default() };
        assert!(validate(&bad).is_err());
        let ok = ProviderInput { name: " DeepSeek ".into(), kind: "OPENAI_COMPAT".into(), base_url: "https://api.deepseek.com/v1/".into(), models: vec![json!({"id":" deepseek-chat ","contextWindow":128000,"maxOutput":8192})], ..Default::default() };
        let p = validate(&ok).unwrap();
        assert_eq!(p.base_url, "https://api.deepseek.com/v1");
        assert_eq!(p.models[0]["id"], "deepseek-chat");
        assert_eq!(p.thinking_style, "none");
        let dup = ProviderInput { models: vec![json!({"id":"a","contextWindow":8000,"maxOutput":1000}), json!({"id":"a","contextWindow":8000,"maxOutput":1000})], ..ok.clone() };
        assert!(validate(&dup).unwrap_err().contains("重复"));
        let anth = ProviderInput { kind: "ANTHROPIC".into(), base_url: String::new(), ..ok };
        assert_eq!(validate(&anth).unwrap().base_url, "https://api.anthropic.com");
    }

    #[test]
    fn parses_cache_usage() {
        // DeepSeek：prompt_cache_hit_tokens；OpenAI：prompt_tokens_details.cached_tokens（都含在 prompt_tokens 里）
        let d = parse_openai(&json!({"choices":[{"message":{"content":"x"}}],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_cache_hit_tokens":90,"prompt_cache_miss_tokens":10}}));
        assert_eq!((d.input_tokens, d.cache_read_tokens), (100, 90));
        let o = parse_openai(&json!({"choices":[{"message":{"content":"x"}}],"usage":{"prompt_tokens":50,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":40}}}));
        assert_eq!((o.input_tokens, o.cache_read_tokens), (50, 40));
        // Anthropic：input_tokens 不含缓存，换算成总输入
        let a = parse_anthropic(&json!({"content":[{"type":"text","text":"OK"}],"usage":{"input_tokens":10,"cache_read_input_tokens":80,"cache_creation_input_tokens":5,"output_tokens":4}}));
        assert_eq!((a.input_tokens, a.cache_read_tokens, a.cache_write_tokens), (95, 80, 5));
        // 流式
        let mut acc = StreamAcc::default();
        acc.feed(true, &json!({"type":"message_start","message":{"usage":{"input_tokens":3,"cache_read_input_tokens":7}}}), &mut |_| {});
        let t = acc.finish();
        assert_eq!((t.input_tokens, t.cache_read_tokens), (10, 7));
        let mut acc = StreamAcc::default();
        acc.feed(false, &json!({"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":2,"prompt_cache_hit_tokens":16}}), &mut |_| {});
        assert_eq!(acc.finish().cache_read_tokens, 16);
    }

    #[test]
    fn parses_think_tags_and_usage() {
        let r = parse_openai(&json!({"choices":[{"message":{"content":"<think>算一下</think>391"}}],"usage":{"prompt_tokens":10,"completion_tokens":5}}));
        assert_eq!(r.text, "391");
        assert_eq!(r.reasoning, "算一下");
        assert_eq!(r.input_tokens, 10);
        let a = parse_anthropic(&json!({"content":[{"type":"thinking","thinking":"嗯"},{"type":"text","text":"OK"},{"type":"tool_use"}],"usage":{"input_tokens":3,"output_tokens":4}}));
        assert_eq!((a.text.as_str(), a.reasoning.as_str(), a.tool_calls, a.output_tokens), ("OK", "嗯", 1, 4));
    }

    #[test]
    fn thinking_params_by_style() {
        assert_eq!(off_params("qwen", "qwen3"), Some(json!({"enable_thinking": false})));
        assert_eq!(off_params("tags", "x"), None);
        assert_eq!(effort_params("thinking-type", "high", &on_params("thinking-type", "glm")), Some(json!({"thinking":{"type":"enabled"},"reasoning_effort":"high"})));
        assert_eq!(on_params("anthropic", "claude-opus-5-5"), Some(json!({"thinking":{"type":"adaptive"}})));
    }

    #[test]
    fn accumulates_streamed_turns() {
        let mut out = String::new();
        let mut on = |t: &str| out.push_str(t);
        let mut a = StreamAcc::default();
        for c in [
            json!({"choices":[{"delta":{"content":"<think>想一想"}}]}),
            json!({"choices":[{"delta":{"content":"</think>上限是"}}]}),
            json!({"choices":[{"delta":{"content":" 50"}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"memory_search","arguments":"{\"query\":"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"购物车\"}"}}]}}]}),
            json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":7}}),
        ] {
            a.feed(false, &c, &mut on);
        }
        let t = a.finish();
        assert_eq!(out, "上限是 50");
        assert_eq!(t.text, "上限是 50");
        assert_eq!((t.calls[0].id.as_str(), t.calls[0].name.as_str()), ("c1", "memory_search"));
        assert_eq!(t.calls[0].args["query"], "购物车");
        assert_eq!((t.input_tokens, t.output_tokens), (12, 7));

        let mut out = String::new();
        let mut on = |t: &str| out.push_str(t);
        let mut a = StreamAcc::default();
        for c in [
            json!({"type":"message_start","message":{"usage":{"input_tokens":30}}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"好的"}}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"get_status"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
            json!({"type":"message_delta","usage":{"output_tokens":9}}),
        ] {
            a.feed(true, &c, &mut on);
        }
        let t = a.finish();
        assert_eq!(out, "好的");
        assert_eq!(t.calls[0].name, "get_status");
        assert_eq!((t.input_tokens, t.output_tokens), (30, 9));
    }

    #[test]
    fn delete_key_does_not_recurse_and_file_keys_are_removed() {
        // 钥匙串模式：以前这里会无限递归直到栈溢出
        if super::super::rest::keychain_on() {
            delete_key("p_test_never_existed_9f3a");
        }
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("llm-keys.json");
        let mut keys = serde_json::Map::new();
        keys.insert("p_a".into(), json!("sk-a"));
        keys.insert("p_b".into(), json!("sk-b"));
        write_file_keys_at(&p, &keys).unwrap();
        remove_file_key_at(&p, "p_a");
        let left = file_keys_at(&p);
        assert!(left.get("p_a").is_none());
        assert_eq!(left.get("p_b"), Some(&json!("sk-b")));
    }

    #[test]
    fn stream_think_tag_split_across_chunks() {
        for chunks in [vec!["<th", "ink>想", "一想</th", "ink>答案", "是 42"], vec!["\n", "<", "think>x</think>", "答案是 42"], vec!["答", "案是 42"], vec!["<", "b>答案是 42"]] {
            let mut out = String::new();
            let mut on = |t: &str| out.push_str(t);
            let mut a = StreamAcc::default();
            for c in &chunks {
                a.feed(false, &json!({"choices":[{"delta":{"content":c}}]}), &mut on);
            }
            let t = a.finish();
            let want = if chunks[0] == "<" && chunks[1] == "b>答案是 42" { "<b>答案是 42" } else { "答案是 42" };
            assert_eq!(out, want, "{chunks:?}");
            assert_eq!(t.text, want, "{chunks:?}");
        }
    }

    #[test]
    fn stream_flushes_think_prefix_and_keeps_unclosed_reasoning() {
        // 整条回复恰好是 `<think>` 的前缀：流式时一直在等，结束时要补发
        let mut out = String::new();
        let mut a = StreamAcc::default();
        a.feed(false, &json!({"choices":[{"delta":{"content":"<th"}}]}), &mut |t: &str| out.push_str(t));
        assert_eq!(out, "");
        a.flush(&mut |t: &str| out.push_str(t));
        assert_eq!(out, "<th");
        assert_eq!(a.finish().text, "<th");
        // 没闭合的 <think>：正文为空，内容进 reasoning
        let mut a = StreamAcc::default();
        a.feed(false, &json!({"choices":[{"delta":{"content":"<think>想到一半"}}]}), &mut |_| {});
        let mut out = String::new();
        a.flush(&mut |t: &str| out.push_str(t));
        let t = a.finish();
        assert_eq!((out.as_str(), t.text.as_str(), t.reasoning.as_str()), ("", "", "想到一半"));
        // 非流式同样处理
        let r = parse_openai(&json!({"choices":[{"message":{"content":"<think>想到一半"}}]}));
        assert_eq!((r.text.as_str(), r.reasoning.as_str()), ("", "想到一半"));
    }

    #[test]
    fn detects_length_truncation() {
        assert!(parse_openai(&json!({"choices":[{"message":{"content":"半句"},"finish_reason":"length"}]})).truncated);
        assert!(!parse_openai(&json!({"choices":[{"message":{"content":"完整"},"finish_reason":"stop"}]})).truncated);
        assert!(parse_anthropic(&json!({"content":[{"type":"text","text":"半"}],"stop_reason":"max_tokens"})).truncated);
        let mut a = StreamAcc::default();
        a.feed(false, &json!({"choices":[{"delta":{"content":"x"},"finish_reason":"length"}]}), &mut |_| {});
        assert!(a.finish().truncated);
        let mut a = StreamAcc::default();
        a.feed(true, &json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":5}}), &mut |_| {});
        assert!(a.finish().truncated);
    }

    #[test]
    fn output_cap_follows_model_max_output() {
        let provider = Provider {
            id: "p1".into(),
            name: "DeepSeek".into(),
            kind: "OPENAI_COMPAT".into(),
            base_url: "https://api.deepseek.com".into(),
            has_key: true,
            models: vec![],
            enabled: true,
            vendor: Some("deepseek".into()),
            thinking_style: "thinking-type".into(),
            echo_reasoning: true,
            updated_at: 0,
        };
        let resolved = |model: Value| Resolved { provider: provider.clone(), api_key: None, model };
        assert_eq!(resolved(json!({ "id": "deepseek-flash", "maxOutput": 384_000 })).output_cap(4096), 384_000);
        assert_eq!(resolved(json!({ "id": "small", "maxOutput": 2048 })).output_cap(4096), 4096);
        assert_eq!(resolved(json!({ "id": "no-cap" })).output_cap(4096), 16_384);

        // 对话的思考设置 → 请求参数
        let r = resolved(json!({ "id": "deepseek-flash" }));
        assert_eq!(thinking_params(&r, "off"), Some(json!({"thinking":{"type":"disabled"}})));
        assert_eq!(thinking_params(&r, "on"), Some(json!({"thinking":{"type":"enabled"}})));
        assert_eq!(thinking_params(&r, "high"), Some(json!({"thinking":{"type":"enabled"},"reasoning_effort":"high"})));
        // 要求回传思考的提供方：带工具的那一步把思考内容发回去
        let call = ToolCall { id: "c1".into(), name: "t".into(), args: json!({}) };
        let body = chat_body(&r, "s", &[Msg::Assistant { text: String::new(), calls: vec![call], reasoning: "先查".into() }], &[], 100);
        assert_eq!(body["messages"][1]["reasoning_content"], "先查");
    }

    #[test]
    fn stream_guards_tool_index_oom_and_keeps_closed_think_reasoning() {
        let mut a = StreamAcc::default();
        // 超大 index 被安全忽略，不会 OOM
        a.feed(false, &json!({"choices":[{"delta":{"tool_calls":[{"index": 999999999, "id":"bad", "function":{"name":"x","arguments":"{}"}}]}}]}), &mut |_| {});
        // 省略 index 的多个不同 id 工具调用各自成槽，不串扰
        a.feed(false, &json!({"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"t1","arguments":"{\"a\":1}"}}]}}]}), &mut |_| {});
        a.feed(false, &json!({"choices":[{"delta":{"tool_calls":[{"id":"c2","function":{"name":"t2","arguments":"{\"b\":2}"}}]}}]}), &mut |_| {});
        let t = a.finish();
        assert_eq!(t.calls.len(), 2);
        assert_eq!((t.calls[0].id.as_str(), t.calls[0].name.as_str()), ("c1", "t1"));
        assert_eq!((t.calls[1].id.as_str(), t.calls[1].name.as_str()), ("c2", "t2"));

        // 正常闭合的 <think>...</think> 流式回复也保留 reasoning
        let mut a = StreamAcc::default();
        a.feed(false, &json!({"choices":[{"delta":{"content":"<think>推理过程</think>最终答案"}}]}), &mut |_| {});
        let t = a.finish();
        assert_eq!((t.text.as_str(), t.reasoning.as_str()), ("最终答案", "推理过程"));

        // same_origin 防止跨域名复用钥匙串 Key
        assert!(same_origin("https://api.openai.com/v1", "https://api.openai.com/v2"));
        assert!(!same_origin("https://api.openai.com/v1", "https://evil.example/v1"));
        assert!(!same_origin("https://api.openai.com/v1", "http://api.openai.com/v1"));
    }

    #[test]
    fn chat_retries_only_transient_failures() {
        for code in [429, 500, 502, 503, 504, 529] {
            assert!(retryable(code, "x"), "{code}");
        }
        for code in [400, 401, 403, 404, 422] {
            assert!(!retryable(code, "x"), "{code}");
        }
        assert!(retryable(0, "连不上接口：tls connection init failed: Connection reset by peer (os error 54)"));
        assert!(retryable(0, "连不上接口：timed out reading response"));
        assert!(is_timeout("timed out reading response") && !is_timeout("Connection reset by peer"));
    }

    #[test]
    fn anthropic_chat_body_sets_ephemeral_cache_breakpoints() {
        let r = Resolved {
            provider: Provider {
                id: "p_anth".into(),
                name: "Anthropic".into(),
                kind: "ANTHROPIC".into(),
                base_url: "https://api.anthropic.com".into(),
                has_key: true,
                models: vec![],
                enabled: true,
                vendor: Some("anthropic".into()),
                thinking_style: "anthropic".into(),
                echo_reasoning: false,
                updated_at: 0,
            },
            model: json!({ "id": "claude-sonnet-4-6" }),
            api_key: Some("k".into()),
        };
        let tools = vec![ToolDef { name: "t1".into(), description: "d".into(), schema: json!({"type":"object"}) }];
        let body = chat_body(&r, "sys prompt", &[Msg::User("hello".into())], &tools, 1024);
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["messages"][0]["content"][0]["cache_control"]["type"], "ephemeral");
    }

}
