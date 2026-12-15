//! 遗忘曲线（08 第八节）：ACT-R 基础激活（优化式）+ 空闲项 + 重要度。只在使用时加强，衰减只管「有没有用」，
//! 「对不对」交给核验和观察。不用模型。
//!
//! ```text
//! A = ln(n / (1 − d)) − d · ln(L) − P + I
//! n = 1 + 取用 + 2 × 采用 + 独立佐证 + min(2, w × 不同问法的召回数)      （观察再加上依据的使用）
//! L = 存在天数（最少 1）；人工编辑、恢复过的从那天重新算
//! P = 用过、但距上次真实使用超过 90 天时 min(ln n, ln(空闲天数 / 90))，否则 0（召回不算使用）
//! I = salience high +1.0 / low −0.5；可靠度 ≥ 0.85 +0.5；已被新鲜的有效观察覆盖的依据 −0.5；观察本身 +0.5
//! ```
//!
//! | 档 | 条件 | 表现 |
//! | --- | --- | --- |
//! | 活跃 | A ≥ 门槛 + 1 | 正常 |
//! | 渐冷 | 门槛 ≤ A < 门槛 + 1 | 排序里新近度下降、不进 `MEMORY.md` 候选、观察整合优先轮转 |
//! | 冷 | A < 门槛，连续 2 次日检、存在 ≥ 最短保留天数、60 天内没被用过 | 软归档 `cold` |
//!
//! - 自动恢复：自动归档的（`cold` / `unused_180d`）被按 ID 取用、被采用、被独立佐证就恢复；日检时激活回到门槛 + 0.5 以上的也恢复（迟滞）；
//! - 时效退役：过了 `valid_until` 的软归档 `expired`，保底条目只提示；
//! - 保护：05 的保底条目、人工 / 原生记忆、user / feedback、可靠度 ≥ 0.85、被 Wiki 或 `MEMORY.md` 引用的、有效观察本身，都不自动归档；
//! - 每空间上限（可选）：超过 N 条按激活从低到高归档，保护条目除外。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::{json, Value};

use super::store::{self, MemoryItem};
use super::usage::{Usage, UsageMap};
use crate::retrieval::journal;
use crate::settings::ForgettingSettings;

const DAY: i64 = 86_400_000;
/// 用过的条目空闲超过这么多天开始罚
pub const IDLE_GRACE_DAYS: f64 = 90.0;
/// 这么多天内被用过的不归档
pub const RECENT_USE_DAYS: i64 = 60;
/// 连续几次日检判冷才归档
pub const STRIKES_TO_ARCHIVE: i64 = 2;
/// 渐冷档的宽度
const COOLING_BAND: f64 = 1.0;
/// 恢复门槛比归档门槛高多少（迟滞，避免来回抖动）
pub const RESTORE_MARGIN: f64 = 0.5;
/// 自动归档的原因：被用到时可以自动恢复（人工归档、到期、退休、被取代的不恢复）
pub const AUTO_REASONS: [&str; 2] = ["cold", "unused_180d"];
/// 预演名单最多列多少条
const PREVIEW_LIST: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Active,
    Cooling,
    Cold,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Active => "活跃",
            Tier::Cooling => "渐冷",
            Tier::Cold => "冷",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activation {
    pub a: f64,
    pub n: f64,
    pub age_days: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_days: Option<f64>,
    pub p: f64,
    pub i: f64,
    pub tier: Tier,
}

impl Activation {
    pub fn to_json(&self) -> Value {
        let r = |x: f64| (x * 100.0).round() / 100.0;
        json!({
            "a": r(self.a), "n": r(self.n), "ageDays": self.age_days.round(), "idleDays": self.idle_days.map(f64::round),
            "p": r(self.p), "i": r(self.i), "tier": self.tier, "tierLabel": self.tier.label(),
        })
    }
}

/// 计算激活要的上下文（一次查完）
pub struct Ctx {
    pub usage: UsageMap,
    /// 人工编辑 / 恢复的最近时间（L 从那天重新算）
    reset_at: HashMap<String, i64>,
    /// 有效观察 → 依据（立场不是 history）
    evidence: HashMap<String, Vec<String>>,
    /// 被新鲜（没有待并入新事实）的有效观察覆盖的依据
    covered: HashSet<String>,
}

impl Ctx {
    pub fn load(conn: &Connection) -> Self {
        Self::with_usage(conn, UsageMap::load(conn), true)
    }

    /// 已经查好的使用信号直接用；`full` 为 false 时只带使用信号（不算激活的调用方省掉其余查询）
    pub fn with_usage(conn: &Connection, usage: UsageMap, full: bool) -> Self {
        if !full {
            return Ctx { usage, reset_at: HashMap::new(), evidence: HashMap::new(), covered: HashSet::new() };
        }
        let reset_at: HashMap<String, i64> = conn
            .prepare("SELECT memory_id, MAX(created_at) FROM memory_version WHERE actor = 'human' AND op IN ('edit', 'restore', 'unarchive') GROUP BY memory_id")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        let obs: Vec<String> = conn
            .prepare("SELECT memory_id FROM memory_item WHERE layer = 'observation' AND status = 'active' AND archived_at IS NULL")
            .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        let mut evidence = HashMap::new();
        let mut covered = HashSet::new();
        for o in obs {
            let ev: Vec<String> = super::observe::evidence(conn, &o).into_iter().filter(|e| e.stance != "history").map(|e| e.memory_id).collect();
            if super::observe::pending_count(conn, &o) == 0 {
                covered.extend(ev.iter().cloned());
            }
            evidence.insert(o, ev);
        }
        Ctx { usage, reset_at, evidence, covered }
    }
}

/// 一条记忆的使用量（不含基数 1）
fn uses(u: Option<&Usage>, recall_weight: f64) -> f64 {
    u.map(|u| u.used_count as f64 + 2.0 * u.adopted_count as f64 + u.corroborated_count as f64 + (recall_weight * u.distinct_queries as f64).min(2.0)).unwrap_or(0.0)
}

fn tier_of(a: f64, cfg: &ForgettingSettings) -> Tier {
    if a >= cfg.archive_threshold + COOLING_BAND {
        Tier::Active
    } else if a >= cfg.archive_threshold {
        Tier::Cooling
    } else {
        Tier::Cold
    }
}

pub fn activation(m: &MemoryItem, cx: &Ctx, now: i64, cfg: &ForgettingSettings) -> Activation {
    let d = cfg.decay.clamp(0.1, 0.9);
    let id = m.memory_id.as_str();
    let own = cx.usage.get(id);
    let observation = m.layer == "observation";
    let mut n = 1.0 + uses(own, cfg.recall_weight);
    let mut last_use = own.and_then(Usage::last_touched);
    if observation {
        for e in cx.evidence.get(id).into_iter().flatten() {
            let u = cx.usage.get(e);
            n += uses(u, cfg.recall_weight);
            last_use = last_use.max(u.and_then(Usage::last_touched));
        }
    }
    let start = m.created_at.max(cx.reset_at.get(id).copied().unwrap_or(0));
    let age_days = ((now - start) as f64 / DAY as f64).max(1.0);
    let idle_days = last_use.map(|t| ((now - t) as f64 / DAY as f64).max(0.0));
    let p = match idle_days {
        Some(idle) if idle > IDLE_GRACE_DAYS => n.ln().min((idle / IDLE_GRACE_DAYS).ln()),
        _ => 0.0,
    };
    let mut i = match m.salience.as_str() {
        "high" => 1.0,
        "low" => -0.5,
        _ => 0.0,
    };
    if m.trust >= 0.85 {
        i += 0.5;
    }
    if observation {
        i += 0.5;
    } else if cx.covered.contains(id) {
        i -= 0.5;
    }
    let a = (n / (1.0 - d)).ln() - d * age_days.ln() - p + i;
    Activation { a, n, age_days, idle_days, p, i, tier: tier_of(a, cfg) }
}

/// 检索的新近度因子：0.5 + 0.5 × σ(2(A + 1))（常用的旧条目不再因为年纪掉分）
pub fn recency(a: f64) -> f64 {
    0.5 + 0.5 / (1.0 + (-2.0 * (a + 1.0)).exp())
}

/// 能不能自动归档（不看激活）：05 的规则 + 有效观察不归档
pub fn archivable(m: &MemoryItem, cited: &HashSet<String>) -> bool {
    super::hygiene::unused_candidate(m, cited) && m.layer != "observation"
}

fn used_recently(cx: &Ctx, m: &MemoryItem, now: i64) -> bool {
    cx.usage.get(&m.memory_id).and_then(Usage::last_touched).is_some_and(|t| now - t < RECENT_USE_DAYS * DAY)
}

/// 日检要做的事（预演和真跑共用）
#[derive(Default)]
struct Plan {
    active: usize,
    cooling: usize,
    cold: usize,
    /// (ID, 新的连续判冷次数)：只记变了的
    strikes: Vec<(String, i64)>,
    archive: Vec<(MemoryItem, f64)>,
    expire: Vec<MemoryItem>,
    /// 到期了但是保底条目：只提示
    expired_kept: Vec<MemoryItem>,
    restore: Vec<(MemoryItem, f64)>,
    cap: Vec<(MemoryItem, f64)>,
}

fn load_items(conn: &Connection, cond: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<MemoryItem>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {} FROM memory_item WHERE {cond}", store::COLS)).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(args, store::from_row).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// `preview`：预演不看「连续两次日检」（按新参数最终会归档的），也不改任何东西
fn plan(conn: &Connection, now: i64, cfg: &ForgettingSettings, cited: &HashSet<String>, preview: bool) -> Result<Plan, String> {
    let cx = Ctx::load(conn);
    let today = store::date_of_ms(now);
    let thr = cfg.archive_threshold;
    let mut out = Plan::default();
    // 1. 时效退役
    for m in load_items(conn, "status = 'active' AND archived_at IS NULL AND valid_until IS NOT NULL AND valid_until < ?1", &[&today])? {
        if store::is_protected(&m) || m.owner == "agent_native" || m.layer == "observation" {
            out.expired_kept.push(m);
        } else {
            out.expire.push(m);
        }
    }
    let expiring: HashSet<String> = out.expire.iter().map(|m| m.memory_id.clone()).collect();
    // 90 天内被恢复过的（人工或自动）不再自动归档，避免来回抖动（和 05 一样）
    let grace = super::hygiene::RESTORE_GRACE_DAYS * DAY;
    let restored: HashMap<String, i64> = conn
        .prepare("SELECT memory_id, MAX(created_at) FROM memory_version WHERE op = 'unarchive' GROUP BY memory_id")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map(|rows| rows.flatten().collect()))
        .unwrap_or_default();
    let in_grace = |id: &str| restored.get(id).is_some_and(|t| now - t < grace);
    // 2. 激活、分档、判冷
    let mut keep: Vec<(MemoryItem, f64)> = Vec::new();
    for m in load_items(conn, "status = 'active' AND archived_at IS NULL", &[])? {
        if expiring.contains(&m.memory_id) {
            continue;
        }
        let act = activation(&m, &cx, now, cfg);
        match act.tier {
            Tier::Active => out.active += 1,
            Tier::Cooling => out.cooling += 1,
            Tier::Cold => out.cold += 1,
        }
        let strikes = if act.a < thr { m.cold_strikes + 1 } else { 0 };
        if strikes != m.cold_strikes {
            out.strikes.push((m.memory_id.clone(), strikes));
        }
        let due = if preview { act.a < thr } else { strikes >= STRIKES_TO_ARCHIVE };
        if due && archivable(&m, cited) && now - m.created_at >= cfg.min_age_days as i64 * DAY && !used_recently(&cx, &m, now) && !in_grace(&m.memory_id) {
            out.archive.push((m, act.a));
        } else {
            keep.push((m, act.a));
        }
    }
    // 3. 冷归档的激活回到恢复门槛以上：恢复
    for m in load_items(conn, "status = 'active' AND archived_at IS NOT NULL AND archive_reason = 'cold'", &[])? {
        let act = activation(&m, &cx, now, cfg);
        if act.a >= thr + RESTORE_MARGIN {
            out.restore.push((m, act.a));
        }
    }
    // 4. 每空间上限：留下的条目超过 N 条，按激活从低到高归档（只动能自动归档的）
    if cfg.space_cap_enabled {
        let mut by_space: HashMap<String, Vec<(MemoryItem, f64)>> = HashMap::new();
        for (m, a) in keep {
            by_space.entry(m.space_id.clone().unwrap_or_else(|| "global".into())).or_default().push((m, a));
        }
        for (_, mut list) in by_space {
            let mut over = list.len().saturating_sub(cfg.space_cap as usize);
            if over == 0 {
                continue;
            }
            list.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.memory_id.cmp(&b.0.memory_id)));
            for (m, a) in list {
                if over == 0 {
                    break;
                }
                if archivable(&m, cited) && !used_recently(&cx, &m, now) && !in_grace(&m.memory_id) {
                    out.cap.push((m, a));
                    over -= 1;
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Daily {
    pub archived_cold: usize,
    pub archived_expired: usize,
    /// 到期了但是保底条目，只提示
    pub expired_kept: usize,
    pub restored: usize,
    /// 超过每空间上限归档的
    pub capped: usize,
    pub active: usize,
    pub cooling: usize,
    pub cold: usize,
}

fn set_strikes(conn: &Connection, id: &str, n: i64) {
    let _ = conn.execute("UPDATE memory_item SET cold_strikes = ?2 WHERE memory_id = ?1", params![id, n]);
}

/// 日检（自动清理里调用）：时效退役、判冷归档、冷归档恢复、每空间上限
pub fn daily(conn: &Connection, now: i64, cfg: &ForgettingSettings, cited: &HashSet<String>) -> Result<Daily, String> {
    let p = plan(conn, now, cfg, cited, false)?;
    for (id, n) in &p.strikes {
        set_strikes(conn, id, *n);
    }
    let mut rep = Daily { active: p.active, cooling: p.cooling, cold: p.cold, expired_kept: p.expired_kept.len(), ..Default::default() };
    for m in p.expire {
        let mut m = m;
        let until = m.valid_until.clone().unwrap_or_default();
        m.archived_at = Some(now);
        m.archive_reason = Some("expired".into());
        store::save(conn, m, "expire", "hygiene", Some(&format!("到期日 {until} 已过，自动退役")))?;
        rep.archived_expired += 1;
    }
    for (m, a) in p.archive {
        archive_cold(conn, &m.memory_id, a, None)?;
        rep.archived_cold += 1;
    }
    for (m, a) in p.cap {
        archive_cold(conn, &m.memory_id, a, Some(cfg.space_cap))?;
        rep.capped += 1;
    }
    for (m, a) in p.restore {
        restore(conn, &m.memory_id, "hygiene", &format!("激活回到 {a:.2}，重新变热"))?;
        rep.restored += 1;
    }
    Ok(rep)
}

fn archive_cold(conn: &Connection, id: &str, a: f64, cap: Option<u32>) -> Result<(), String> {
    let Some(mut m) = store::get(conn, id)? else { return Ok(()) };
    if m.archived_at.is_some() {
        return Ok(());
    }
    m.archived_at = Some(journal::now_ms());
    m.archive_reason = Some("cold".into());
    let note = match cap {
        Some(n) => format!("空间超过 {n} 条上限，按激活（{a:.2}）从低到高归档"),
        None => format!("遗忘曲线判冷（激活 {a:.2}，连续 {STRIKES_TO_ARCHIVE} 次日检）"),
    };
    store::save(conn, m, "archive", "hygiene", Some(&note))?;
    Ok(())
}

/// 恢复一条归档（连续判冷次数清零）
fn restore(conn: &Connection, id: &str, actor: &str, note: &str) -> Result<(), String> {
    let Some(mut m) = store::get(conn, id)? else { return Ok(()) };
    if m.archived_at.is_none() {
        return Ok(());
    }
    m.archived_at = None;
    m.archive_reason = None;
    m.cold_strikes = 0;
    store::save(conn, m, "unarchive", actor, Some(note))?;
    Ok(())
}

/// 自动恢复：自动归档的（冷 / 久未使用）被按 ID 取用、被采用、被独立佐证就恢复，原因记「被用到」。
/// 返回恢复了哪些
pub fn restore_on_use(conn: &Connection, ids: &[String], how: &str) -> Vec<String> {
    let mut out = Vec::new();
    for id in ids {
        let Ok(Some(m)) = store::get(conn, id) else { continue };
        let auto = m.archive_reason.as_deref().is_some_and(|r| AUTO_REASONS.contains(&r));
        if m.archived_at.is_some() && auto && m.status == "active" && restore(conn, id, "usage", &format!("被用到（{how}），自动恢复")).is_ok() {
            out.push(id.clone());
        }
    }
    out
}

fn brief(m: &MemoryItem, a: Option<f64>) -> Value {
    json!({ "id": m.memory_id, "title": m.title, "kind": m.kind, "space": m.space_id, "a": a.map(|x| (x * 100.0).round() / 100.0), "validUntil": m.valid_until })
}

/// 预演：按给定参数会归档 / 退役 / 恢复哪些（不改任何东西；不看「连续两次日检」）
pub fn preview(conn: &Connection, now: i64, cfg: &ForgettingSettings) -> Result<Value, String> {
    let cited = super::hygiene::cited_ids(conn);
    let p = plan(conn, now, cfg, &cited, true)?;
    let list = |v: &[(MemoryItem, f64)]| v.iter().take(PREVIEW_LIST).map(|(m, a)| brief(m, Some(*a))).collect::<Vec<_>>();
    Ok(json!({
        "active": p.active, "cooling": p.cooling, "cold": p.cold,
        "archiveCount": p.archive.len(), "archive": list(&p.archive),
        "capCount": p.cap.len(), "cap": list(&p.cap),
        "expireCount": p.expire.len(), "expire": p.expire.iter().take(PREVIEW_LIST).map(|m| brief(m, None)).collect::<Vec<_>>(),
        "expiredKept": p.expired_kept.iter().take(PREVIEW_LIST).map(|m| brief(m, None)).collect::<Vec<_>>(),
        "restoreCount": p.restore.len(), "restore": list(&p.restore),
        "note": format!("预演按「最终会归档」算：真跑时判冷要连续 {STRIKES_TO_ARCHIVE} 次日检才归档"),
    }))
}

/// 界面：参数、三档人数、各类自动归档的库存、上次日检
pub fn status(conn: &Connection) -> Value {
    let cfg = crate::settings::load().memory.forgetting;
    let count = |reason: &str| conn.query_row("SELECT COUNT(*) FROM memory_item WHERE archived_at IS NOT NULL AND archive_reason = ?1", [reason], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let tiers = if cfg.enabled {
        let cx = Ctx::load(conn);
        let now = journal::now_ms();
        let (mut a, mut c, mut k) = (0, 0, 0);
        for m in load_items(conn, "status = 'active' AND archived_at IS NULL", &[]).unwrap_or_default() {
            match activation(&m, &cx, now, &cfg).tier {
                Tier::Active => a += 1,
                Tier::Cooling => c += 1,
                Tier::Cold => k += 1,
            }
        }
        json!({ "active": a, "cooling": c, "cold": k })
    } else {
        Value::Null
    };
    let last = super::hygiene::last(conn).and_then(|v| v.get("forgetting").cloned());
    json!({
        "config": cfg,
        "tiers": tiers,
        "archived": { "cold": count("cold"), "expired": count("expired"), "unused180d": count("unused_180d") },
        "last": last,
        "rules": { "idleGraceDays": IDLE_GRACE_DAYS, "recentUseDays": RECENT_USE_DAYS, "strikes": STRIKES_TO_ARCHIVE, "coolingBand": COOLING_BAND, "restoreMargin": RESTORE_MARGIN },
    })
}

/// 一条记忆的激活（界面、memory_explain 用）
pub fn of(conn: &Connection, m: &MemoryItem) -> Activation {
    let cfg = crate::settings::load().memory.forgetting;
    activation(m, &Ctx::load(conn), journal::now_ms(), &cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::test_conn;

    fn cfg() -> ForgettingSettings {
        ForgettingSettings::default()
    }

    fn item(created: i64, salience: &str) -> MemoryItem {
        MemoryItem { memory_id: "m_x".into(), owner: "mnemo".into(), kind: "project".into(), salience: salience.into(), trust: 0.6, created_at: created, layer: "fact".into(), status: "active".into(), ..Default::default() }
    }

    fn empty() -> Ctx {
        Ctx { usage: UsageMap::default(), reset_at: HashMap::new(), evidence: HashMap::new(), covered: HashSet::new() }
    }

    /// 从没用过的条目多少天变冷（A < −2.0）
    fn cold_after(m: &MemoryItem, cx: &Ctx) -> i64 {
        (1..20_000).find(|d| activation(m, cx, m.created_at + d * DAY, &cfg()).a < -2.0).unwrap()
    }

    #[test]
    fn table_in_plan_holds() {
        let now = 1_800_000_000_000;
        let cx = empty();
        // 普通从没用过约 220 天；低重要度约 80 天；高重要度约 4.4 年
        let normal = cold_after(&item(now, "medium"), &cx);
        assert!((210..=230).contains(&normal), "{normal}");
        let low = cold_after(&item(now, "low"), &cx);
        assert!((75..=85).contains(&low), "{low}");
        let high = cold_after(&item(now, "high"), &cx);
        assert!((1550..=1700).contains(&high), "{high}");
        // 首周取用 2 次，之后再没用：约 260 天
        let mut cx2 = empty();
        cx2.usage.0.insert("m_x".into(), Usage { used_count: 2, last_used_at: Some(now + 6 * DAY), ..Default::default() });
        let twice = cold_after(&item(now, "medium"), &cx2);
        assert!((245..=275).contains(&twice), "{twice}");
        // 首周取用 3 次、被 4 种问法召回，之后再没用：约 360 天（不加空闲项要 15 年）
        let mut cx3 = empty();
        cx3.usage.0.insert("m_x".into(), Usage { used_count: 3, distinct_queries: 4, last_used_at: Some(now + 6 * DAY), ..Default::default() });
        let hot_week = cold_after(&item(now, "medium"), &cx3);
        assert!((330..=390).contains(&hot_week), "{hot_week}");
        // 封顶 ln n：用过的再空闲，也不会比从没用过的更早变冷
        assert!(twice >= normal && hot_week >= normal);
        // 一直有人用（空闲不超过 90 天）：十年都不冷
        let m = item(now, "medium");
        let mut cx4 = empty();
        cx4.usage.0.insert("m_x".into(), Usage { used_count: 40, last_used_at: Some(now + 3650 * DAY - 30 * DAY), ..Default::default() });
        assert_eq!(activation(&m, &cx4, now + 3650 * DAY, &cfg()).tier, Tier::Active);
        // 新近度换算单调、有界
        assert!(recency(1.0) > recency(-1.0) && recency(-1.0) > recency(-3.0));
        assert!((recency(-1.0) - 0.75).abs() < 1e-9 && recency(10.0) <= 1.0 && recency(-10.0) >= 0.5);
    }

    fn add(conn: &Connection, title: &str, created_days_ago: i64) -> MemoryItem {
        let m = store::insert(conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "project".into(), title: title.into(), description: format!("{title} 描述"), trust: 0.6, ..Default::default() }, "t").unwrap();
        let at = journal::now_ms() - created_days_ago * DAY;
        conn.execute("UPDATE memory_item SET created_at = ?2, updated_at = ?2 WHERE memory_id = ?1", params![m.memory_id, at]).unwrap();
        store::get(conn, &m.memory_id).unwrap().unwrap()
    }

    #[test]
    fn needs_two_strikes_respects_protection_and_restores_with_hysteresis() {
        let conn = test_conn();
        let old = add(&conn, "很久没用的结论", 400);
        let young = add(&conn, "刚写的", 3);
        let pref = store::insert(&conn, MemoryItem { owner: "mnemo".into(), writer: "agent:t".into(), kind: "feedback".into(), title: "偏好".into(), description: "d".into(), trust: 0.6, ..Default::default() }, "t").unwrap();
        conn.execute("UPDATE memory_item SET created_at = ?2 WHERE memory_id = ?1", params![pref.memory_id, journal::now_ms() - 400 * DAY]).unwrap();
        let now = journal::now_ms();
        let cited = HashSet::new();
        // 第一次日检：判冷一次，还不归档
        let r1 = daily(&conn, now, &cfg(), &cited).unwrap();
        assert_eq!(r1.archived_cold, 0);
        assert_eq!(store::get(&conn, &old.memory_id).unwrap().unwrap().cold_strikes, 1);
        // 第二次：归档；年轻的、偏好不动
        let r2 = daily(&conn, now + DAY, &cfg(), &cited).unwrap();
        assert_eq!(r2.archived_cold, 1, "{r2:?}");
        let got = store::get(&conn, &old.memory_id).unwrap().unwrap();
        assert_eq!(got.archive_reason.as_deref(), Some("cold"));
        assert!(store::get(&conn, &young.memory_id).unwrap().unwrap().archived_at.is_none());
        assert!(store::get(&conn, &pref.memory_id).unwrap().unwrap().archived_at.is_none(), "user / feedback 不自动归档");
        // 门槛调宽（−3.0）：激活在恢复门槛（−2.5）以上，日检自动恢复
        let loose = ForgettingSettings { archive_threshold: -3.0, ..cfg() };
        let r3 = daily(&conn, now + 2 * DAY, &loose, &cited).unwrap();
        assert_eq!(r3.restored, 1);
        let back = store::get(&conn, &old.memory_id).unwrap().unwrap();
        assert!(back.archived_at.is_none() && back.cold_strikes == 0);
    }

    #[test]
    fn use_restores_auto_archived_only_and_human_restore_resets_age() {
        let conn = test_conn();
        let a = add(&conn, "冷掉的", 400);
        let b = add(&conn, "人工归档的", 400);
        super::super::hygiene::archive(&conn, &a.memory_id, "cold", "hygiene").unwrap();
        super::super::hygiene::archive(&conn, &b.memory_id, "manual", "human").unwrap();
        let restored = restore_on_use(&conn, &[a.memory_id.clone(), b.memory_id.clone()], "memory_get");
        assert_eq!(restored, vec![a.memory_id.clone()]);
        assert!(store::get(&conn, &b.memory_id).unwrap().unwrap().archived_at.is_some(), "人工归档的不自动恢复");
        // 人工恢复：存在天数从恢复那天重新算
        let before = of(&conn, &store::get(&conn, &b.memory_id).unwrap().unwrap());
        super::super::hygiene::unarchive(&conn, &b.memory_id, "human").unwrap();
        let after = of(&conn, &store::get(&conn, &b.memory_id).unwrap().unwrap());
        assert!(before.age_days > 300.0 && after.age_days <= 1.0, "{} → {}", before.age_days, after.age_days);
        assert_eq!(after.tier, Tier::Active);
    }

    #[test]
    fn ttl_expires_and_preview_does_not_write() {
        let conn = test_conn();
        let t = add(&conn, "下周五前要交的", 10);
        conn.execute("UPDATE memory_item SET valid_until = '2020-01-01' WHERE memory_id = ?1", [&t.memory_id]).unwrap();
        let human = store::insert(&conn, MemoryItem { owner: "human".into(), writer: "human".into(), kind: "project".into(), title: "人工的临时安排".into(), description: "d".into(), trust: 1.0, valid_until: Some("2020-01-01".into()), ..Default::default() }, "human").unwrap();
        let old = add(&conn, "很久没用的", 400);
        let pv = preview(&conn, journal::now_ms(), &cfg()).unwrap();
        assert_eq!(pv["expireCount"], 1);
        assert_eq!(pv["archiveCount"], 1, "预演不等连续两次日检：{pv}");
        assert_eq!(pv["expiredKept"][0]["id"], human.memory_id.as_str());
        assert!(store::get(&conn, &old.memory_id).unwrap().unwrap().cold_strikes == 0, "预演不改连续判冷次数");
        let rep = daily(&conn, journal::now_ms(), &cfg(), &HashSet::new()).unwrap();
        assert_eq!((rep.archived_expired, rep.expired_kept), (1, 1));
        assert_eq!(store::get(&conn, &t.memory_id).unwrap().unwrap().archive_reason.as_deref(), Some("expired"));
        assert!(store::get(&conn, &human.memory_id).unwrap().unwrap().archived_at.is_none(), "保底条目只提示");
        // 到期退役的不因被用到恢复
        assert!(restore_on_use(&conn, &[t.memory_id.clone()], "memory_get").is_empty());
    }

    #[test]
    fn cold_fallback_get_and_independent_write_restore() {
        use crate::memory::{gate, mcp_tools};
        let conn = test_conn();
        let a = add(&conn, "支付回调要先验签名", 400);
        let b = add(&conn, "发布前冻结主干分支", 400);
        for id in [&a.memory_id, &b.memory_id] {
            super::super::hygiene::archive(&conn, id, "cold", "hygiene").unwrap();
        }
        // 冷层兜底：有效结果不到 3 条，附上冷的，标「已归档」；检索本身不恢复
        let args = json!({ "history": false, "notes": false });
        let v = mcp_tools::search_core(&conn, &["支付回调 验签名".into()], &args, None).unwrap();
        let hit = v["results"].as_array().unwrap().iter().find(|r| r["id"] == a.memory_id.as_str()).cloned().unwrap_or_else(|| panic!("{v}"));
        assert!(hit["cold"].as_str().unwrap().contains("已归档"), "{hit}");
        assert!(store::get(&conn, &a.memory_id).unwrap().unwrap().archived_at.is_some());
        // 按 ID 取用：恢复，结果里带说明
        let g = mcp_tools::get_core(&conn, &[a.memory_id.clone()], &crate::memory::connector::Scope::for_caller(None)).unwrap();
        assert!(g["memories"][0]["restored"].is_string(), "{g}");
        assert!(store::get(&conn, &a.memory_id).unwrap().unwrap().archived_at.is_none());
        // 另一个 Agent 独立写回同一结论：记佐证并恢复，不另写一条
        let again = MemoryItem { owner: "mnemo".into(), writer: "agent:other".into(), kind: "project".into(), title: b.title.clone(), description: b.description.clone(), trust: 0.6, ..Default::default() };
        match gate::insert(&conn, again, "agent:other").unwrap() {
            gate::Gated::Corroborated(m) => assert_eq!(m.memory_id, b.memory_id),
            other => panic!("应记为佐证：{other:?}"),
        }
        assert!(store::get(&conn, &b.memory_id).unwrap().unwrap().archived_at.is_none());
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM memory_version WHERE memory_id = ?1 AND op = 'unarchive' AND actor = 'usage'", [&b.memory_id], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // 同一写入方再写：不算独立佐证，不恢复人工归档的
        super::super::hygiene::archive(&conn, &b.memory_id, "manual", "human").unwrap();
        let same = MemoryItem { owner: "mnemo".into(), writer: "agent:other".into(), kind: "project".into(), title: b.title.clone(), description: b.description.clone(), trust: 0.6, ..Default::default() };
        assert!(matches!(gate::insert(&conn, same, "agent:other").unwrap(), gate::Gated::Inserted(_)));
        assert!(store::get(&conn, &b.memory_id).unwrap().unwrap().archived_at.is_some());
    }

    #[test]
    fn ranking_by_activation_keeps_used_old_items() {
        let conn = test_conn();
        let used = add(&conn, "缓存键的命名规则 甲", 300);
        let unused = add(&conn, "缓存键的命名规则 乙", 300);
        // 「甲」一直有人用
        crate::memory::usage::rebuild(&conn).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO memory_usage (memory_id, recall_count, distinct_queries, used_count, adopted_count, refuted_count, recall_days, last_used_at, corroborated_count, updated_at) VALUES (?1, 8, 4, 6, 2, 0, 5, ?2, 0, ?2)",
            params![used.memory_id, journal::now_ms() - 5 * DAY],
        )
        .unwrap();
        let cx = Ctx::load(&conn);
        let now = journal::now_ms();
        let au = activation(&store::get(&conn, &used.memory_id).unwrap().unwrap(), &cx, now, &cfg());
        let an = activation(&store::get(&conn, &unused.memory_id).unwrap().unwrap(), &cx, now, &cfg());
        assert_eq!(au.tier, Tier::Active, "{au:?}");
        assert_eq!(an.tier, Tier::Cold, "{an:?}");
        assert!(recency(au.a) > 0.9 && recency(an.a) < 0.6, "{} {}", recency(au.a), recency(an.a));
        let out = crate::memory::recall::search(&conn, &crate::memory::recall::RecallRequest { query: "缓存键的命名规则".into(), vectors: Some("none".into()), project: Some("all".into()), ..Default::default() }).unwrap();
        assert_eq!(out.hits[0].item.memory_id, used.memory_id);
    }

    #[test]
    fn space_cap_archives_lowest_activation_first() {
        let conn = test_conn();
        let mut ids = Vec::new();
        for (i, age) in [5i64, 40, 100, 200].iter().enumerate() {
            ids.push(add(&conn, &format!("条目 {i}"), *age).memory_id);
        }
        let capped = ForgettingSettings { space_cap_enabled: true, space_cap: 50, ..cfg() };
        // 上限最少 50：这里直接构造 2 条的上限
        let tight = ForgettingSettings { space_cap: 2, ..capped };
        let rep = daily(&conn, journal::now_ms(), &tight, &HashSet::new()).unwrap();
        assert_eq!(rep.capped, 2, "{rep:?}");
        // 最老（激活最低）的两条被归档
        for id in &ids[2..] {
            assert_eq!(store::get(&conn, id).unwrap().unwrap().archive_reason.as_deref(), Some("cold"));
        }
        for id in &ids[..2] {
            assert!(store::get(&conn, id).unwrap().unwrap().archived_at.is_none());
        }
    }
}
