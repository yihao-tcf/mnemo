//! 从登录 shell 读取 PATH（思路同 cc-switch `commands/tool_discovery.rs`，MIT）。
//! GUI 启动的进程只继承 launchd 的最小 PATH，MCP 连通性检测拉起 npx / uvx 前要补上。

/// 登录 shell 的 PATH，进程内只解析一次；限时 10 秒。第一次调用会阻塞，异步代码里放进 `spawn_blocking`。
#[cfg(not(target_os = "windows"))]
pub(crate) fn cached_login_shell_path() -> Option<String> {
    static PATH: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(login_shell_path);
    PATH.clone()
}

#[cfg(target_os = "windows")]
pub(crate) fn cached_login_shell_path() -> Option<String> {
    None
}

#[cfg(not(target_os = "windows"))]
fn login_shell_path() -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    const MARKER: &str = "__MNEMO_LOGIN_PATH__";
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| s.starts_with('/') && std::path::Path::new(s).exists())
        .unwrap_or_else(|| "/bin/sh".to_string());
    let mut child = Command::new(shell)
        .arg("-lc")
        .arg(format!("printf '%s%s' '{MARKER}' \"$PATH\""))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    let (_, path) = out.rsplit_once(MARKER)?;
    let path = path.trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// 合并两段 PATH：`primary` 全部保留在前，`extra` 中未出现过的段按序追加；空段丢弃。
pub(crate) fn merge_path_segments(primary: &str, extra: &str) -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<&str> = Vec::new();
    for segment in primary.split(sep).chain(extra.split(sep)) {
        if segment.is_empty() || !seen.insert(segment) {
            continue;
        }
        merged.push(segment);
    }
    merged.join(&sep.to_string())
}
