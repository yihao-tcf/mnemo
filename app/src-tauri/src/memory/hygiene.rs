//! 自动清理（05 第五节第 1 小节）：每天一次，规则软归档，不用模型。
//!
//! | 规则 | 条件 | 动作 |
//! | --- | --- | --- |
//! | 久未使用 | 智忆记录（`owner = mnemo`）、不是 user / feedback、可靠度 < 0.85、不是保底条目、没被 `MEMORY.md` / Wiki 引用，距最近一次取用 / 采用 / 确认 / 更新 ≥ 180 天，90 天内没被人工恢复过 | 软归档 `unused_180d` |
//! | 已取代 / 已判错 | `status` 为 superseded / rejected 且 ≥ 365 天 | 软归档 `retired_365d` |
//! | 版本过多 | 单条超过 20 个版本 | 删最旧的快照，留第一个和最近 19 个 |
//! | Dreaming 备份过期 | 运行超过 90 天 | 删备份，那次运行不能再回滚 |
//!
//! 归档 / 恢复都写 `memory_version`（op = archive / unarchive），向量和全文索引保留；人工记录、原生记忆不自动归档。
//! 开关是 `settings.memory.auto_hygiene`（Dreaming 计划配置和设置「记忆」两个入口），阈值是常量。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use super::usage::{self, UsageMap};
use super::vault;
use crate::retrieval::journal;

pub const UNUSED_DAYS: i64 = 180;
pub const RETIRED_DAYS: i64 = 365;
pub const MAX_VERSIONS: i64 = 20;
pub const BACKUP_DAYS: i64 = 90;
/// 人工恢复后这么多天内不再自动归档
pub const RESTORE_GRACE_DAYS: i64 = 90;
const DAY: i64 = 86_400_000;
/// 每天几点以后才跑（本地时间）
const RUN_AFTER_HOUR: u32 = 4;

static RUNNING: AtomicBool = AtomicBool::new(false);

/// 归档一条（自动清理、深度整合、人工）
pub fn archive(conn: &Connection, id: &str, reason: &str, actor: &str) -> Result<MemoryItem, String> {
    let mut m = store::get(conn, id)?.ok_or_else(|| format!("没有这条记忆：{id}"))?;
    if m.archived_at.is_some() {
        return Ok(m);
    }
    m.archived_at = Some(journal::now_ms());
    m.archive_reason = Some(reason.to_string());
    let note = super::recall::archive_reason_label(reason).to_string();
    store::save(conn, m, "archive", actor, Some(&note))
}

/// 恢复（取消归档）
pub fn unarchive(conn: &Connection, id: &str, actor: &str) -> Result<MemoryItem, String> {
    let mut m = store::get(conn, id)?.ok_or_else(|| format!("没有这条记忆：{id}"))?;
    if m.archived_at.is_none() {
        return Ok(m);
    }
    m.archived_at = None;
    m.archive_reason = None;
    m.cold_strikes = 0;
    store::save(conn, m, "unarchive", actor, None)
}

/// `MEMORY.md`、Wiki 里引用到的记忆 ID（被引用的不自动归档）
pub fn cited_ids(conn: &Connection) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut scan = |content: &str| {
        for (i, _) in content.match_indices("m_") {
            if i > 0 && content[..i].chars().last().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let id: String = content[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if id.len() > 4 {
                out.insert(id);
            }
        }
    };
    if let Some(c) = vault::read("MEMORY.md") {
        scan(&c);
    }
    let rels: Vec<String> = conn
        .prepare("SELECT space_id FROM memory_space")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().map(|sp| format!("spaces/{sp}/MEMORY.md")).collect()))
        .unwrap_or_default();
    for rel in rels {
        if let Some(c) = vault::read(&rel) {
            scan(&c);
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT sources_json, file_path FROM wiki_page") {
        let rows: Vec<(Option<String>, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default();
        for (sources, rel) in rows {
            if let Some(s) = sources {
                scan(&s);
            }
            if let Some(c) = vault::read(&rel) {
                scan(&c);
            }
        }
    }
    out
}

/// 最近一次被人工恢复的时间
fn last_unarchived(conn: &Connection, id: &str) -> Option<i64> {
    conn.query_row("SELECT MAX(created_at) FROM memory_version WHERE memory_id = ?1 AND op = 'unarchive'", [id], |r| r.get::<_, Option<i64>>(0)).ok().flatten()
}

/// 这条记忆最近一次「被用到」：取用、采用、确认、内容更新里最晚的。
/// `edited` 是最近一次有意义的版本时间（不含负面标注、判错、归档 / 恢复）；
/// 不能直接用 `updated_at`：一次「不准 / 过时」的标注也会刷新它，把 180 天未使用的倒计时清零
pub fn last_touched(m: &MemoryItem, u: Option<&usage::Usage>, edited: Option<i64>) -> i64 {
    [u.and_then(|u| u.last_touched()), m.last_confirmed_at, Some(edited.unwrap_or(m.updated_at)), Some(m.created_at)].into_iter().flatten().max().unwrap_or(0)
}

/// 每条记忆最近一次有意义的版本时间（见 [`last_touched`]）
fn last_edited(conn: &Connection) -> std::collections::HashMap<String, i64> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT memory_id, MAX(created_at) FROM memory_version
         WHERE op NOT IN ('archive', 'unarchive', 'fact_mismatch', 'rollback', 'verify') AND NOT (op = 'annotate' AND COALESCE(note, '') NOT LIKE 'accurate%')
         GROUP BY memory_id",
    ) else {
        return Default::default();
    };
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map(|r| r.flatten().collect()).unwrap_or_default()
}

/// 久未使用规则：能不能自动归档（不看时间）
pub fn unused_candidate(m: &MemoryItem, cited: &HashSet<String>) -> bool {
    m.owner == "mnemo"
        && m.status == "active"
        && m.archived_at.is_none()
        && !matches!(m.kind.as_str(), "user" | "feedback")
        && m.trust < 0.85
        && !store::is_protected(m)
        && !cited.contains(&m.memory_id)
}

#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub archived_unused: usize,
    pub archived_retired: usize,
    /// 遗忘曲线（08 第八节）开着时的日检结果；关着时为空，走 05 的「180 天没用」规则
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forgetting: Option<super::forget::Daily>,
    pub versions_pruned: usize,
    pub backups_purged: usize,
    #[serde(default)]
    pub anchor_flagged: usize,
    pub at: i64,
    pub trigger: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 跑一次清理（`now` 方便测试）
pub fn run_at(conn: &Connection, now: i64, trigger: &str) -> Result<Report, String> {
    run_with(conn, now, trigger, &crate::settings::load().memory.forgetting)
}

/// 遗忘曲线开着：判冷归档、时效退役、冷归档恢复、每空间上限交给 `forget::daily`；关着：05 的「180 天没用」规则
pub fn run_with(conn: &Connection, now: i64, trigger: &str, forgetting: &crate::settings::ForgettingSettings) -> Result<Report, String> {
    let mut rep = Report { at: now, trigger: trigger.into(), ..Default::default() };
    let _ = usage::refresh(conn);
    let use_map = UsageMap::load(conn);
    let cited = cited_ids(conn);
    let edited = last_edited(conn);
    let rows: Vec<MemoryItem> = {
        let mut stmt = conn.prepare(&format!("SELECT {} FROM memory_item WHERE archived_at IS NULL AND owner = 'mnemo'", store::COLS)).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], store::from_row).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for m in rows {
        let recently_restored = last_unarchived(conn, &m.memory_id).is_some_and(|t| now - t < RESTORE_GRACE_DAYS * DAY);
        if recently_restored {
            continue;
        }
        if matches!(m.status.as_str(), "superseded" | "rejected") {
            let since = m.valid_to.unwrap_or(m.updated_at);
            if now - since >= RETIRED_DAYS * DAY {
                archive(conn, &m.memory_id, "retired_365d", "hygiene")?;
                rep.archived_retired += 1;
            }
            continue;
        }
        if !forgetting.enabled && unused_candidate(&m, &cited) && now - last_touched(&m, use_map.get(&m.memory_id), edited.get(&m.memory_id).copied()) >= UNUSED_DAYS * DAY {
            archive(conn, &m.memory_id, "unused_180d", "hygiene")?;
            rep.archived_unused += 1;
        }
    }
    if forgetting.enabled {
        rep.forgetting = Some(super::forget::daily(conn, now, forgetting, &cited)?);
    }
    rep.versions_pruned = prune_versions(conn)?;
    rep.backups_purged = purge_dream_backups(conn, now)?;
    if let Ok(sum) = super::anchor::run(conn, None, "hygiene") {
        rep.anchor_flagged = sum.flagged.len();
    }
    usage::meta_set(conn, "hygiene_last", &serde_json::to_string(&rep).unwrap_or_default());
    Ok(rep)
}

/// 单条记忆版本超过 20 个：删最旧的，留第一个（create）和最近 19 个。
/// 标注、佐证版本是使用统计（`usage::rebuild`）的来源，不删，只清掉旧的快照正文
pub fn prune_versions(conn: &Connection) -> Result<usize, String> {
    const KEEP_OPS: &str = "('annotate', 'corroborate')";
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT memory_id FROM memory_version GROUP BY memory_id HAVING COUNT(*) > ?1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([MAX_VERSIONS], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let mut n = 0;
    for id in ids {
        let old = "memory_id = ?1
                   AND rowid != (SELECT rowid FROM memory_version WHERE memory_id = ?1 ORDER BY created_at, rowid LIMIT 1)
                   AND rowid NOT IN (SELECT rowid FROM memory_version WHERE memory_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)";
        n += conn
            .execute(&format!("DELETE FROM memory_version WHERE {old} AND op NOT IN {KEEP_OPS}"), params![id, MAX_VERSIONS - 1])
            .map_err(|e| e.to_string())?;
        conn
            .execute(&format!("UPDATE memory_version SET snapshot_json = NULL WHERE {old} AND op IN {KEEP_OPS} AND snapshot_json IS NOT NULL"), params![id, MAX_VERSIONS - 1])
            .map_err(|e| e.to_string())?;
    }
    Ok(n)
}

/// 删超过 90 天的 Dreaming 备份；那次运行标记 backup_purged_at（之后不能回滚）
pub fn purge_dream_backups(conn: &Connection, now: i64) -> Result<usize, String> {
    let cutoff = now - BACKUP_DAYS * DAY;
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT dream_id FROM dream_run WHERE backup_purged_at IS NULL AND COALESCE(ended_at, started_at) < ?1
                   AND (EXISTS (SELECT 1 FROM dream_memory_backup b WHERE b.dream_id = dream_run.dream_id)
                        OR EXISTS (SELECT 1 FROM dream_file_backup f WHERE f.dream_id = dream_run.dream_id))",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([cutoff], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    for id in &ids {
        // 三条一起成功或一起不做：中途失败不能留下「备份删了、却还显示能回滚」
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM dream_memory_backup WHERE dream_id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM dream_file_backup WHERE dream_id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.execute("UPDATE dream_run SET backup_purged_at = ?2 WHERE dream_id = ?1", params![id, now]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(ids.len())
}

/// 上次清理的结果
pub fn last(conn: &Connection) -> Option<Value> {
    usage::meta_get(conn, "hygiene_last").and_then(|s| serde_json::from_str(&s).ok())
}

/// 今天成功跑过没有（失败的不算，下次到点再试）
fn ran_today(conn: &Connection) -> bool {
    last(conn).filter(|v| v["error"].is_null()).and_then(|v| v["at"].as_i64()).is_some_and(|t| store::date_of_ms(t) == store::today())
}

/// 今天该不该跑：开关开着、今天没跑过，并且（今天的 Dreaming 已经跑完，或本地 4 点以后且键鼠空闲够久）
pub fn due(conn: &Connection) -> bool {
    use chrono::Timelike;
    let s = crate::settings::load().memory;
    if !s.auto_hygiene || ran_today(conn) {
        return false;
    }
    let dreamed_today = conn
        .query_row("SELECT MAX(ended_at) FROM dream_run WHERE status = 'completed'", [], |r| r.get::<_, Option<i64>>(0))
        .ok()
        .flatten()
        .is_some_and(|t| store::date_of_ms(t) == store::today());
    if dreamed_today {
        return true;
    }
    let now = chrono::Local::now();
    if now.hour() < RUN_AFTER_HOUR {
        return false;
    }
    super::dream::hid_idle_secs().is_none_or(|i| i >= s.dream.idle_minutes as u64 * 60)
}

/// 后台：到点就跑（Dreaming 调度循环和每次 Dreaming 结束时都会来问一次）
pub fn maybe_run(trigger: &str) {
    let Ok(conn) = store::open() else { return };
    if !due(&conn) {
        return;
    }
    let _ = run_now(&conn, trigger);
}

/// 立即清理（界面「立即清理」、后台到点）
pub fn run_now(conn: &Connection, trigger: &str) -> Result<Report, String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("自动清理正在进行".into());
    }
    // run_at 万一 panic 也要复位，否则之后一直报「正在进行」
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let _reset = Reset;
    let r = run_at(conn, journal::now_ms(), trigger);
    match &r {
        Ok(rep) => log::info!("自动清理：归档 {} + {} 条，删旧版本 {} 个，删过期备份 {} 次", rep.archived_unused, rep.archived_retired, rep.versions_pruned, rep.backups_purged),
        Err(e) => {
            log::warn!("自动清理失败：{e}");
            let rep = Report { at: journal::now_ms(), trigger: trigger.into(), error: Some(e.clone()), ..Default::default() };
            usage::meta_set(conn, "hygiene_last", &serde_json::to_string(&rep).unwrap_or_default());
        }
    }
    r
}

/// 界面：开关、上次结果、库存
pub fn status(conn: &Connection) -> Value {
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    json!({
        "enabled": crate::settings::load().memory.auto_hygiene,
        "last": last(conn),
        "archived": count("SELECT COUNT(*) FROM memory_item WHERE archived_at IS NOT NULL"),
        "running": RUNNING.load(Ordering::SeqCst),
        "rules": { "unusedDays": UNUSED_DAYS, "retiredDays": RETIRED_DAYS, "maxVersions": MAX_VERSIONS, "backupDays": BACKUP_DAYS },
        "forgetting": crate::settings::load().memory.forgetting.enabled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::{test_conn, MemoryItem};

    /// 05 的规则（遗忘曲线关着）
    fn run_at(conn: &Connection, now: i64, trigger: &str) -> Result<Report, String> {
        run_with(conn, now, trigger, &crate::settings::ForgettingSettings { enabled: false, ..Default::default() })
    }

    fn add(conn: &Connection, title: &str, owner: &str, kind: &str, trust: f64) -> MemoryItem {
        store::insert(
            conn,
            MemoryItem { owner: owner.into(), writer: if owner == "human" { "human".into() } else { "model:x".into() }, kind: kind.into(), title: title.into(), description: format!("{title} 描述"), trust, ..Default::default() },
            "t",
        )
        .unwrap()
    }

    #[test]
    fn archives_by_rules_and_spares_protected() {
        let conn = test_conn();
        let old = add(&conn, "很久没用的结论", "mnemo", "project", 0.6);
        let human = add(&conn, "人工记的", "human", "project", 1.0);
        let pref = add(&conn, "偏好", "mnemo", "feedback", 0.6);
        let trusted = add(&conn, "可靠的", "mnemo", "project", 0.9);
        let retired = add(&conn, "被取代的", "mnemo", "project", 0.6);
        let newer = add(&conn, "取代者", "mnemo", "project", 0.6);
        store::supersede(&conn, &retired.memory_id, &newer.memory_id, "t").unwrap();
        // 一年零几天以后
        let later = journal::now_ms() + 400 * DAY;
        // 取代者 200 天前被取用过（模拟：最近确认在 later - 100 天）
        conn.execute("UPDATE memory_item SET last_confirmed_at = ?2 WHERE memory_id = ?1", params![newer.memory_id, later - 100 * DAY]).unwrap();
        let rep = run_at(&conn, later, "test").unwrap();
        let get = |id: &str| store::get(&conn, id).unwrap().unwrap();
        assert_eq!(get(&old.memory_id).archive_reason.as_deref(), Some("unused_180d"));
        assert_eq!(get(&retired.memory_id).archive_reason.as_deref(), Some("retired_365d"));
        for id in [&human.memory_id, &pref.memory_id, &trusted.memory_id, &newer.memory_id] {
            assert!(get(id).archived_at.is_none(), "{id} 不该归档");
        }
        assert_eq!((rep.archived_unused, rep.archived_retired), (1, 1));
        // 默认列表、检索都不再返回归档的；按 ID 能取到
        let (rows, _) = store::list(&conn, &store::ListFilter::default()).unwrap();
        assert!(rows.iter().all(|m| m.memory_id != old.memory_id));
        let (arch, _) = store::list(&conn, &store::ListFilter { archived: Some("only".into()), ..Default::default() }).unwrap();
        assert_eq!(arch.len(), 2);
        // 人工恢复后 90 天内不再自动归档
        unarchive(&conn, &old.memory_id, "human").unwrap();
        run_at(&conn, journal::now_ms() + 10 * DAY, "test").unwrap();
        assert!(get(&old.memory_id).archived_at.is_none());
    }

    #[test]
    fn prunes_versions_keeping_first_and_latest() {
        let conn = test_conn();
        let m = add(&conn, "改了很多次", "mnemo", "project", 0.6);
        for i in 0..30 {
            let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
            x.body = format!("第 {i} 版");
            store::save(&conn, x, "update", "t", None).unwrap();
        }
        assert_eq!(prune_versions(&conn).unwrap(), 31 - 20);
        let v = store::versions(&conn, &m.memory_id).unwrap();
        assert_eq!(v.len(), 20);
        assert_eq!(v.last().unwrap()["op"], "create", "第一个版本留着");
    }

    #[test]
    fn pruning_keeps_usage_versions() {
        let conn = test_conn();
        let m = add(&conn, "常被标注", "mnemo", "project", 0.6);
        for i in 0..25 {
            if i % 2 == 0 {
                store::annotate(&conn, &m.memory_id, "accurate", "agent:x", false, None).unwrap();
            } else {
                let mut x = store::get(&conn, &m.memory_id).unwrap().unwrap();
                x.body = format!("第 {i} 版");
                store::save(&conn, x, "update", "t", None).unwrap();
            }
        }
        usage::rebuild(&conn).unwrap();
        let before = usage::UsageMap::load(&conn).get(&m.memory_id).map(|u| u.adopted_count);
        prune_versions(&conn).unwrap();
        let annotates: i64 = conn.query_row("SELECT COUNT(*) FROM memory_version WHERE memory_id = ?1 AND op = 'annotate'", [&m.memory_id], |r| r.get(0)).unwrap();
        assert_eq!(annotates, 13, "标注版本一条不删");
        usage::rebuild(&conn).unwrap();
        assert_eq!(usage::UsageMap::load(&conn).get(&m.memory_id).map(|u| u.adopted_count), before);
        assert_eq!(before, Some(13));
    }

    #[test]
    fn negative_annotation_does_not_reset_unused_clock() {
        let conn = test_conn();
        let m = add(&conn, "没人用的结论", "mnemo", "project", 0.6);
        let later = journal::now_ms() + 200 * DAY;
        store::annotate(&conn, &m.memory_id, "outdated", "agent:x", false, Some("好像过时了")).unwrap();
        conn.execute("UPDATE memory_item SET updated_at = ?2 WHERE memory_id = ?1", params![m.memory_id, later - 10 * DAY]).unwrap();
        conn.execute("UPDATE memory_version SET created_at = ?2 WHERE memory_id = ?1 AND op = 'annotate'", params![m.memory_id, later - 10 * DAY]).unwrap();
        run_at(&conn, later, "test").unwrap();
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().archive_reason.as_deref(), Some("unused_180d"));
    }

    #[test]
    fn verify_and_rollback_do_not_reset_unused_clock() {
        let conn = test_conn();
        let m = add(&conn, "反复核验却没人用的结论", "mnemo", "project", 0.6);
        let later = journal::now_ms() + 200 * DAY;
        for op in ["verify", "rollback"] {
            conn.execute(
                "INSERT INTO memory_version (version_id, memory_id, op, actor, snapshot_json, note, created_at) VALUES (?1, ?2, ?3, 'dream:dr_x', '{}', NULL, ?4)",
                params![format!("v_{op}"), m.memory_id, op, later - 10 * DAY],
            )
            .unwrap();
        }
        conn.execute("UPDATE memory_item SET updated_at = ?2 WHERE memory_id = ?1", params![m.memory_id, later - 10 * DAY]).unwrap();
        run_at(&conn, later, "test").unwrap();
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().archive_reason.as_deref(), Some("unused_180d"));
    }

    #[test]
    fn forgetting_on_replaces_the_180_day_rule() {
        let conn = test_conn();
        let m = add(&conn, "两百天没用的结论", "mnemo", "project", 0.6);
        let on = crate::settings::ForgettingSettings::default();
        // 200 天：05 规则会归档；遗忘曲线下普通条目约 220 天才判冷
        let later = journal::now_ms() + 200 * DAY;
        let rep = run_with(&conn, later, "test", &on).unwrap();
        assert_eq!(rep.archived_unused, 0);
        assert!(rep.forgetting.is_some());
        assert!(store::get(&conn, &m.memory_id).unwrap().unwrap().archived_at.is_none());
        // 300 天、连续两次日检：归档为 cold
        run_with(&conn, journal::now_ms() + 300 * DAY, "test", &on).unwrap();
        let rep = run_with(&conn, journal::now_ms() + 301 * DAY, "test", &on).unwrap();
        assert_eq!(rep.forgetting.unwrap().archived_cold, 1);
        assert_eq!(store::get(&conn, &m.memory_id).unwrap().unwrap().archive_reason.as_deref(), Some("cold"));
    }

    #[test]
    fn failed_run_is_retried_the_same_day() {
        let conn = test_conn();
        let failed = Report { at: journal::now_ms(), trigger: "scheduled".into(), error: Some("database is locked".into()), ..Default::default() };
        usage::meta_set(&conn, "hygiene_last", &serde_json::to_string(&failed).unwrap());
        assert!(!ran_today(&conn));
        let ok = Report { at: journal::now_ms(), trigger: "scheduled".into(), ..Default::default() };
        usage::meta_set(&conn, "hygiene_last", &serde_json::to_string(&ok).unwrap());
        assert!(ran_today(&conn));
    }

    #[test]
    fn purges_old_dream_backups() {
        let conn = test_conn();
        conn.execute("INSERT INTO dream_run (dream_id, trigger_kind, status, phase, started_at, ended_at) VALUES ('dr_old', 'manual', 'completed', 'done', 0, 1)", []).unwrap();
        conn.execute("INSERT INTO dream_memory_backup (dream_id, memory_id, existed, prev_json) VALUES ('dr_old', 'm_x', 1, '{}')", []).unwrap();
        assert_eq!(purge_dream_backups(&conn, journal::now_ms()).unwrap(), 1);
        let purged: Option<i64> = conn.query_row("SELECT backup_purged_at FROM dream_run WHERE dream_id = 'dr_old'", [], |r| r.get(0)).unwrap();
        assert!(purged.is_some());
        assert_eq!(purge_dream_backups(&conn, journal::now_ms()).unwrap(), 0);
    }
}
