//! Pi（pi coding agent）的会话：`<Pi agent 目录>/sessions/<编码后的工作目录>/<时间>_<id>.jsonl`，
//! 也接受直接放在 `sessions/` 下的文件（`PI_CODING_AGENT_SESSION_DIR` 指向的扁平目录）。
//! 格式和 OpenClaw 相同（OpenClaw 就是基于 Pi 的），复用它的解析；Pi 的分支树按文件顺序全取。
use std::path::{Path, PathBuf};

use super::openclaw;
use super::utils::ScanStatus;
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "pi";

/// 会话目录：`PI_CODING_AGENT_SESSION_DIR` → `<Pi agent 目录>/sessions`
pub fn session_roots() -> Vec<PathBuf> {
    let custom = std::env::var_os("PI_CODING_AGENT_SESSION_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut roots = vec![crate::agent_dirs::data_dir("pi").join("sessions")];
    roots.extend(custom);
    roots
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in session_roots() {
        if !root.is_dir() {
            continue;
        }
        for entry in status.entries(&root) {
            let path = entry.path();
            if status.is_dir(&path) {
                for file in status.entries(&path) {
                    push(&file.path(), status, &mut seen, &mut out);
                }
            } else {
                push(&path, status, &mut seen, &mut out);
            }
        }
    }
    out
}

fn push(path: &Path, status: &mut ScanStatus, seen: &mut std::collections::HashSet<PathBuf>, out: &mut Vec<SessionMeta>) {
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return;
    }
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !seen.insert(key) {
        return;
    }
    if let Some(mut meta) = openclaw::parse_session_with_status(path, None, status) {
        meta.provider_id = PROVIDER_ID.to_string();
        #[cfg(windows)]
        let cmd = format!("pi --session '{}'", path.to_string_lossy().replace('\'', "''"));
        #[cfg(not(windows))]
        let cmd = format!(
            "pi --session {}",
            crate::session_manager::terminal::shell_escape(&path.to_string_lossy())
        );
        meta.resume_command = Some(cmd);
        out.push(meta);
    }
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    openclaw::load_messages(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_sessions_reuse_the_openclaw_format() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("--work-proj--");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-12-07_abc.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"session","id":"abc","timestamp":"2026-12-07T01:00:00Z","cwd":"/work/proj"}"#, "\n",
                r#"{"type":"message","id":"m1","timestamp":"2026-12-07T01:00:01Z","message":{"role":"user","content":[{"type":"text","text":"hello pi"}]}}"#, "\n",
                r#"{"type":"message","id":"m2","timestamp":"2026-12-07T01:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"hi"}]}}"#, "\n",
            ),
        )
        .unwrap();
        let mut out = Vec::new();
        push(&path, &mut ScanStatus::default(), &mut std::collections::HashSet::new(), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].provider_id, "pi");
        assert_eq!(out[0].project_dir.as_deref(), Some("/work/proj"));
        assert_eq!(out[0].title.as_deref(), Some("hello pi"));
        let messages = load_messages(&path).unwrap();
        assert_eq!(messages.len(), 2);
    }
}
