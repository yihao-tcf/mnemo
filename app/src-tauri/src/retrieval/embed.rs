//! 向量模型（可选）。默认没有，开箱只用 BM25。
//!
//! 向量模型在「设置 → 模型」里配：在模型服务里把模型标成「向量」，再在「模型分工 → 向量检索模型」里选一个。
//! 这里的 `ModelConfig` 是那个模型的配置（维度、指纹、门槛），`provider_id` 指向模型服务，
//! 地址和 API Key 取自模型服务；只有分工里选中的那个参与检索和向量化。
//!
//! 向量只用于记忆条目（`memory::recall`，存 `vectors.db` 的 `memory_vec`），历史会话只走关键字；
//! 旧版本的会话片段向量表启动时删掉（`drop_session_vectors`），单独配置的向量模型迁移成模型服务（`migrate_legacy`）。
//!
//! - 接口统一按 OpenAI 兼容的 `POST {endpoint}/v1/embeddings`：本机 Ollama（`http://127.0.0.1:11434`）
//!   和大多数远程服务商都支持；
//! - 远程（非本机地址）必须先确认「内容会发到这个服务」（`consent_at`），发送前脱敏，
//!   API Key 存系统钥匙串；
//! - 向量存 `~/.mnemo/vectors.db`，检索时在内存里算余弦；
//! - 注册时用固定探测文本存指纹，之后可检测服务商是否悄悄换了模型。

use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{journal, text};

const PROBE_TEXT: &str = "智忆 Mnemo 向量模型指纹探测：登录超时排查与配置修改";
const KEYRING_SERVICE: &str = "mnemo-embedding";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelConfig {
    pub model_id: String,
    /// 所属模型服务（设置 → 模型）；有它时地址、Key 都取模型服务的
    pub provider_id: Option<String>,
    pub name: String,
    /// `ollama` / `openai_compat`
    pub provider: String,
    /// 服务根地址，如 `http://127.0.0.1:11434`、`https://api.siliconflow.cn`
    pub endpoint: String,
    pub request_model: String,
    pub request_dims: Option<u32>,
    pub dims: Option<usize>,
    /// 单段最多送多少字符
    pub max_chars: usize,
    pub query_prefix: String,
    pub doc_prefix: String,
    pub weight: f64,
    /// 相关度门槛：余弦低于它不算命中
    pub min_cosine: f64,
    pub batch_size: usize,
    pub rpm_limit: Option<u32>,
    /// 发送前脱敏（远程默认开）
    pub redact: bool,
    /// 远程：用户确认「内容会发到这个服务」的时间
    pub consent_at: Option<i64>,
    pub price_per_mtok: Option<f64>,
    pub used_tokens: u64,
    pub has_key: bool,
    pub fingerprint: Option<Vec<f32>>,
    pub enabled: bool,
    /// idle / ready / error / changed
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: i64,
}

impl Default for ModelConfig {
    fn default() -> Self {
        ModelConfig {
            model_id: String::new(),
            provider_id: None,
            name: String::new(),
            provider: "ollama".into(),
            endpoint: "http://127.0.0.1:11434".into(),
            request_model: String::new(),
            request_dims: None,
            dims: None,
            max_chars: 2000,
            query_prefix: String::new(),
            doc_prefix: String::new(),
            weight: 1.0,
            min_cosine: 0.45,
            batch_size: 16,
            rpm_limit: None,
            redact: false,
            consent_at: None,
            price_per_mtok: None,
            used_tokens: 0,
            has_key: false,
            fingerprint: None,
            enabled: true,
            status: "idle".into(),
            last_error: None,
            created_at: 0,
        }
    }
}

impl ModelConfig {
    /// 地址是不是本机（本机的不算远程，不用确认、不脱敏）
    pub fn is_local(&self) -> bool {
        url::Url::parse(&self.endpoint)
            .ok()
            .and_then(|u| u.host_str().map(|h| matches!(h, "localhost" | "127.0.0.1" | "::1" | "[::1]")))
            .unwrap_or(false)
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.endpoint).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
    }

    fn timeout(&self) -> Duration {
        if self.is_local() {
            Duration::from_secs(8)
        } else {
            Duration::from_secs(2)
        }
    }

    fn prepare(&self, text: &str) -> String {
        let cleaned = if self.redact || !self.is_local() { text::redact_for_remote(text) } else { text::redact(text) };
        text::truncate_chars(&cleaned, self.max_chars)
    }
}

/// 预设推荐（Ollama 的模型名）
pub fn presets() -> Vec<ModelConfig> {
    vec![
        ModelConfig { model_id: "bge-m3".into(), name: "bge-m3（Ollama）".into(), request_model: "bge-m3".into(), min_cosine: 0.45, ..Default::default() },
        ModelConfig {
            model_id: "nomic-embed-text".into(),
            name: "nomic-embed-text（Ollama，轻量）".into(),
            request_model: "nomic-embed-text".into(),
            query_prefix: "search_query: ".into(),
            doc_prefix: "search_document: ".into(),
            min_cosine: 0.5,
            ..Default::default()
        },
        ModelConfig {
            model_id: "qwen3-embedding".into(),
            name: "Qwen3-Embedding-0.6B（Ollama，中文）".into(),
            request_model: "qwen3-embedding:0.6b".into(),
            min_cosine: 0.4,
            ..Default::default()
        },
    ]
}

// ─── 配置读写（存在 mnemo.db，不可重建） ────────────────────────────────────

pub fn list_models() -> Vec<ModelConfig> {
    let Ok(conn) = journal::open() else { return Vec::new() };
    let mut stmt = match conn.prepare("SELECT config_json FROM embedding_model ORDER BY created_at") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = stmt.query_map([], |r| r.get::<_, String>(0));
    rows.map(|r| r.flatten().filter_map(|j| serde_json::from_str(&j).ok()).collect()).unwrap_or_default()
}

pub fn get_model(model_id: &str) -> Option<ModelConfig> {
    list_models().into_iter().find(|m| m.model_id == model_id)
}

pub fn save_model(model: &ModelConfig) -> rusqlite::Result<()> {
    let conn = journal::open()?;
    conn.execute(
        "INSERT INTO embedding_model (model_id, config_json, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(model_id) DO UPDATE SET config_json = excluded.config_json",
        params![model.model_id, serde_json::to_string(model).unwrap_or_default(), model.created_at],
    )?;
    Ok(())
}

pub fn remove_model(model_id: &str) -> rusqlite::Result<()> {
    let conn = journal::open()?;
    conn.execute("DELETE FROM embedding_model WHERE model_id = ?1", params![model_id])?;
    let _ = keyring::Entry::new(KEYRING_SERVICE, model_id).and_then(|e| e.delete_credential());
    Ok(())
}

/// 新增模型：探测维度、存指纹。远程的先不启用，等用户确认
pub fn add_model(mut model: ModelConfig, api_key: Option<String>) -> Result<ModelConfig, String> {
    let model_id = sanitize_id(if model.model_id.is_empty() { &model.request_model } else { &model.model_id });
    if model_id.is_empty() || model.request_model.trim().is_empty() || model.endpoint.trim().is_empty() {
        return Err("模型名和服务地址不能为空".into());
    }
    if list_models().iter().any(|m| m.model_id == model_id) {
        return Err(format!("已经有一个叫 {model_id} 的模型"));
    }
    model.model_id = model_id;
    model.endpoint = model.endpoint.trim().trim_end_matches('/').trim_end_matches("/v1").to_string();
    if model.name.trim().is_empty() {
        model.name = model.request_model.clone();
    }
    model.created_at = journal::now_ms();
    if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
        set_api_key(&model.model_id, &key)?;
        model.has_key = true;
    }
    if !model.is_local() {
        model.redact = true;
        model.enabled = model.consent_at.is_some();
        model.provider = "openai_compat".into();
    }
    let probe = embed_texts(&model, &[PROBE_TEXT.to_string()], model.timeout() * 4).map_err(|e| format!("连不上模型服务：{e}"))?;
    let v = probe.into_iter().next().ok_or("模型没有返回向量")?;
    model.dims = Some(v.len());
    model.fingerprint = Some(v);
    model.status = "ready".into();
    save_model(&model).map_err(|e| e.to_string())?;
    if model.enabled && model.is_local() {
        std::thread::spawn(crate::memory::recall::embed_pending);
    }
    Ok(model)
}

fn sanitize_id(raw: &str) -> String {
    raw.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c.to_ascii_lowercase() } else { '-' }).collect::<String>().trim_matches('-').to_string()
}

pub fn set_api_key(model_id: &str, key: &str) -> Result<(), String> {
    keyring::Entry::new(KEYRING_SERVICE, model_id)
        .and_then(|e| e.set_password(key.trim()))
        .map_err(|e| format!("写入系统钥匙串失败：{e}"))
}

fn api_key(model: &ModelConfig) -> Option<String> {
    if let Some(pid) = &model.provider_id {
        return crate::memory::llm::read_key(pid);
    }
    if !model.has_key {
        return None;
    }
    keyring::Entry::new(KEYRING_SERVICE, &model.model_id).and_then(|e| e.get_password()).ok()
}

// ─── 模型分工：向量检索模型 ──────────────────────────────────────────────────

/// 模型服务的接口地址 → 向量接口的服务根（去掉末尾的 /v1）
fn endpoint_of(base_url: &str) -> String {
    base_url.trim().trim_end_matches('/').trim_end_matches("/v1").to_string()
}

/// 分工里选中的向量模型对应的索引配置 ID（还没登记过时 None）
pub fn role_model_id() -> Option<String> {
    let r = crate::settings::load().memory.vector_model?;
    list_models().into_iter().find(|m| m.provider_id.as_deref() == Some(r.provider_id.as_str()) && m.request_model == r.model_id).map(|m| m.model_id)
}

/// 选择向量检索模型：登记（探测维度、存指纹）并写进设置。远程服务要带 `consent`（确认内容会发到这个服务）
pub fn set_role(provider_id: Option<&str>, model_id: Option<&str>, consent: bool) -> Result<Value, String> {
    let mut settings = crate::settings::load();
    let (Some(pid), Some(mid)) = (provider_id.filter(|s| !s.is_empty()), model_id.filter(|s| !s.is_empty())) else {
        settings.memory.vector_model = None;
        crate::settings::save(settings)?;
        return Ok(json!({ "model": Value::Null }));
    };
    let provider = crate::memory::llm::get(pid)?.ok_or("模型服务不存在")?;
    let entry = provider.models.iter().find(|m| m["id"].as_str() == Some(mid)).ok_or("模型服务里没有这个模型")?;
    if entry["modelType"].as_str() != Some("embedding") {
        return Err("只能选标成「向量」的模型".into());
    }
    if provider.kind == "ANTHROPIC" {
        return Err("Anthropic 接口没有向量模型".into());
    }
    let endpoint = endpoint_of(&provider.base_url);
    let existing = list_models().into_iter().find(|m| m.provider_id.as_deref() == Some(pid) && m.request_model == mid);
    let model = match existing {
        Some(mut m) => {
            m.endpoint = endpoint;
            m.name = format!("{} · {}", provider.name, mid);
            m.has_key = provider.has_key;
            m.enabled = true;
            if !m.is_local() && m.consent_at.is_none() {
                if !consent {
                    return Err("需要先确认：内容会发到这个服务".into());
                }
                m.consent_at = Some(journal::now_ms());
            }
            save_model(&m).map_err(|e| e.to_string())?;
            m
        }
        None => {
            let draft = ModelConfig {
                model_id: format!("{}-{}", sanitize_id(&provider.name), sanitize_id(mid)),
                provider_id: Some(pid.to_string()),
                name: format!("{} · {}", provider.name, mid),
                provider: if provider.kind == "OLLAMA" { "ollama".into() } else { "openai_compat".into() },
                endpoint,
                request_model: mid.to_string(),
                has_key: provider.has_key,
                consent_at: consent.then(journal::now_ms),
                ..Default::default()
            };
            if !draft.is_local() && !consent {
                return Err("需要先确认：内容会发到这个服务".into());
            }
            let mut m = add_model(draft, None)?;
            // add_model 远程默认不启用（等确认）；这里已确认
            if !m.is_local() {
                m.enabled = true;
                save_model(&m).map_err(|e| e.to_string())?;
            }
            m
        }
    };
    settings.memory.vector_model = Some(crate::settings::ModelRef { provider_id: pid.into(), model_id: mid.into() });
    crate::settings::save(settings)?;
    std::thread::spawn(crate::memory::recall::embed_pending);
    Ok(json!({ "model": model }))
}

/// 旧版本在「向量模型 & 索引」里单独配置的模型 → 模型服务（地址相同的并进已有服务），Key 挪进模型服务的钥匙串条目。
/// 分工还没选向量模型时，选第一个启用的旧模型。返回迁移的数量
pub fn migrate_legacy() -> usize {
    use crate::memory::llm;
    let legacy: Vec<ModelConfig> = list_models().into_iter().filter(|m| m.provider_id.is_none()).collect();
    if legacy.is_empty() {
        return 0;
    }
    let mut n = 0;
    for mut m in legacy {
        let base_url = format!("{}/v1", m.endpoint.trim_end_matches('/'));
        let kind = if m.provider == "ollama" || m.endpoint.contains(":11434") { "OLLAMA" } else { "OPENAI_COMPAT" };
        let entry = json!({ "id": m.request_model, "displayName": m.name, "contextWindow": 8192, "maxOutput": 1024, "modelType": "embedding" });
        let providers = llm::list().unwrap_or_default();
        let found = providers.into_iter().find(|p| endpoint_of(&p.base_url) == endpoint_of(&base_url));
        let key = api_key(&m);
        let result = match found {
            Some(p) => {
                let mut models = p.models.clone();
                if !models.iter().any(|x| x["id"].as_str() == Some(m.request_model.as_str())) {
                    models.push(entry);
                }
                let input = llm::ProviderInput {
                    name: p.name.clone(),
                    kind: p.kind.clone(),
                    base_url: p.base_url.clone(),
                    api_key: if p.has_key { None } else { key.clone().map(Some) },
                    models,
                    enabled: Some(p.enabled),
                    vendor: p.vendor.clone(),
                    thinking_style: Some(p.thinking_style.clone()),
                    echo_reasoning: Some(p.echo_reasoning),
                };
                llm::save(Some(&p.id), &input)
            }
            None => {
                let input = llm::ProviderInput {
                    name: format!("向量 · {}", if m.host().is_empty() { m.name.clone() } else { m.host() }),
                    kind: kind.into(),
                    base_url,
                    api_key: key.clone().map(Some),
                    models: vec![entry],
                    enabled: Some(true),
                    ..Default::default()
                };
                llm::save(None, &input)
            }
        };
        match result {
            Ok(p) => {
                m.provider_id = Some(p.id.clone());
                m.has_key = p.has_key;
                if save_model(&m).is_ok() {
                    n += 1;
                    let mut s = crate::settings::load();
                    if s.memory.vector_model.is_none() && m.enabled {
                        s.memory.vector_model = Some(crate::settings::ModelRef { provider_id: p.id.clone(), model_id: m.request_model.clone() });
                        let _ = crate::settings::save(s);
                    }
                }
            }
            Err(e) => log::warn!("迁移向量模型 {} 失败：{e}", m.model_id),
        }
    }
    n
}

// ─── HTTP ──────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum EmbedError {
    Http(u16, String),
    Transport(String),
    Format(String),
}

impl std::fmt::Display for EmbedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EmbedError::Http(code, body) => write!(f, "HTTP {code}: {}", text::truncate_chars(body, 200)),
            EmbedError::Transport(e) => write!(f, "{e}"),
            EmbedError::Format(e) => write!(f, "返回格式不对：{e}"),
        }
    }
}

/// 调一次 `/v1/embeddings`，返回归一化后的向量
pub fn embed_texts(model: &ModelConfig, inputs: &[String], timeout: Duration) -> Result<Vec<Vec<f32>>, EmbedError> {
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();
    let mut req = agent.post(&format!("{}/v1/embeddings", model.endpoint)).set("Content-Type", "application/json");
    if let Some(key) = api_key(model) {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    let mut body = json!({ "model": model.request_model, "input": inputs });
    if let Some(d) = model.request_dims {
        body["dimensions"] = json!(d);
    }
    let resp = match req.send_json(body) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => return Err(EmbedError::Http(code, r.into_string().unwrap_or_default())),
        Err(e) => return Err(EmbedError::Transport(e.to_string())),
    };
    let value: Value = resp.into_json().map_err(|e| EmbedError::Format(e.to_string()))?;
    let data = value["data"].as_array().ok_or_else(|| EmbedError::Format("缺少 data".into()))?;
    let mut out = vec![Vec::new(); inputs.len()];
    for (i, item) in data.iter().enumerate() {
        let idx = item["index"].as_u64().map(|n| n as usize).unwrap_or(i);
        let v: Vec<f32> = item["embedding"].as_array().ok_or_else(|| EmbedError::Format("缺少 embedding".into()))?.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
        if idx < out.len() {
            out[idx] = normalize(v);
        }
    }
    if out.iter().any(Vec::is_empty) {
        return Err(EmbedError::Format("向量数量不对".into()));
    }
    if let Some(tokens) = value["usage"]["prompt_tokens"].as_u64() {
        add_usage(&model.model_id, tokens);
    }
    Ok(out)
}

fn add_usage(model_id: &str, tokens: u64) {
    if let Some(mut m) = get_model(model_id) {
        m.used_tokens += tokens;
        let _ = save_model(&m);
    }
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// ─── 向量库 ────────────────────────────────────────────────────────────────

pub fn vectors_path() -> PathBuf {
    crate::config::get_app_config_dir().join("vectors.db")
}

/// 删掉旧版本留下的会话片段向量表（历史会话不用向量），`memory_vec` 不动
pub fn drop_session_vectors() {
    if !vectors_path().exists() {
        return;
    }
    if let Ok(conn) = Connection::open(vectors_path()) {
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let had: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('vec', 'askvec')", [], |r| r.get(0)).unwrap_or(0);
        if had > 0 && conn.execute_batch("DROP TABLE IF EXISTS vec; DROP TABLE IF EXISTS askvec;").is_ok() {
            let _ = conn.execute_batch("VACUUM;");
            log::info!("已删除历史会话的向量表");
        }
    }
}

/// 可参与检索的模型：模型分工里选中的那个，且启用、远程已确认、不是「已变化」状态
pub fn active_models(only: Option<&[String]>) -> Vec<ModelConfig> {
    let Some(role) = role_model_id() else { return Vec::new() };
    list_models()
        .into_iter()
        .filter(|m| m.model_id == role)
        .filter(|m| m.enabled && m.dims.is_some() && m.status != "changed" && (m.is_local() || m.consent_at.is_some()))
        .filter(|m| only.map(|o| o.iter().any(|x| x == &m.model_id)).unwrap_or(true))
        .collect()
}

/// 查询向量（超时就跳过这一路）
pub fn embed_query(model: &ModelConfig, query: &str) -> Result<Vec<f32>, EmbedError> {
    let input = format!("{}{}", model.query_prefix, model.prepare(query));
    embed_texts(model, &[input], model.timeout()).map(|mut v| v.remove(0))
}

/// 文档向量（和记忆入库时同一种文本：doc_prefix + 脱敏），用来比「这条和库里哪条像」（超时就跳过）
pub fn embed_doc(model: &ModelConfig, doc: &str) -> Result<Vec<f32>, EmbedError> {
    let input = format!("{}{}", model.doc_prefix, model.prepare(doc));
    embed_texts(model, &[input], model.timeout()).map(|mut v| v.remove(0))
}

/// 用探测文本比对指纹：服务商悄悄换了模型（相似度明显下降或维度变了）就标成 changed，暂停使用
pub fn check_fingerprint(model_id: &str) -> Result<f32, String> {
    let mut model = get_model(model_id).ok_or("没有这个模型")?;
    let v = embed_texts(&model, &[PROBE_TEXT.to_string()], model.timeout() * 4).map_err(|e| e.to_string())?.remove(0);
    let Some(fp) = model.fingerprint.clone() else {
        model.fingerprint = Some(v);
        save_model(&model).map_err(|e| e.to_string())?;
        return Ok(1.0);
    };
    let sim = if fp.len() == v.len() { cosine(&fp, &v) } else { 0.0 };
    if sim < 0.98 {
        model.status = "changed".into();
        model.last_error = Some(if fp.len() != v.len() { format!("向量维度从 {} 变成了 {}", fp.len(), v.len()) } else { format!("探测相似度降到 {sim:.3}") });
        save_model(&model).map_err(|e| e.to_string())?;
    }
    Ok(sim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_detection_and_remote_redaction() {
        let local = ModelConfig { endpoint: "http://127.0.0.1:11434".into(), ..Default::default() };
        assert!(local.is_local());
        let remote = ModelConfig { endpoint: "https://api.example.com".into(), max_chars: 100, ..Default::default() };
        assert!(!remote.is_local());
        assert_eq!(remote.host(), "api.example.com");
        assert!(remote.prepare("写信给 a@b.com，password=abc12345").contains("[邮箱]"));
        assert_eq!(sanitize_id(" Qwen3-Embedding:0.6b "), "qwen3-embedding-0.6b");
    }

    #[test]
    fn normalized_cosine() {
        let v = normalize(vec![3.0, 4.0]);
        assert!((cosine(&v, &v) - 1.0).abs() < 1e-6);
    }
}
