//! 同一个会话 ID 有多个源文件（Claude Code 续接 / 分叉出的新文件沿用原会话 ID）：
//! 片段取并集，后写入的文件不能把另一个文件独有的片段删掉；阅读页按源文件取片段。

use serde_json::{json, Value};
use std::path::Path;

fn line(v: Value) -> String {
    format!("{v}\n")
}

fn user(session: &str, cwd: &str, uuid: &str, ts: &str, text: &str) -> String {
    line(json!({ "type": "user", "sessionId": session, "cwd": cwd, "uuid": uuid, "timestamp": ts, "message": { "role": "user", "content": text } }))
}

fn assistant(session: &str, cwd: &str, uuid: &str, ts: &str, text: &str) -> String {
    line(json!({
        "type": "assistant", "sessionId": session, "cwd": cwd, "uuid": uuid, "timestamp": ts,
        "message": { "id": format!("msg_{uuid}"), "role": "assistant", "model": "claude-test", "content": [{ "type": "text", "text": text }] }
    }))
}

fn write(home: &Path, project: &Path, file: &str, body: &str) -> String {
    let dir = home.join(".claude/projects").join(project.to_string_lossy().replace(['/', '.'], "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{file}.jsonl"));
    std::fs::write(&path, body).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn segments_from_all_source_files_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let project = home.join("work/app");
    std::fs::create_dir_all(&project).unwrap();
    let cwd = project.to_string_lossy().into_owned();
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");

    // 原文件：两问
    let main = write(
        &home,
        &project,
        "s-main",
        &[
            user("s-main", &cwd, "u1", "2026-11-01T09:00:00Z", "第一问：配置文件放在哪"),
            assistant("s-main", &cwd, "a1", "2026-11-01T09:01:00Z", "放在 config 目录"),
            user("s-main", &cwd, "u2", "2026-11-01T09:10:00Z", "第二问：原文件独有的问题 水仙花"),
            assistant("s-main", &cwd, "a2", "2026-11-01T09:11:00Z", "原文件独有的回答"),
        ]
        .concat(),
    );
    // 续接出的新文件：沿用原会话 ID，带着第一问的副本，再加自己的一问（消息更少，后写入也不能删掉第二问）
    let fork = write(
        &home,
        &project,
        "s-fork",
        &[
            user("s-main", &cwd, "u1", "2026-11-01T09:00:00Z", "第一问：配置文件放在哪"),
            assistant("s-main", &cwd, "a1", "2026-11-01T09:01:00Z", "放在 config 目录"),
            user("s-main", &cwd, "f3", "2026-11-02T09:00:00Z", "第三问：分叉文件独有的问题 郁金香"),
        ]
        .concat(),
    );
    mnemo_lib::session_manager::scan_sessions();
    mnemo_lib::retrieval::index::sync(&|_| {});

    let conn = mnemo_lib::retrieval::index::open().unwrap();
    let segs = |conn: &rusqlite::Connection| -> Vec<(String, Option<String>)> {
        let mut stmt = conn.prepare("SELECT ask, source_path FROM segment WHERE session_id = 'claude:s-main' ORDER BY seq").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
    };
    let all = segs(&conn);
    let asks: Vec<&str> = all.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(asks.len(), 3, "{all:?}");
    assert!(asks.iter().any(|a| a.contains("水仙花")) && asks.iter().any(|a| a.contains("郁金香")), "{all:?}");
    // 每段记下自己来自哪个文件
    assert!(all.iter().any(|(a, s)| a.contains("水仙花") && s.as_deref() == Some(main.as_str())), "{all:?}");
    assert!(all.iter().any(|(a, s)| a.contains("郁金香") && s.as_deref() == Some(fork.as_str())), "{all:?}");

    // 只有分叉文件更新：原文件独有的片段仍在
    std::fs::write(
        &fork,
        std::fs::read_to_string(&fork).unwrap() + &assistant("s-main", &cwd, "f4", "2026-11-02T09:01:00Z", "分叉文件的回答"),
    )
    .unwrap();
    mnemo_lib::session_manager::scan_sessions();
    mnemo_lib::retrieval::index::sync(&|_| {});
    let asks: Vec<String> = segs(&conn).into_iter().map(|(a, _)| a).collect();
    assert!(asks.iter().any(|a| a.contains("水仙花")), "分叉文件更新后，原文件独有的片段不能被删：{asks:?}");

    // 阅读页按源文件找片段：分叉文件里第 2 条消息（第三问）在分叉文件里，不会挂到原文件的第二问上
    let in_fork = mnemo_lib::retrieval::index::segment_at("claude:s-main", 2, Some(&fork)).unwrap().unwrap();
    let in_main = mnemo_lib::retrieval::index::segment_at("claude:s-main", 2, Some(&main)).unwrap().unwrap();
    assert_ne!(in_fork.segment_id, in_main.segment_id);
}
