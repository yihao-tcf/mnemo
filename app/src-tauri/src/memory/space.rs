//! 空间（Space）：Project 之上的逻辑容器。
//!
//! - Project 沿用 `workspace.rs` 的归并（git 仓库根 / 远端 / worktree）；
//! - 默认一个 Project 一个同名 Space：第一次遇到某个项目的目录时自动建一条 `memory_space`；
//! - 用户可以把多个强关联的仓库并进同一个 Space（共享 `spaces/<space>/wiki/`、`MEMORY.md` 与检索加权）；
//! - 目录归属按 Project 标识判断：同一仓库的不同克隆、worktree、子目录都落在同一个 Space。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::retrieval::journal;
use crate::sync_utils::MutexExt;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Space {
    pub space_id: String,
    pub name: String,
    pub description: Option<String>,
    pub project_dirs: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 目录 → Project 标识（解析要读 .git，缓存）
static PROJECT_IDS: LazyLock<Mutex<HashMap<String, (String, String)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 目录规范化：存在的目录解析软链接（macOS 的 /tmp → /private/tmp 等），去掉末尾的 `/`
pub fn norm(dir: &str) -> String {
    let d = dir.trim().trim_end_matches('/');
    std::fs::canonicalize(d).ok().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty()).unwrap_or_else(|| d.to_string())
}

/// (Project 标识, Project 显示名)
pub fn project_of(dir: &str) -> (String, String) {
    let dir = norm(dir);
    if let Some(v) = PROJECT_IDS.lock_recover().get(&dir) {
        return v.clone();
    }
    let info = crate::workspace::resolve(&dir);
    let v = (info.project_id, info.project_name);
    PROJECT_IDS.lock_recover().insert(dir, v.clone());
    v
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Space> {
    Ok(Space {
        space_id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        project_dirs: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        created_at: r.get(4)?,
        updated_at: r.get(5)?,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<Space>, String> {
    let mut stmt = conn
        .prepare("SELECT space_id, name, description, project_dirs_json, created_at, updated_at FROM memory_space ORDER BY name COLLATE NOCASE")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Space>, String> {
    conn.query_row("SELECT space_id, name, description, project_dirs_json, created_at, updated_at FROM memory_space WHERE space_id = ?1", [id], row)
        .optional()
        .map_err(|e| e.to_string())
}

/// Vault 里的目录名：小写字母数字和 `-`，中文保留
pub fn slugify(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { '-' })
        .collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() {
        "space".into()
    } else {
        s.chars().take(60).collect()
    }
}

fn unique_id(conn: &Connection, base: &str) -> String {
    let mut id = base.to_string();
    let mut n = 2;
    while get(conn, &id).ok().flatten().is_some() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// 目录所属空间：已有空间里有同一 Project 的目录就归它；否则自动建一个同名空间
pub fn space_of_dir(conn: &Connection, dir: &str) -> Option<String> {
    if dir.trim().is_empty() {
        return None;
    }
    let dir = norm(dir);
    let dir = dir.as_str();
    let (pid, pname) = project_of(dir);
    let spaces = list(conn).ok()?;
    for s in &spaces {
        if s.project_dirs.iter().any(|d| {
            let d = norm(d);
            d == dir || dir.starts_with(&format!("{d}/")) || project_of(&d).0 == pid
        }) {
            return Some(s.space_id.clone());
        }
    }
    let now = journal::now_ms();
    let id = unique_id(conn, &slugify(&pname));
    conn.execute(
        "INSERT INTO memory_space (space_id, name, description, project_dirs_json, created_at, updated_at) VALUES (?1, ?2, NULL, ?3, ?4, ?4)",
        params![id, pname, serde_json::to_string(&vec![dir]).unwrap_or_default(), now],
    )
    .ok()?;
    Some(id)
}

/// 同一空间里的所有项目目录（检索加权用）
pub fn dirs_of(conn: &Connection, space_id: &str) -> Vec<String> {
    get(conn, space_id).ok().flatten().map(|s| s.project_dirs).unwrap_or_default()
}

/// 两个目录的关系：2 = 同一 Project，1 = 同一 Space 的关联 Project，0 = 无关
pub fn relation(conn: &Connection, a: &str, b: &str) -> u8 {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if project_of(a).0 == project_of(b).0 || a.starts_with(b) || b.starts_with(a) {
        return 2;
    }
    match (space_of_existing(conn, a), space_of_existing(conn, b)) {
        (Some(x), Some(y)) if x == y => 1,
        _ => 0,
    }
}

/// 只查不建
pub fn space_of_existing(conn: &Connection, dir: &str) -> Option<String> {
    if dir.trim().is_empty() {
        return None;
    }
    let dir = norm(dir);
    let pid = project_of(&dir).0;
    list(conn)
        .ok()?
        .into_iter()
        .find(|s| {
            s.project_dirs.iter().any(|d| {
                let d = norm(d);
                dir == d || dir.starts_with(&format!("{d}/")) || project_of(&d).0 == pid
            })
        })
        .map(|s| s.space_id)
}

/// 新建 / 修改空间：名称、说明、项目目录。目录从别的空间挪过来时，从原空间去掉
pub fn save(conn: &Connection, id: Option<&str>, name: &str, description: Option<&str>, dirs: &[String]) -> Result<Space, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("空间名称不能为空".into());
    }
    let dirs: Vec<String> = dirs.iter().map(|d| d.trim().trim_end_matches('/').to_string()).filter(|d| !d.is_empty()).collect();
    let now = journal::now_ms();
    let id = match id.filter(|s| !s.is_empty()) {
        Some(id) => {
            get(conn, id)?.ok_or("没有这个空间")?;
            conn.execute(
                "UPDATE memory_space SET name = ?2, description = ?3, project_dirs_json = ?4, updated_at = ?5 WHERE space_id = ?1",
                params![id, name, description, serde_json::to_string(&dirs).unwrap_or_default(), now],
            )
            .map_err(|e| e.to_string())?;
            id.to_string()
        }
        None => {
            let id = unique_id(conn, &slugify(name));
            conn.execute(
                "INSERT INTO memory_space (space_id, name, description, project_dirs_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, name, description, serde_json::to_string(&dirs).unwrap_or_default(), now],
            )
            .map_err(|e| e.to_string())?;
            id
        }
    };
    // 目录只能属于一个空间
    for other in list(conn)?.into_iter().filter(|s| s.space_id != id) {
        let keep: Vec<String> = other.project_dirs.iter().filter(|d| !dirs.iter().any(|x| x == *d)).cloned().collect();
        if keep.len() != other.project_dirs.len() {
            conn.execute("UPDATE memory_space SET project_dirs_json = ?2, updated_at = ?3 WHERE space_id = ?1", params![other.space_id, serde_json::to_string(&keep).unwrap_or_default(), now])
                .map_err(|e| e.to_string())?;
        }
    }
    reassign(conn)?;
    get(conn, &id)?.ok_or_else(|| "保存失败".into())
}

/// 把 `from` 并进 `into`：目录、记忆、Wiki 都归到 `into`，删掉 `from`
pub fn merge(conn: &Connection, from: &str, into: &str) -> Result<Space, String> {
    if from == into {
        return Err("不能合并到自己".into());
    }
    let a = get(conn, from)?.ok_or("没有要合并的空间")?;
    let b = get(conn, into)?.ok_or("没有目标空间")?;
    let mut dirs = b.project_dirs.clone();
    for d in a.project_dirs {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    conn.execute("UPDATE memory_space SET project_dirs_json = ?2, updated_at = ?3 WHERE space_id = ?1", params![into, serde_json::to_string(&dirs).unwrap_or_default(), journal::now_ms()])
        .map_err(|e| e.to_string())?;
    conn.execute("UPDATE memory_item SET space_id = ?2 WHERE space_id = ?1", params![from, into]).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM memory_space WHERE space_id = ?1", [from]).map_err(|e| e.to_string())?;
    super::wiki::move_space(conn, from, into)?;
    get(conn, into)?.ok_or_else(|| "合并失败".into())
}

pub fn delete(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM memory_space WHERE space_id = ?1", [id]).map_err(|e| e.to_string())?;
    conn.execute("UPDATE memory_item SET space_id = NULL WHERE space_id = ?1", [id]).map_err(|e| e.to_string())?;
    reassign(conn)?;
    Ok(())
}

/// 按目录重新归空间（改了空间目录后）
pub fn reassign(conn: &Connection) -> Result<usize, String> {
    let rows: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn.prepare("SELECT memory_id, project_dir, space_id FROM memory_item WHERE project_dir IS NOT NULL").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut n = 0;
    for (id, dir, cur) in rows {
        let sp = space_of_dir(conn, &dir);
        if sp != cur {
            conn.execute("UPDATE memory_item SET space_id = ?2 WHERE memory_id = ?1", params![id, sp]).map_err(|e| e.to_string())?;
            n += 1;
        }
    }
    Ok(n)
}

/// 空间列表（界面）：带记忆数、Wiki 页数
pub fn overview(conn: &Connection) -> Result<Value, String> {
    let count = |sql: &str, id: &str| conn.query_row(sql, [id], |r| r.get::<_, i64>(0)).unwrap_or(0);
    Ok(json!(list(conn)?
        .into_iter()
        .map(|s| {
            let id = s.space_id.clone();
            let mut v = json!(s);
            v["memories"] = json!(count("SELECT COUNT(*) FROM memory_item WHERE space_id = ?1 AND status = 'active'", &id));
            v["wikiPages"] = json!(count("SELECT COUNT(*) FROM wiki_page WHERE space_id = ?1", &id));
            v
        })
        .collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::test_conn;

    #[test]
    fn auto_creates_and_merges_spaces() {
        let conn = test_conn();
        let a = space_of_dir(&conn, "/tmp/mnemo-space-test/alpha").unwrap();
        assert_eq!(space_of_dir(&conn, "/tmp/mnemo-space-test/alpha/src").as_deref(), Some(a.as_str()), "子目录归同一空间");
        let b = space_of_dir(&conn, "/tmp/mnemo-space-test/beta").unwrap();
        assert_ne!(a, b);
        assert_eq!(relation(&conn, "/tmp/mnemo-space-test/alpha", "/tmp/mnemo-space-test/beta"), 0);
        merge(&conn, &b, &a).unwrap();
        assert_eq!(relation(&conn, "/tmp/mnemo-space-test/alpha", "/tmp/mnemo-space-test/beta"), 1, "合并后是同空间关联项目");
        assert_eq!(slugify("Mnemo Desktop!"), "mnemo-desktop");
    }
}
