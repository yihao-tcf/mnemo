//! 会话读取模块（移植自 cc-switch，MIT，https://github.com/farion1231/cc-switch）。只读，不提供删除会话。
pub mod cache;
pub mod content;
#[cfg(windows)]
pub(crate) mod hermes_wsl;
pub mod model;
pub mod providers;
pub mod search;
mod search_revision;
pub mod terminal;

use crate::sync_utils::MutexExt;
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

// 其余模型类型从 `session_manager::model` 引用
pub use model::SessionMessage;
use providers::{agy, claude, codex, copilot, cursor, custom, dsh, hermes, kimi, kiro, mcode, octop, openclaw, opencode, pi, qoder, qwen, qwenwork, workbuddy};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub provider_id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_command: Option<String>,
    /// 父会话的 session_id（子 Agent 会话才有）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// 与父会话的关系，目前只有 `subagent`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    /// 子 Agent 的角色（Codex `agent_role`，如 explorer）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_role: Option<String>,
    /// 由哪个外壳应用发起（目前只有 `zcode`），见 `providers::zcode`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    let scan = scan_sessions_with_status();
    let sessions = scan.sessions.clone();
    *RECENT_SCAN.lock_recover() = Some((Instant::now(), scan));
    *LAST_SESSIONS.lock_recover() = Some((Instant::now(), Arc::new(sessions.clone())));
    sessions
}

/// 最近一次会话列表扫描的结果，给 Token 用量统计复用（不消费，可多次取）
static LAST_SESSIONS: LazyLock<Mutex<Option<(Instant, Arc<Vec<SessionMeta>>)>>> =
    LazyLock::new(|| Mutex::new(None));

/// 取 `max_age` 内扫描过的会话列表；没有或太旧时重新扫描
pub fn recent_sessions(max_age: Duration) -> Arc<Vec<SessionMeta>> {
    if let Some((at, sessions)) = LAST_SESSIONS.lock_recover().as_ref() {
        if at.elapsed() <= max_age {
            return sessions.clone();
        }
    }
    Arc::new(scan_sessions())
}

// The index request follows list_sessions. Reuse that scan once, including its
// completeness flags; enabling from a cached page or a queued rerun scans afresh.
static RECENT_SCAN: LazyLock<Mutex<Option<(Instant, SessionScan)>>> =
    LazyLock::new(|| Mutex::new(None));
const SCAN_REUSE_WINDOW: Duration = Duration::from_secs(5);

pub(crate) fn scan_for_index() -> SessionScan {
    take_recent_scan(&RECENT_SCAN, Instant::now()).unwrap_or_else(scan_sessions_with_status)
}

fn take_recent_scan(
    slot: &Mutex<Option<(Instant, SessionScan)>>,
    now: Instant,
) -> Option<SessionScan> {
    slot.lock_recover()
        .take()
        .filter(|(created, _)| now.saturating_duration_since(*created) <= SCAN_REUSE_WINDOW)
        .map(|(_, scan)| scan)
}

pub(crate) struct SessionScan {
    pub sessions: Vec<SessionMeta>,
    pub complete_providers: HashSet<String>,
}

pub(crate) fn scan_sessions_with_status() -> SessionScan {
    use providers::utils::ScanStatus;
    type Scanner = fn(&mut ScanStatus) -> Vec<SessionMeta>;
    let scanners: [(&str, Scanner); 20] = [
        ("codex", codex::scan_sessions_with_status),
        ("claude", claude::scan_sessions_with_status),
        ("qoder", qoder::scan_sessions_with_status),
        ("qoder_cn", qoder::scan_cn),
        ("qwenwork", qwenwork::scan_sessions_with_status),
        ("opencode", opencode::scan_sessions_with_status),
        ("openclaw", openclaw::scan_sessions_with_status),
        ("hermes", hermes::scan_sessions_with_status),
        ("copilot", copilot::scan_sessions_with_status),
        ("mcode", mcode::scan_sessions_with_status),
        ("pi", pi::scan_sessions_with_status),
        ("qwen", qwen::scan_sessions_with_status),
        ("cursor", cursor::scan_sessions_with_status),
        ("kiro", kiro::scan_sessions_with_status),
        ("octop", octop::scan_sessions_with_status),
        // 声明式来源和钩子回写（08 第十节）：会话的 provider 是说明里的 id / 回写的 Agent
        ("custom", custom::scan_sessions_with_status),
        // 以下几个的扫描还不报告读取失败，按完整处理（同上游）
        ("dsh", |_| dsh::scan_sessions()),
        ("agy", |_| agy::scan_sessions()),
        ("workbuddy", |_| workbuddy::scan_sessions()),
        ("kimi", |_| kimi::scan_sessions()),
    ];
    let mut scan = SessionScan {
        sessions: Vec::new(),
        complete_providers: HashSet::new(),
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = scanners
            .into_iter()
            .map(|(provider, scanner)| {
                (
                    provider,
                    scope.spawn(move || {
                        let mut status = ScanStatus::default();
                        let sessions = scanner(&mut status);
                        (sessions, status)
                    }),
                )
            })
            .collect();
        for (provider, handle) in handles {
            // A failed worker is not evidence that all its sessions were deleted.
            if let Ok((sessions, status)) = handle.join() {
                scan.sessions.extend(sessions);
                if !status.incomplete {
                    if provider == "custom" {
                        scan.complete_providers.extend(custom::provider_ids());
                    } else {
                        scan.complete_providers.insert(provider.to_string());
                    }
                }
            }
        }
    });
    providers::zcode::tag_sessions(&mut scan.sessions);
    scan.sessions.sort_by(|a, b| {
        let a_ts = a.last_active_at.or(a.created_at).unwrap_or(0);
        let b_ts = b.last_active_at.or(b.created_at).unwrap_or(0);
        b_ts.cmp(&a_ts)
    });
    scan
}

pub fn load_messages(provider_id: &str, source_path: &str) -> Result<Vec<SessionMessage>, String> {
    if custom::owns(provider_id, source_path) {
        return custom::load_messages(provider_id, Path::new(source_path));
    }
    if provider_id == "opencode" && source_path.starts_with("sqlite:") {
        return opencode::load_messages_sqlite(source_path);
    }
    if provider_id == "hermes" && source_path.starts_with("sqlite:") {
        return hermes::load_messages_sqlite(source_path);
    }
    if provider_id == "qwenwork" {
        return qwenwork::load_messages_sqlite(source_path);
    }
    if provider_id == "cursor" && source_path.starts_with("sqlite:") {
        return cursor::load_messages_sqlite(source_path);
    }
    if provider_id == "octop" {
        return octop::load_messages_sqlite(source_path);
    }
    if provider_id == "mcode" {
        return mcode::load_messages(source_path);
    }
    let path = Path::new(source_path);
    match provider_id {
        "codex" => codex::load_messages(path),
        "claude" => claude::load_messages(path),
        "dsh" => dsh::load_messages(path),
        "opencode" => opencode::load_messages(path),
        "openclaw" => openclaw::load_messages(path),
        "agy" => agy::load_messages(path),
        "hermes" => hermes::load_messages(path),
        "workbuddy" => workbuddy::load_messages(path),
        "qoder" | "qoder_cn" => qoder::load_messages(path),
        "kimi" => kimi::load_messages(path),
        "copilot" => copilot::load_messages(path),
        "pi" => pi::load_messages(path),
        "qwen" => qwen::load_messages(path),
        "cursor" => cursor::load_messages(path),
        "kiro" => kiro::load_messages(path),
        _ => Err(format!("Unsupported provider: {provider_id}")),
    }
}

/// 一次读取的结果：解析结果、是否命中缓存、耗时（含校验与指纹）
pub struct LoadedTranscript {
    pub transcript: Arc<cache::Transcript>,
    pub cached: bool,
    pub parse_ms: u64,
}

/// 校验 `source_path` 归属后读取会话，未变化的源直接用 [`cache::TranscriptCache`]。
/// 解析仍走上面的 [`load_messages`] 分发。
pub fn load_transcript(provider_id: &str, source_path: &str) -> Result<LoadedTranscript, String> {
    let started = Instant::now();
    let source = content::validate_source(provider_id, source_path)?;
    let fingerprint = cache::source_fingerprint(&source)
        .map_err(|e| format!("Failed to read session source: {e}"))?;
    let key = (source.provider_id.clone(), source.raw.clone());
    let (transcript, cached) = cache::global().get_or_load(key, fingerprint, || {
        load_messages(&source.provider_id, &source.load_path()).map(cache::Transcript::new)
    })?;
    Ok(LoadedTranscript {
        transcript,
        cached,
        parse_ms: started.elapsed().as_millis() as u64,
    })
}

fn provider_roots(provider_id: &str) -> Result<Vec<PathBuf>, String> {
    let roots = match provider_id {
        "codex" => codex::session_roots(),
        "claude" => vec![crate::config::get_claude_config_dir().join("projects")],
        "dsh" => dsh::session_roots(),
        "opencode" => vec![opencode::get_opencode_data_dir()],
        "openclaw" => vec![crate::openclaw_config::get_openclaw_dir().join("agents")],
        "hermes" => vec![crate::hermes_config::get_hermes_dir().join("sessions")],
        "workbuddy" => workbuddy::session_roots(),
        "agy" => agy::session_roots(),
        "qoder" => qoder::session_roots(),
        "qoder_cn" => qoder::cn_roots(),
        "qwenwork" => qwenwork::session_roots(),
        "kimi" => kimi::session_roots(),
        "copilot" => copilot::session_roots(),
        "pi" => pi::session_roots(),
        "qwen" => qwen::session_roots(),
        "cursor" => cursor::session_roots(),
        "kiro" => kiro::session_roots(),
        "octop" => octop::session_roots(),
        "mcode" => vec![crate::agent_dirs::data_dir("mcode")],
        _ => return Err(format!("Unsupported provider: {provider_id}")),
    };

    Ok(roots)
}

fn canonicalize_existing_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("{label} not found: {}", path.display()));
    }

    path.canonicalize()
        .map_err(|e| format!("Failed to resolve {label} {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_reuses_a_fresh_scan_once_and_preserves_incomplete_providers() {
        let now = Instant::now();
        let slot = Mutex::new(Some((
            now,
            SessionScan {
                sessions: Vec::new(),
                // Claude failed; Codex really has no sessions. These flags must
                // survive reuse so only Codex's old index is eligible for pruning.
                complete_providers: HashSet::from(["codex".into()]),
            },
        )));
        let scan = take_recent_scan(&slot, now).unwrap();
        assert!(scan.sessions.is_empty());
        assert_eq!(scan.complete_providers, HashSet::from(["codex".into()]));
        assert!(take_recent_scan(&slot, now).is_none());

        *slot.lock().unwrap() = Some((now, scan));
        assert!(
            take_recent_scan(&slot, now + SCAN_REUSE_WINDOW + Duration::from_secs(1)).is_none()
        );
        assert!(slot.lock().unwrap().is_none());
    }
}
