//! ZCode 是个外壳：内置 Claude Code、Codex、Gemini CLI、OpenCode，
//! 真正的会话记录落在各自的默认目录里，已经被对应的解析器扫到了。
//! 这里只读 ZCode 自己的索引库 `zcode.db`，给这些会话打上「来自 ZCode」的标记（`origin`），
//! 左侧树把它们归到 ZCode 下；读取仍走原 Agent 的解析器，不重复计数。
//!
//! `zcode.db` 的 `sessions` 表：Codex、Gemini CLI 会话的 `id` 就是原生会话 id；
//! Claude Code 会话另记在 `claude_code_session_id`。
//! 位置：macOS `~/Library/Application Support/ai.z.zcode/zcode.db`，Windows `%APPDATA%\ai.z.zcode\zcode.db`。
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::session_manager::SessionMeta;

pub const ORIGIN: &str = "zcode";

/// ZCode 数据目录：设置里指定的 → 系统应用数据目录下的 `ai.z.zcode`
pub fn data_dir() -> PathBuf {
    crate::settings::override_dir("zcode").unwrap_or_else(default_data_dir)
}

pub fn default_data_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(crate::config::get_home_dir)
        .join("ai.z.zcode")
}

/// (原 Agent id, 原生会话 id) → ZCode 里的标题
type Index = HashMap<(String, String), Option<String>>;

fn load_index(db: &Path) -> rusqlite::Result<Index> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let mut stmt = conn.prepare("SELECT id, agent_id, title, claude_code_session_id FROM sessions")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut index = Index::new();
    for (id, agent, title, claude_id) in rows.flatten() {
        let title = title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty() && t != "New Task");
        let key = match agent.as_deref() {
            Some("claude-code") => claude_id.map(|cid| ("claude".to_string(), cid)),
            Some("codex") => Some(("codex".to_string(), id)),
            Some("gemini-cli") => Some(("gemini".to_string(), id)),
            Some("opencode") => Some(("opencode".to_string(), id)),
            _ => None,
        };
        if let Some(key) = key {
            index.insert(key, title);
        }
    }
    Ok(index)
}

/// 给 ZCode 发起的会话打标记；原会话没有标题时用 ZCode 的标题
pub fn tag_sessions(sessions: &mut [SessionMeta]) {
    let db = data_dir().join("zcode.db");
    if !db.is_file() {
        return;
    }
    match load_index(&db) {
        Ok(index) => apply(&index, sessions),
        Err(e) => log::warn!("读取 ZCode 索引失败 {}: {e}", db.display()),
    }
}

fn apply(index: &Index, sessions: &mut [SessionMeta]) {
    if index.is_empty() {
        return;
    }
    for session in sessions.iter_mut() {
        let key = (session.provider_id.clone(), session.session_id.clone());
        if let Some(title) = index.get(&key) {
            session.origin = Some(ORIGIN.to_string());
            if session.title.as_deref().map_or(true, |t| t.trim().is_empty()) {
                session.title = title.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_claude_and_codex_sessions_launched_from_zcode() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("zcode.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT, agent_id TEXT, title TEXT, claude_code_session_id TEXT);
             INSERT INTO sessions VALUES
               ('z1', 'claude-code', '安全审计', 'cc-1'),
               ('cx-1', 'codex', '你好呀', NULL),
               ('z3', 'claude-code', 'New Task', NULL);",
        )
        .unwrap();
        let index = load_index(&db).unwrap();
        let meta = |provider: &str, id: &str, title: Option<&str>| SessionMeta {
            provider_id: provider.into(),
            session_id: id.into(),
            title: title.map(str::to_string),
            ..Default::default()
        };
        let mut sessions = vec![
            meta("claude", "cc-1", None),
            meta("codex", "cx-1", Some("原标题")),
            meta("claude", "other", Some("x")),
        ];
        apply(&index, &mut sessions);
        assert_eq!(sessions[0].origin.as_deref(), Some("zcode"));
        assert_eq!(sessions[0].title.as_deref(), Some("安全审计"));
        assert_eq!(sessions[1].origin.as_deref(), Some("zcode"));
        assert_eq!(sessions[1].title.as_deref(), Some("原标题"));
        assert_eq!(sessions[2].origin, None);
    }
}
