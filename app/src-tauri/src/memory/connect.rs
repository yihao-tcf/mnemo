//! L1 主动读写协议的共用内核：MCP 工具、本机 HTTP REST、`mnemo` 命令行调的都是这里，行为一致。
//!
//! - `daily_append`：向今天的每日笔记追加一个主题记录或状态更正（只追加，不回改前文），每条要点同时写成一条 Agent 记忆；
//! - `wiki_read`：按问题搜问题页、按主题整页读，或列目录。

use rusqlite::Connection;
use serde_json::{json, Value};

use super::notes::{self, TopicBlock};
use super::{mcp_tools, recall, space, store, wiki};
use crate::retrieval::text;

/// 调用方身份：写入者标识、Agent id、工作目录、会话
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// `agent:<客户端名>` / `cli` / `rest:<客户端>`
    pub writer: String,
    pub agent: Option<String>,
    pub cwd: Option<String>,
    pub session: Option<String>,
    /// MCP 连接（回声判定用；REST / CLI 没有）
    pub conn_id: Option<String>,
}

impl Caller {
    pub fn from_args(writer: &str, client: Option<&str>, args: &Value, cwd: Option<String>) -> Self {
        let agent = args["agent"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or_else(|| mcp_tools::agent_of(client));
        Caller {
            writer: writer.to_string(),
            agent,
            cwd: args["cwd"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or(cwd),
            session: args["caller_session_id"].as_str().or_else(|| args["session_id"].as_str()).filter(|s| !s.is_empty()).map(str::to_string),
            conn_id: None,
        }
    }
}

fn strs(v: &Value) -> Vec<String> {
    mcp_tools::strs(v)
}

/// 每日笔记追加
/// 密钥检查（05 第七节）：每日笔记 Markdown 和 fts_note 也只能落脱敏后的文字；含私钥 / 助记词的要点整条拒绝。
/// 返回（脱敏后的主题, 脱敏后的要点, 被拒绝要点的结果）
fn sanitize_append(topic: &str, bullets: Vec<String>) -> Result<(String, Vec<String>, Vec<Value>), String> {
    let topic_scan = text::secret_scan(topic);
    if !topic_scan.blocked.is_empty() {
        return Err("topic 含私钥或助记词，已拒绝写入".into());
    }
    let mut rejected = Vec::new();
    let mut safe = Vec::new();
    for b in bullets {
        let scan = text::secret_scan(&b);
        if scan.blocked.is_empty() {
            safe.push(scan.cleaned);
        } else {
            let kinds: Vec<&str> = scan.blocked.iter().map(|h| h.kind).collect();
            rejected.push(json!({ "title": text::truncate_chars(&scan.cleaned, 60), "error": format!("含{}，已拒绝写入（私钥和助记词不能存进记忆库和笔记）", kinds.join(" / ")) }));
        }
    }
    Ok((topic_scan.cleaned, safe, rejected))
}

pub fn daily_append(conn: &Connection, args: &Value, c: &Caller) -> Result<Value, String> {
    // 目录范围（08 第九节）：范围外不写
    super::connector::check_note(c.cwd.as_deref())?;
    let topic = args["topic"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or("topic 不能为空")?;
    let raw_bullets: Vec<String> = strs(&args["bullets"]).into_iter().map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).take(12).collect();
    // supersedes 可以是旧结论的文字说明，也会写进笔记：同样脱敏
    let supersedes: Vec<String> = strs(&args["supersedes"]).into_iter().map(|x| text::secret_scan(&x).cleaned).collect();
    if raw_bullets.is_empty() && supersedes.is_empty() {
        return Err("bullets 不能为空".into());
    }
    let (topic, bullets, mut results) = sanitize_append(topic, raw_bullets)?;
    if bullets.is_empty() && supersedes.is_empty() {
        return Err("要点都含私钥或助记词，已全部拒绝写入".into());
    }
    let topic = topic.as_str();
    let is_update = args["is_update"].as_bool().unwrap_or(!supersedes.is_empty());
    let date = match args["date"].as_str().filter(|d| !d.is_empty()) {
        Some(d) => store::normalize_date(d)?,
        None => store::today(),
    };
    let name = c.agent.as_deref().map(recall::agent_name).unwrap_or_else(|| if c.writer == "cli" { "CLI".into() } else { "Agent".into() });
    let project = c.cwd.as_deref().map(|d| space::project_of(d).1).filter(|p| !p.is_empty());
    let tag = match &project {
        Some(p) => format!("[{name} @ {p}]"),
        None => format!("[{name}]"),
    };
    // 每条要点写成一条 Agent 记忆（可检索；可靠度按 Agent 写入，等人工复核）
    let mut ids = Vec::new();
    let old_ids: Vec<&String> = supersedes.iter().filter(|s| s.starts_with("m_")).collect();
    for (i, b) in bullets.iter().enumerate() {
        let mut it = json!({
            "title": text::truncate_chars(b, 60),
            "description": text::truncate_chars(&format!("{topic}：{b}"), 200),
            "body": b,
            "kind": args["kind"].as_str().unwrap_or("project"),
            "occurred_on": date,
        });
        if i == 0 && is_update {
            if let Some(old) = old_ids.first() {
                it["op"] = json!("supersede");
                it["memory_id"] = json!(old);
            }
        }
        let r = mcp_tools::write_one_in(conn, &it, &c.writer, c.agent.clone(), c.cwd.clone(), c.session.clone(), c.conn_id.clone(), true);
        match r {
            Ok(v) => {
                if let Some(id) = v["id"].as_str() {
                    ids.push(id.to_string());
                }
                results.push(v);
            }
            Err(e) => results.push(json!({ "title": b, "error": e })),
        }
    }
    // 其余 supersede 的旧记忆（只能动允许 Agent 改的）
    if is_update {
        if let Some(new_id) = ids.first() {
            let scope = super::connector::Scope::for_caller(c.cwd.as_deref());
            for old in old_ids.iter().skip(1) {
                if let Ok(Some(m)) = store::get(conn, old) {
                    // 观察不能直接取代（can_modify 已挡）；看不到的项目的记忆也不能取代
                    if store::can_modify(&m, "mnemo", false) && scope.sees_item(&m) {
                        let _ = store::supersede(conn, old, new_id, &c.writer);
                    }
                }
            }
        }
    }
    for m in &ids {
        let _ = conn.execute("UPDATE memory_item SET day_id = ?1 WHERE memory_id = ?2", rusqlite::params![format!("daily:{date}"), m]);
    }
    let block = TopicBlock {
        title: topic.to_string(),
        is_update,
        bullets: bullets.iter().map(|b| format!("{tag} {b}")).collect(),
        supersedes: supersedes.clone(),
        // 文件路径一般不含密钥，但也是 Agent 传来的原文、同样写进笔记：和要点一样脱敏
        updated_files: strs(&args["updated_files"]).into_iter().map(|f| text::secret_scan(&f).cleaned).collect(),
    };
    let spaces: Vec<String> = c.cwd.as_deref().and_then(|d| space::space_of_dir(conn, d)).into_iter().collect();
    notes::append(conn, &date, &[block], None, &spaces, &c.writer)?;
    std::thread::spawn(recall::embed_pending);
    Ok(json!({
        "date": date,
        "file": notes::rel_of(&date),
        "memories": ids,
        "results": results,
        "message": format!("已追加到 {date} 的每日笔记「{topic}」"),
    }))
}

/// Wiki 读取
pub fn wiki_read(conn: &Connection, args: &Value, c: &Caller) -> Result<Value, String> {
    let space_hint = args["space"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or_else(|| c.cwd.clone());
    let scope = super::connector::Scope::for_caller(c.cwd.as_deref());
    wiki::tool_read_scoped(conn, space_hint.as_deref(), args["topic"].as_str(), args["list_only"].as_bool().unwrap_or(false), args["query"].as_str(), Some(&scope))
}

/// MCP 工具定义（追加到 memory 工具后面）
pub fn tools() -> Value {
    json!([
        {
            "name": "daily_append",
            "title": "追加每日笔记",
            "description": "向今天的每日笔记追加一个主题记录或状态更正（只追加，不改前文）。做出决定、结论变了时写一次；结论推翻了旧记忆就 is_update=true 并在 supersedes 写旧记忆 ID。",
            "inputSchema": { "type": "object", "properties": {
                "topic": { "type": "string", "description": "主题（短语）" },
                "bullets": { "type": "array", "items": { "type": "string" }, "description": "要点，每条一句" },
                "is_update": { "type": "boolean", "description": "是对旧结论的更正" },
                "supersedes": { "type": "array", "items": { "type": "string" }, "description": "被取代的旧记忆 ID（m_…）或旧结论说明" },
                "cwd": { "type": "string", "description": "你的工作目录（HTTP 接入时传）" },
                "caller_session_id": { "type": "string" }
            }, "required": ["topic", "bullets"] }
        },
        {
            "name": "wiki_read",
            "title": "读取 Wiki 问题页",
            "description": "项目的问题页（离线 Dreaming 基于观察合成并核验过的体系化知识，每页回答一个问题，含证据锚点）。先用 query 按问题搜页，再用 topic 读整页；list_only=true 列出目录。比多次零散检索更省；stale=true 的页有新知识还没并入，用到时再 memory_search 核对。",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "按问题搜页（返回排好序的页面、问题和摘要）" },
                "topic": { "type": "string", "description": "页面标题或主题（读整页）" },
                "space": { "type": "string", "description": "空间 ID 或项目目录（默认当前工作目录所在空间）" },
                "list_only": { "type": "boolean", "description": "只列目录" },
                "cwd": { "type": "string" }
            } }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_append_validates() {
        let conn = store::test_conn();
        let c = Caller { writer: "cli".into(), ..Default::default() };
        assert!(daily_append(&conn, &json!({ "bullets": ["x"] }), &c).is_err());
        assert!(daily_append(&conn, &json!({ "topic": "t" }), &c).is_err());
        // 全部要点都含私钥：拒绝，且不落笔记
        let err = daily_append(&conn, &json!({ "topic": "t", "bullets": ["-----BEGIN RSA PRIVATE KEY-----\nMIIEow"] }), &c).unwrap_err();
        assert!(err.contains("拒绝"), "{err}");
    }

    #[test]
    fn append_writes_only_redacted_text() {
        let (topic, bullets, rejected) = sanitize_append(
            "数据库密码：abcd1234 的处理",
            vec!["连接串里 DB_PASSWORD=hunter2hunter2 要换".into(), "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl".into(), "普通要点".into()],
        )
        .unwrap();
        assert!(!topic.contains("abcd1234"), "{topic}");
        assert_eq!(bullets.len(), 2);
        assert!(!bullets[0].contains("hunter2hunter2"), "{}", bullets[0]);
        assert!(bullets[0].contains("[已隐藏:密钥]"));
        assert_eq!(bullets[1], "普通要点");
        assert_eq!(rejected.len(), 1);
        assert!(!rejected[0].to_string().contains("b3Bl"));
    }
}
