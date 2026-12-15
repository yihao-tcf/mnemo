//! MCP / Skill 管理用的 HTTP 客户端（接口照 cc-switch `proxy/http_client.rs`，MIT）。
//! 智忆没有全局代理设置：本机地址直连，其余跟随系统代理（reqwest 读 `HTTP(S)_PROXY`）。
use reqwest::Client;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

fn base_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .user_agent(concat!("mnemo/", env!("CARGO_PKG_VERSION")))
}

/// 共用客户端
pub fn get() -> Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| base_builder().build().unwrap_or_default())
        .clone()
}

/// 只走 https 的客户端（跳转到 http 直接报错）。带 `Authorization` 的请求用它。
pub fn https_only() -> Result<Client, String> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = base_builder()
        .https_only(true)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// 用调用方自己的参数建客户端：本机地址直连，其余跟随系统代理。
pub(crate) fn build_for_url(builder: reqwest::ClientBuilder, url: &str) -> Result<Client, String> {
    let builder = if is_loopback_url(url) { builder.no_proxy() } else { builder };
    builder.build().map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// 当前代理 URL：智忆没有全局代理设置，恒为 None（跟随系统代理）
pub fn get_current_proxy_url() -> Option<String> {
    None
}

pub fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    match parsed.host() {
        Some(url::Host::Domain(domain)) => host_is_loopback(domain),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

fn host_is_loopback(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}
