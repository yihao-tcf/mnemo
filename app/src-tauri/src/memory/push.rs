//! 受控推送（08 第十节第 4 项）：没有钩子、但每次会重读自己工作区规则文件的 Bot（OpenClaw、Muse），
//! 把最近的关键决定、踩坑、「与事实不符」提醒（带日期，最多 20 行）写进它工作区 `AGENTS.md` 里智忆自己的受控块
//! `<!-- mnemo:push:start -->…<!-- mnemo:push:end -->`。
//!
//! - 每个 Bot 单独开关，默认关（设置 → 连接器 → 一键接入）；
//! - **不写进它的记忆文件**（`MEMORY.md`、`USER.md` 等是红线），块外内容原样保留，第一次改前备份 `.mnemo-bak`；
//! - 打开时写一次，之后跟着自动清理（每天）和每小时整理刷新；关掉时把块剥掉。

use std::path::PathBuf;

use rusqlite::Connection;

use super::{guide, store};
use crate::retrieval::text;

pub const START: &str = "<!-- mnemo:push:start -->";
pub const END: &str = "<!-- mnemo:push:end -->";
/// 能推送的 Bot：工作区里有它每次都读的 AGENTS.md
const AGENTS: [&str; 2] = ["openclaw", "muse"];
const MAX_LINES: usize = 20;
/// 看最近多少天的
const RECENT_DAYS: i64 = 30;

fn target(agent: &str) -> Option<PathBuf> {
    if !AGENTS.contains(&agent) {
        return None;
    }
    guide::targets().into_iter().find(|t| t.agent == agent && !t.standalone).map(|t| t.path)
}

pub fn supported(agent: &str) -> bool {
    target(agent).is_some()
}

fn label(kind: &str) -> &'static str {
    match kind {
        "pitfall" => "踩坑",
        "feedback" => "纠正",
        "user" => "偏好",
        "solution" => "办法",
        _ => "决定",
    }
}

/// 要推送的几行：与事实不符的提醒在前，然后是最近的高可靠决定 / 踩坑
pub fn lines(conn: &Connection) -> Vec<String> {
    let since = store::date_of_ms(crate::retrieval::journal::now_ms() - RECENT_DAYS * 86_400_000);
    // 目录范围（08 第九节）：Bot 的工作区规则文件谁都能读，排除目录 / 白名单外项目的记录不推
    let cfg = crate::settings::load().memory.connect;
    let q = |sql: &str| -> Vec<store::MemoryItem> {
        conn.prepare(&format!("SELECT {} FROM memory_item WHERE {sql}", store::COLS))
            .and_then(|mut s| s.query_map([&since], store::from_row).map(|r| r.flatten().collect::<Vec<_>>()))
            .unwrap_or_default()
            .into_iter()
            .filter(|m| super::connector::dir_allowed_with(&cfg, m.project_dir.as_deref()))
            .collect()
    };
    let mut out = Vec::new();
    for m in q("status = 'active' AND archived_at IS NULL AND verify_status = 'fact_mismatch' AND occurred_on >= ?1 ORDER BY updated_at DESC LIMIT 5") {
        out.push(format!("- {} [与事实不符] 「{}」不要再照着做{}", m.occurred_on, text::truncate_chars(&m.title, 60), m.verify_note.as_deref().map(|n| format!("：{}", text::truncate_chars(n, 80))).unwrap_or_default()));
    }
    for m in q(
        "status = 'active' AND archived_at IS NULL AND COALESCE(verify_status, '') != 'fact_mismatch' AND layer != 'observation'
           AND kind IN ('project', 'pitfall', 'feedback', 'solution') AND (trust >= 0.7 OR salience = 'high' OR kind = 'pitfall')
           AND occurred_on >= ?1 ORDER BY occurred_on DESC, updated_at DESC LIMIT 40",
    ) {
        if out.len() >= MAX_LINES {
            break;
        }
        out.push(format!("- {} [{}] {}", m.occurred_on, label(&m.kind), text::truncate_chars(&m.title, 80)));
    }
    out.truncate(MAX_LINES);
    out
}

fn block(lines: &[String]) -> String {
    format!(
        "{START}\n## 智忆（Mnemo）最近的关键记录\n\n由智忆自动维护（最近 {RECENT_DAYS} 天，最多 {MAX_LINES} 行），不要手改；要细节就去智忆查。\n\n{}\n{END}",
        if lines.is_empty() { "- （最近没有新的关键决定或踩坑）".to_string() } else { lines.join("\n") }
    )
}

/// 替换（或追加）受控块；`body` 为 None 表示剥离。块外内容原样保留
fn splice(existing: &str, body: Option<&str>) -> String {
    let (before, after) = match (existing.find(START), existing.find(END)) {
        (Some(s), Some(e)) if e > s => (existing[..s].trim_end().to_string(), existing[e + END.len()..].trim_start().to_string()),
        _ => (existing.trim_end().to_string(), String::new()),
    };
    let mut out = before;
    if let Some(b) = body {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(b);
    }
    if !after.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&after);
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn write(path: &PathBuf, next: &str) -> Result<(), String> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(next) {
        return Ok(());
    }
    if path.exists() {
        let bak = PathBuf::from(format!("{}.mnemo-bak", path.display()));
        if !bak.exists() {
            let _ = std::fs::copy(path, &bak);
        }
    } else if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    crate::config::atomic_write(path, next.as_bytes()).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
}

/// 推送开着就刷新这个 Bot 的块；返回有没有写
pub fn refresh_one(agent: &str) -> Result<bool, String> {
    if !crate::settings::load().memory.connect.push.get(agent).copied().unwrap_or(false) {
        return Ok(false);
    }
    let path = target(agent).ok_or("这个 Agent 不能受控推送")?;
    let conn = store::open()?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    write(&path, &splice(&existing, Some(&block(&lines(&conn)))))?;
    Ok(true)
}

/// 关掉推送：剥掉块（文件只剩空白就删掉）
pub fn remove(agent: &str) -> Result<(), String> {
    let Some(path) = target(agent) else { return Ok(()) };
    let Ok(existing) = std::fs::read_to_string(&path) else { return Ok(()) };
    if !existing.contains(START) {
        return Ok(());
    }
    let next = splice(&existing, None);
    if next.trim().is_empty() {
        return std::fs::remove_file(&path).map_err(|e| e.to_string());
    }
    write(&path, &next)
}

/// 所有开着推送的 Bot 都刷新一遍（自动清理、每小时整理之后调用）
pub fn refresh_all() -> usize {
    let on: Vec<String> = crate::settings::load().memory.connect.push.into_iter().filter(|(_, v)| *v).map(|(k, _)| k).collect();
    on.iter().filter(|a| refresh_one(a).unwrap_or(false)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splice_keeps_outside_and_strips() {
        let base = "# 我的规则\n\n别动这里\n";
        let with = splice(base, Some(&block(&["- 2026-12-07 [决定] 上限 100".into()])));
        assert!(with.starts_with("# 我的规则") && with.contains("上限 100") && with.contains(END));
        let again = splice(&with, Some(&block(&["- 2026-12-08 [踩坑] 别用 422".into()])));
        assert_eq!(again.matches(START).count(), 1);
        assert!(!again.contains("上限 100") && again.contains("别用 422"));
        assert_eq!(splice(&again, None), base);
    }

    #[test]
    fn lines_put_mismatch_first() {
        let conn = store::test_conn();
        let today = store::today();
        let mk = |title: &str, kind: &str, trust: f64| store::MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: kind.into(), title: title.into(), description: "d".into(), trust, occurred_on: today.clone(), ..Default::default() };
        store::insert(&conn, mk("购物车上限 100", "project", 0.8), "t").unwrap();
        store::insert(&conn, mk("别用 422 表示上限", "pitfall", 0.6), "t").unwrap();
        store::insert(&conn, mk("低可靠的猜测", "project", 0.5), "t").unwrap();
        let mut bad = store::insert(&conn, mk("端口是 3000", "project", 0.8), "t").unwrap();
        bad.verify_status = "fact_mismatch".into();
        store::save(&conn, bad, "verify", "t", None).unwrap();
        let l = lines(&conn);
        assert!(l[0].contains("[与事实不符]") && l[0].contains("端口是 3000"), "{l:?}");
        assert!(l.iter().any(|x| x.contains("[踩坑]")) && l.iter().any(|x| x.contains("[决定] 购物车上限 100")));
        assert!(!l.iter().any(|x| x.contains("低可靠")));
    }
}
