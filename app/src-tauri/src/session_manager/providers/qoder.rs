//! Qoder CLI 的会话记录和 Claude Code 同格式
//! （`<qoder>/projects/<编码后的工作目录>/<会话 id>.jsonl`，`uuid` / `parentUuid` / `message` …），
//! 直接复用 Claude 的解析器，只换目录和 Agent id。
//!
//! 没有接入的：
//! - Qoder IDE 的对话在 `SharedClientCache/cache/db/local.db`，提问和回答是加密存储的，读不出来；
//! - QoderWork（`~/.qoderwork/projects`）本地只有内部的摘要请求，不是用户对话。
use std::path::{Path, PathBuf};

use super::claude;
use super::utils::ScanStatus;
use crate::session_manager::{SessionMessage, SessionMeta};

pub const PROVIDER_ID: &str = "qoder";

/// 会话目录：`<qoder>/projects`
pub fn session_roots() -> Vec<PathBuf> {
    vec![crate::qoder_config::data_dir().join("projects")]
}

pub fn cn_roots() -> Vec<PathBuf> {
    vec![crate::qoder_config::cn_dir().join("projects")]
}

pub(crate) fn scan_cn(status: &mut ScanStatus) -> Vec<SessionMeta> {
    cn_roots().iter().filter(|root| root.is_dir() && !session_roots().contains(root))
        .flat_map(|root| claude::scan_sessions_in_root(root, status))
        .map(|mut meta| {
            meta.provider_id = "qoder_cn".into();
            meta.resume_command = Some(format!("qoderclicn --resume {}", meta.session_id));
            meta
        }).collect()
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    session_roots()
        .iter()
        .filter(|root| root.is_dir())
        .flat_map(|root| claude::scan_sessions_in_root(root, status))
        .map(retag)
        .collect()
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    claude::load_messages(path)
}

/// Claude 解析器产出的是 Claude 的 Agent id 和恢复命令，换成 Qoder 的
fn retag(mut meta: SessionMeta) -> SessionMeta {
    meta.provider_id = PROVIDER_ID.to_string();
    meta.resume_command = Some(format!("qodercli --resume {}", meta.session_id));
    meta
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_claude_format_records_as_qoder_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("projects").join("-work-proj");
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            serde_json::json!({"uuid":"u1","parentUuid":"","isSidechain":false,"cwd":"/work/proj","sessionId":"q-1","version":"0.1.29","type":"user","timestamp":"2026-03-09T10:03:49.392Z","message":{"role":"user","content":[{"type":"text","text":"列出文件"}]}}),
            serde_json::json!({"uuid":"a1","parentUuid":"u1","isSidechain":false,"cwd":"/work/proj","sessionId":"q-1","type":"assistant","timestamp":"2026-03-09T10:03:50.000Z","message":{"role":"assistant","content":[{"type":"text","text":"好的"}]}}),
        ];
        let text: String = lines.iter().map(|v| format!("{v}\n")).collect();
        let path = dir.join("q-1.jsonl");
        std::fs::write(&path, text).unwrap();

        let sessions: Vec<_> = claude::scan_sessions_in_root(&temp.path().join("projects"), &mut ScanStatus::default())
            .into_iter()
            .map(retag)
            .collect();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].provider_id, "qoder");
        assert_eq!(sessions[0].title.as_deref(), Some("列出文件"));
        assert_eq!(sessions[0].resume_command.as_deref(), Some("qodercli --resume q-1"));
        assert_eq!(load_messages(&path).unwrap().len(), 2);
    }
}
