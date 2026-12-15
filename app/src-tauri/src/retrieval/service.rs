//! 智忆本体（GUI / devbridge）里常驻的检索服务：
//!
//! - 定时增量同步索引（设置里的「自动同步」和间隔），启动时同步一次（可关）；
//! - HTTP 方式的 MCP 服务（`http.rs`），设置改了就重新应用；
//! - MCP 认证 Token：随机生成，存在 `~/.mnemo/mcp-token`（只有本人可读），可以重新生成；
//! - 给设置页的接入信息：HTTP 地址、各 Agent 的添加命令（HTTP 和 stdio 两种）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use serde_json::{json, Value};

use super::api::{self, Emit};
use super::{http, index};

static STARTED: AtomicBool = AtomicBool::new(false);

/// 启动（只第一次调用生效）：定时同步 + 按设置开 HTTP MCP
pub fn start(emit: Option<Emit>) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        if crate::settings::load().retrieval.sync_on_startup {
            api::start_sync(emit.clone());
        }
        loop {
            std::thread::sleep(Duration::from_secs(30));
            let cfg = crate::settings::load().retrieval;
            if cfg.auto_sync && !index::status().running && index::is_stale(Duration::from_secs(cfg.sync_interval_minutes.max(1) as u64 * 60)) {
                api::start_sync(emit.clone());
            }
        }
    });
    std::thread::spawn(http::apply);
}

/// 设置保存后调用：HTTP 服务按新配置启停 / 换端口
pub fn settings_changed() {
    if STARTED.load(Ordering::SeqCst) {
        std::thread::spawn(http::apply);
    }
}

// ─── Token ─────────────────────────────────────────────────────────────────

fn token_path() -> PathBuf {
    crate::config::get_app_config_dir().join("mcp-token")
}

static TOKEN: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if getrandom::getrandom(&mut buf).is_err() {
        // 取不到系统随机数时退而用时间和进程号混合（不该发生）
        let seed = format!("{:?}{}", std::time::SystemTime::now(), std::process::id());
        use sha2::Digest;
        buf = sha2::Sha256::digest(seed.as_bytes()).to_vec();
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn write_token(token: &str) -> Result<(), String> {
    let path = token_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&path, token).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// 当前 Token（第一次用时生成）
pub fn token() -> String {
    if let Some(t) = TOKEN.read().ok().and_then(|t| t.clone()) {
        return t;
    }
    let t = std::fs::read_to_string(token_path()).map(|s| s.trim().to_string()).unwrap_or_default();
    let t = if t.len() >= 32 {
        t
    } else {
        let fresh = format!("mnemo_{}", random_hex(24));
        if let Err(e) = write_token(&fresh) {
            log::warn!("保存 MCP Token 失败：{e}");
        }
        fresh
    };
    if let Ok(mut g) = TOKEN.write() {
        *g = Some(t.clone());
    }
    t
}

/// 重新生成 Token：旧 Token 立即失效，已接入的 Agent 要换成新的
pub fn regenerate_token() -> Result<String, String> {
    let fresh = format!("mnemo_{}", random_hex(24));
    write_token(&fresh)?;
    if let Ok(mut g) = TOKEN.write() {
        *g = Some(fresh.clone());
    }
    Ok(fresh)
}

// ─── 接入信息 ──────────────────────────────────────────────────────────────

/// 设置页「MCP」用：服务状态、地址，以及各 Agent 的添加命令。
/// `reveal` 为 false 时命令里的 Token 用占位符（界面上点「显示」再要真值）
pub fn mcp_info(reveal: bool) -> Value {
    let cfg = crate::settings::load().retrieval.mcp;
    let status = http::status();
    let auth = cfg.auth_enabled || cfg.allow_lan;
    let url = format!("http://127.0.0.1:{}/mcp", cfg.port);
    let token = token();
    let shown = if reveal { token.clone() } else { "<TOKEN>".to_string() };
    let header = format!("Authorization: Bearer {shown}");
    let mut claude = format!("claude mcp add --scope user --transport http mnemo {url}");
    if auth {
        claude.push_str(&format!(" --header \"{header}\""));
    }
    let mut codex = format!("[mcp_servers.mnemo]\nurl = \"{url}\"");
    if auth {
        codex.push_str(&format!("\nhttp_headers = {{ \"Authorization\" = \"Bearer {shown}\" }}"));
    }
    let mut server = json!({ "type": "http", "url": url });
    if auth {
        server["headers"] = json!({ "Authorization": format!("Bearer {shown}") });
    }
    let stdio = api::mcp_binary().map(|p| p.to_string_lossy().into_owned()).map(|b| {
        json!({
            "binary": b,
            "claude": format!("claude mcp add --scope user mnemo -- \"{b}\""),
            "codex": format!("codex mcp add mnemo -- \"{b}\""),
            "json": { "mcpServers": { "mnemo": { "command": b } } },
        })
    });
    json!({
        "settings": cfg,
        "status": status,
        "url": url,
        "authRequired": auth,
        "tokenPreview": format!("{}…{}", &token[..10.min(token.len())], &token[token.len().saturating_sub(4)..]),
        "token": if reveal { Some(token) } else { None },
        "http": { "claude": claude, "codex": codex, "json": { "mcpServers": { "mnemo": server } } },
        "stdio": stdio,
    })
}
