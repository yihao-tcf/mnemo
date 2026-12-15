//! 端到端：换数据目录（迁移）→ 新启动的进程（mnemo-mcp）读写新目录、日志也写在新目录 → 恢复默认。
//! 全部在临时 HOME 里进行。

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::json;

#[test]
fn moving_the_data_directory_end_to_end() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("MNEMO_DATA_DIR");
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    std::env::remove_var("CODEX_HOME");
    let default_dir = home.join(".mnemo");

    // 默认目录里先有数据：设置、标注库（开着连接、WAL 里有没落盘的写入）、索引
    let mut s = mnemo_lib::settings::load();
    s.language = Some("zh".into());
    mnemo_lib::settings::save(s).unwrap();
    let journal = mnemo_lib::retrieval::journal::open().unwrap();
    journal.execute("INSERT INTO embedding_model (model_id, config_json, created_at) VALUES ('m1', '{}', 1)", []).unwrap();
    mnemo_lib::retrieval::index::open().unwrap();
    assert!(default_dir.join("mnemo.db").exists());

    let info = mnemo_lib::data_store::info();
    assert_eq!(info["current"], json!(default_dir));
    assert_eq!(info["pendingRestart"], false);
    assert!(info["entries"].as_array().unwrap().iter().any(|e| e["key"] == "journal" && e["exists"] == true && e["rebuildable"] == false));

    // ── 迁移到新目录 ──
    let target = home.join("Data/MnemoStore");
    let after = mnemo_lib::data_store::set_location(Some(target.to_str().unwrap()), true).unwrap();
    assert_eq!(after["next"], json!(target));
    assert_eq!(after["current"], json!(default_dir), "本进程重启前仍用旧目录");
    assert_eq!(after["pendingRestart"], true);
    for f in ["settings.json", "mnemo.db", "index.db"] {
        assert!(target.join(f).exists(), "{f} 应该被复制过去");
    }
    assert!(default_dir.join("mnemo.db").exists(), "旧数据不删");
    // 开着连接、WAL 里的写入也在副本里（SQLite 备份接口）
    let copied = rusqlite::Connection::open(target.join("mnemo.db")).unwrap();
    let n: i64 = copied.query_row("SELECT COUNT(*) FROM embedding_model", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    drop(journal);

    // 目标里已有数据时再迁移：拒绝，免得覆盖
    let again = mnemo_lib::data_store::set_location(Some(target.to_str().unwrap()), true);
    assert!(again.unwrap_err().contains("已经有智忆的数据"), "再迁移一次会覆盖刚复制的数据，要拒绝");
    let other = home.join("Other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("mnemo.db"), b"").unwrap();
    assert!(mnemo_lib::data_store::set_location(Some(other.to_str().unwrap()), true).unwrap_err().contains("已经有智忆的数据"));
    // 不迁移、直接使用：可以
    mnemo_lib::data_store::set_location(Some(target.to_str().unwrap()), false).unwrap();

    // ── 新进程用新目录：mnemo-mcp 启动、握手，日志写在新目录 ──
    let mut child = Command::new(env!("CARGO_BIN_EXE_mnemo-mcp"))
        .env("HOME", &home)
        .env_remove("MNEMO_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "loc-e2e" } } })).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"mnemo\""));
    let log = std::fs::read_to_string(target.join("logs/mnemo-mcp.log")).expect("日志应写在新目录");
    assert!(log.contains(&format!("数据目录 {}", target.display())), "{log}");
    let conn: i64 = rusqlite::Connection::open(target.join("mnemo.db"))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM mcp_connection WHERE client_name = 'loc-e2e'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(conn, 1, "新进程的调用记录写进新目录的库");

    // ── 恢复默认：指针删掉 ──
    let back = mnemo_lib::data_store::set_location(None, false).unwrap();
    assert_eq!(back["next"], json!(default_dir));
    assert!(!default_dir.join("location.json").exists());
}
