//! 统一写入口（05 第七节、第六节）：非人工来源新增记忆前——
//!
//! 1. 否决账本：模型 / Dreaming 写的，和被否的结论（人工判错、与事实不符）相似度 ≥ 0.8 → 不写；
//! 2. 去重：同项目、同类型里相似度 ≥ 0.85 → 不新建，算作对旧条目的**佐证**（更新最后确认时间、追加依据、写 `corroborate` 版本，
//!    来自不同 Agent、且不是回声（写入方这次会话看过这条，08 第五节）的佐证可靠度 +0.05，上限 0.85）；0.6～0.85 → 照常新建，并链接到相近的旧条目，交给 Dreaming 判断合并还是取代；
//! 3. 密钥拦截在 `store::insert` / `store::save` 里，所有路径都过。

use rusqlite::Connection;

use super::{echo, recall};
use super::store::{self, MemoryItem};
use crate::retrieval::{journal, text};

/// 视为同一条（佐证）的相似度
pub const DEDUP_SAME: f64 = 0.85;
/// 相近（新建并链接）的相似度
pub const DEDUP_NEAR: f64 = 0.6;
/// 和被否结论相同的相似度
pub const REFUTED_SAME: f64 = 0.8;
const AGENT_CAP: f64 = 0.85;

#[derive(Debug)]
pub enum Gated {
    /// 新建了
    Inserted(MemoryItem),
    /// 没新建：算作对这条旧记忆的佐证
    Corroborated(MemoryItem),
    /// 没写：和这条被否的结论相同
    Refuted(MemoryItem),
}

impl Gated {
    pub fn item(&self) -> &MemoryItem {
        match self {
            Gated::Inserted(m) | Gated::Corroborated(m) | Gated::Refuted(m) => m,
        }
    }
}

fn same_scope(a: &MemoryItem, b: &MemoryItem) -> bool {
    let norm = |p: &Option<String>| p.as_deref().map(|x| x.trim_end_matches('/').to_string());
    a.kind == b.kind && norm(&a.project_dir) == norm(&b.project_dir)
}

/// 文字里的数字（版本号、上限、端口……）
pub(crate) fn numbers(text: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut cur = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty()) {
            cur.push(c);
        } else if !cur.is_empty() {
            out.insert(cur.trim_end_matches('.').to_string());
            cur.clear();
        }
    }
    out
}

/// 相似度够高之外，还要是同一件事才算佐证：标题一方的词包含另一方（不是「订单 xx」对「支付 xx」这种换了主语的），
/// 数字也一样（「上限 50」和「上限 100」是改了结论，交给 Dreaming 判断取代，不算佐证）
pub fn same_conclusion(a: &MemoryItem, b: &MemoryItem) -> bool {
    let ta = text::token_set(&a.title.to_lowercase());
    let tb = text::token_set(&b.title.to_lowercase());
    // 标题全是单字 / 停用词时分词为空，空集是任何集合的子集：这时只认标题完全相同
    let nested = if ta.is_empty() || tb.is_empty() {
        a.title.trim().to_lowercase() == b.title.trim().to_lowercase()
    } else {
        ta.is_subset(&tb) || tb.is_subset(&ta)
    };
    nested && same_facts(a, b)
}

/// 否定词：分词时单字会被丢掉（`token_set` 只留 ≥ 2 字的词），「不 / 未 / 非 / 没 / 无 / 别 / 勿」要单独数；
/// 「非常」「无论」「不仅」「级别」「是否」这类含这些字但不是否定的词，先去掉（「并非」是否定，不去）
pub(crate) fn negations(text: &str) -> usize {
    let mut t = text.to_lowercase();
    for w in [
        "非常", "无论", "不仅", "不过", "不断", "除非", "毫无疑问", "不错", "级别", "是否", "否则", "别人", "区别", "类别", "分别", "特别", "别名", "无关",
    ] {
        t = t.replace(w, " ");
    }
    let zh = t.chars().filter(|c| matches!(c, '不' | '未' | '非' | '没' | '无' | '别' | '勿' | '否')).count();
    let en = t
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '\'')
        .filter(|w| matches!(*w, "not" | "no" | "never" | "without" | "cannot" | "disable" | "disabled") || w.ends_with("n't"))
        .count();
    zh + en
}

/// 数字一样、否定词个数一样（「要设 X」和「不要设 X」是相反的结论）
fn same_facts(a: &MemoryItem, b: &MemoryItem) -> bool {
    let full = |m: &MemoryItem| format!("{} {}", m.title, m.description);
    numbers(&full(a)) == numbers(&full(b)) && negations(&full(a)) == negations(&full(b))
}

/// 被否的结论只挡同一范围的：全局的（没有项目 / 空间）挡所有，项目的只挡同项目、同空间
fn refuted_scope_ok(refuted: &MemoryItem, item: &MemoryItem) -> bool {
    let norm = |p: &Option<String>| p.as_deref().map(|x| x.trim_end_matches('/').to_string());
    let project_ok = refuted.project_dir.is_none() || norm(&refuted.project_dir) == norm(&item.project_dir);
    let space_ok = match (&refuted.space_id, &item.space_id) {
        (Some(a), Some(b)) => a == b,
        (Some(_), None) => item.project_dir.is_some() && project_ok,
        (None, _) => true,
    };
    project_ok && space_ok
}

/// 被否的结论：人工判错（rejected）、Dreaming 核验与事实不符
pub fn is_refuted(m: &MemoryItem) -> bool {
    m.status == "rejected" || m.verify_status == "fact_mismatch"
}

/// 和这条要写的内容相同的被否结论（没有返回 None）。
/// 只在被否的条目里找：混在全部条目里取前几名时，有效记忆排在前面会把被否的挤出去
pub fn refuted_match(conn: &Connection, item: &MemoryItem) -> Result<Option<MemoryItem>, String> {
    // 写入前 space_id 还没解析（store::insert 才解析）：先按项目目录查已有空间补上，只查不建
    // （被否决、最后没写入的条目不该建出空间）；查不到保持 None，走 refuted_scope_ok 的现有分支
    let mut probe_item = item.clone();
    if probe_item.space_id.is_none() {
        probe_item.space_id = item.project_dir.as_deref().and_then(|d| super::space::space_of_existing(conn, d));
    }
    let probe = format!("{} {}", item.title, item.description);
    let Some(m) = text::terms_match(&text::query_tokens(&probe, true, true)) else { return Ok(None) };
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT i.memory_id FROM fts_memory f JOIN memory_item i ON i.rowid = f.rowid WHERE fts_memory MATCH ?1
                   AND (i.status = 'rejected' OR i.verify_status = 'fact_mismatch')
                 ORDER BY bm25(fts_memory, 3.0, 2.0, 1.0), i.memory_id LIMIT 30",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([m], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    let a = text::token_set(&probe);
    let mut best: Option<(MemoryItem, f64)> = None;
    for old in store::get_many(conn, &ids)? {
        let j = text::jaccard(&a, &text::token_set(&format!("{} {}", old.title, old.description)));
        if j >= REFUTED_SAME && is_refuted(&old) && old.kind == item.kind && refuted_scope_ok(&old, &probe_item) && same_facts(&old, item) && best.as_ref().is_none_or(|b| j > b.1) {
            best = Some((old, j));
        }
    }
    Ok(best.map(|(m, _)| m))
}

/// 新增一条记忆，先过否决账本（只对模型 / Dreaming 写的）和去重；人工、原生直接写
pub fn insert(conn: &Connection, mut item: MemoryItem, actor: &str) -> Result<Gated, String> {
    if matches!(item.owner.as_str(), "human" | "agent_native") {
        return store::insert(conn, item, actor).map(Gated::Inserted);
    }
    // 敏感个人话题（健康、宗教……）：没开「在记忆中包含敏感话题」就拒绝；截断前看全文
    super::sensitive::check(&item)?;
    // 先查密钥再 validate（validate 会截断，跨在截断处的密钥前半段会漏检）
    let hidden = store::guard_secrets(&mut item, true, actor)?;
    store::validate(&mut item)?;
    let by_model = item.writer.starts_with("model:") || actor.starts_with("dream:");
    if by_model {
        if let Some(r) = refuted_match(conn, &item)? {
            return Ok(Gated::Refuted(r));
        }
    }
    let similar = recall::similar(conn, &item.title, &item.description, None, 5)?;
    // 回声（08 第五节第 4 小节）：这次会话看过的记忆被写回来
    let echo = echo::detect(conn, &item, &echo::Ctx::of(&item));
    let mut near: Vec<String> = Vec::new();
    for (old, j) in similar {
        if old.owner == "agent_native" || old.archived_at.is_some() || !same_scope(&old, &item) {
            continue;
        }
        if j >= DEDUP_SAME && same_conclusion(&old, &item) {
            let echoed = echo.is_some() || echo::saw(conn, &echo::Ctx::of(&item), &old.memory_id).is_some();
            return corroborate(conn, old, &item, actor, echoed).map(Gated::Corroborated);
        }
        if j >= DEDUP_NEAR && near.len() < 3 {
            near.push(old.memory_id);
        }
    }
    // 遗忘曲线（08 第八节）：自动归档（冷 / 久未使用）的同一结论被另一位写入方独立写回来，算独立佐证：恢复它，不另写一条
    if echo.is_none() {
        if let Some(m) = revive_archived(conn, &item, actor)? {
            return Ok(Gated::Corroborated(m));
        }
    }
    for id in near {
        if !item.links.contains(&id) {
            item.links.push(id);
        }
    }
    let m = store::insert_checked(conn, item, actor, hidden)?;
    if let Some(e) = &echo {
        echo::record(conn, &m.memory_id, e);
    }
    Ok(Gated::Inserted(m))
}

/// 自动归档的同一结论（同范围、同结论、另一位写入方、写入方这次没看过它）：佐证 + 恢复
fn revive_archived(conn: &Connection, item: &MemoryItem, actor: &str) -> Result<Option<MemoryItem>, String> {
    if !(item.writer.starts_with("agent:") || item.writer.starts_with("model:")) {
        return Ok(None);
    }
    for (old, j) in recall::similar_in(conn, &item.title, &item.description, None, 10, true)? {
        let auto = old.archived_at.is_some() && old.status == "active" && old.archive_reason.as_deref().is_some_and(|r| super::forget::AUTO_REASONS.contains(&r));
        if !auto || old.owner == "agent_native" || old.writer == item.writer || j < DEDUP_SAME || !same_scope(&old, item) || !same_conclusion(&old, item) {
            continue;
        }
        if echo::saw(conn, &echo::Ctx::of(item), &old.memory_id).is_some() {
            continue;
        }
        let id = old.memory_id.clone();
        let m = corroborate(conn, old, item, actor, false)?;
        super::forget::restore_on_use(conn, std::slice::from_ref(&id), "被独立佐证");
        return Ok(Some(store::get(conn, &id)?.unwrap_or(m)));
    }
    Ok(None)
}

/// 佐证版本备注的前缀：回声、同一写入方（这两种不算独立佐证，使用信号和遗忘曲线都不计）
pub const NOTE_ECHO: &str = "回声：";
pub const NOTE_SAME_WRITER: &str = "同源：";

/// 旧条目被同一结论再次佐证。`echo`：写入方这次会话看过这条（或和它一样的），只记来源，不加可靠度
pub fn corroborate(conn: &Connection, mut old: MemoryItem, new: &MemoryItem, actor: &str, echo: bool) -> Result<MemoryItem, String> {
    let now = journal::now_ms();
    old.last_confirmed_at = Some(now);
    for e in &new.evidence {
        let dup = old.evidence.iter().any(|x| (x.segment_id.is_some() && x.segment_id == e.segment_id) || (x.excerpt.is_some() && x.excerpt == e.excerpt && x.segment_id.is_none()));
        if !dup && old.evidence.len() < 20 {
            old.evidence.push(e.clone());
        }
    }
    // 来自另一个 Agent（或另一位写入方）、且不是回声的独立佐证才加可靠度
    let other_writer = new.writer != old.writer && (new.writer.starts_with("agent:") || new.writer.starts_with("model:"));
    let independent = other_writer && !echo;
    if independent && old.owner == "mnemo" && old.trust < AGENT_CAP {
        old.trust = (old.trust + 0.05).min(AGENT_CAP);
    }
    old.occurred_on = old.occurred_on.clone().max(new.occurred_on.clone());
    let prefix = if echo {
        NOTE_ECHO
    } else if !other_writer {
        NOTE_SAME_WRITER
    } else {
        ""
    };
    let note = format!("{prefix}{} 写入了同一结论「{}」", new.writer, crate::retrieval::text::truncate_chars(&new.title, 60));
    // 人工记忆不改写正文，只记佐证（save 不动正文）
    store::save(conn, old, "corroborate", actor, Some(&note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::{test_conn, TRUST_AGENT};

    fn agent_item(title: &str, desc: &str, writer: &str) -> MemoryItem {
        MemoryItem {
            owner: "mnemo".into(),
            writer: writer.into(),
            kind: "pitfall".into(),
            title: title.into(),
            description: desc.into(),
            project_dir: Some("/w/app".into()),
            trust: TRUST_AGENT,
            ..Default::default()
        }
    }

    #[test]
    fn same_conclusion_corroborates_instead_of_duplicating() {
        let conn = test_conn();
        let a = match insert(&conn, agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:claude"), "agent:claude").unwrap() {
            Gated::Inserted(m) => m,
            o => panic!("{o:?}"),
        };
        let b = insert(&conn, agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:codex"), "agent:codex").unwrap();
        let Gated::Corroborated(m) = b else { panic!("应算佐证：{b:?}") };
        assert_eq!(m.memory_id, a.memory_id);
        assert!((m.trust - (TRUST_AGENT + 0.05)).abs() < 1e-9, "不同 Agent 佐证加可靠度");
        assert!(m.last_confirmed_at.is_some());
        assert!(store::versions(&conn, &a.memory_id).unwrap().iter().any(|v| v["op"] == "corroborate"));
        // 换了主语、或数字不同的不算佐证（新建并链接到相近的旧条目）
        let order = insert(&conn, agent_item("订单依赖版本", "订单模块的 axios 固定在 1.x，不要升级到 2.x 预览版", "agent:claude"), "agent:claude").unwrap();
        let pay = insert(&conn, agent_item("支付依赖版本", "支付模块的 axios 固定在 1.x，不要升级到 2.x 预览版", "agent:codex"), "agent:codex").unwrap();
        assert!(matches!(pay, Gated::Inserted(ref p) if p.links.contains(&order.item().memory_id)), "{pay:?}");
        let limit = insert(&conn, agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 18 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:codex"), "agent:codex").unwrap();
        assert!(matches!(limit, Gated::Inserted(_)), "数字不同不算同一结论：{limit:?}");
        // 不同项目的不算
        let mut other = agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:codex");
        other.project_dir = Some("/w/other".into());
        assert!(matches!(insert(&conn, other, "agent:codex").unwrap(), Gated::Inserted(_)));
    }

    #[test]
    fn echo_corroboration_adds_no_trust_or_usage() {
        let conn = test_conn();
        let a = match insert(&conn, agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:claude"), "agent:claude").unwrap() {
            Gated::Inserted(m) => m,
            o => panic!("{o:?}"),
        };
        // Codex 的钩子刚把这条注入过（同项目、2 小时内），又写回同一结论：回声
        store::log_recall(&conn, "codex", Some("h1"), Some("/w/app"), "构建报错", &serde_json::json!([{ "id": a.memory_id }]), 80, 1, "ok", None);
        let mut again = agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:codex");
        again.agent = Some("codex".into());
        let Gated::Corroborated(m) = insert(&conn, again, "agent:codex").unwrap() else { panic!() };
        assert!((m.trust - TRUST_AGENT).abs() < 1e-9, "回声不加可靠度：{}", m.trust);
        let v = store::versions(&conn, &a.memory_id).unwrap();
        assert!(v.iter().any(|x| x["op"] == "corroborate" && x["note"].as_str().unwrap_or_default().starts_with(NOTE_ECHO)), "{v:?}");
        super::super::usage::refresh(&conn).unwrap();
        let u = super::super::usage::of(&conn, &a.memory_id);
        assert_eq!((u.corroborated_count, u.adopted_count), (0, 0), "回声不算独立佐证");
        // 没看过的 Agent 写同一结论：独立佐证
        let mut third = agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 17 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:cursor");
        third.agent = Some("cursor".into());
        let Gated::Corroborated(m) = insert(&conn, third, "agent:cursor").unwrap() else { panic!() };
        assert!((m.trust - (TRUST_AGENT + 0.05)).abs() < 1e-9);
        super::super::usage::refresh(&conn).unwrap();
        assert_eq!(super::super::usage::of(&conn, &a.memory_id).corroborated_count, 1);
        // 新建的回声也记下来（观察整合挂依据时用）
        // （数字不同，不是同一结论，新建；但和刚注入的那条很像）
        let mut near = agent_item("构建报错 ERR_OSSL_EVP_UNSUPPORTED", "Node 18 以上要设 NODE_OPTIONS=--openssl-legacy-provider", "agent:codex");
        near.agent = Some("codex".into());
        let Gated::Inserted(n) = insert(&conn, near, "agent:codex").unwrap() else { panic!() };
        let of: Option<String> = conn.query_row("SELECT echo_of FROM memory_echo WHERE memory_id = ?1", [&n.memory_id], |r| r.get(0)).ok();
        assert_eq!(of.as_deref(), Some(a.memory_id.as_str()));
    }

    #[test]
    fn model_cannot_rewrite_refuted_conclusion() {
        let conn = test_conn();
        let a = store::insert(&conn, agent_item("部署前要先清 Redis 缓存", "每次部署前手动 FLUSHALL", "model:p/m"), "t").unwrap();
        store::annotate(&conn, &a.memory_id, "inaccurate", "human", true, Some("会清掉会话")).unwrap();
        let again = insert(&conn, agent_item("部署前要先清 Redis 缓存", "每次部署前手动 FLUSHALL", "model:p/m"), "model:p/m").unwrap();
        assert!(matches!(again, Gated::Refuted(ref m) if m.memory_id == a.memory_id), "{again:?}");
        // Agent 显式写入不受否决账本限制（由人复核）
        assert!(matches!(insert(&conn, agent_item("部署前要先清 Redis 缓存", "每次部署前手动 FLUSHALL", "agent:claude"), "agent:claude").unwrap(), Gated::Inserted(_)));
    }

    #[test]
    fn opposite_conclusions_are_not_corroboration() {
        let conn = test_conn();
        let a = insert(&conn, agent_item("构建时设置 NODE_OPTIONS 变量", "Node 17 以上要设 openssl-legacy-provider", "agent:claude"), "agent:claude").unwrap();
        let b = insert(&conn, agent_item("构建时不设置 NODE_OPTIONS 变量", "Node 17 以上不要设 openssl-legacy-provider", "agent:codex"), "agent:codex").unwrap();
        assert!(matches!(b, Gated::Inserted(ref m) if m.memory_id != a.item().memory_id), "相反的结论不能算佐证：{b:?}");
        assert!(!same_conclusion(&agent_item("缓存生效", "改完配置后缓存生效", "x"), &agent_item("缓存不生效", "改完配置后缓存不生效", "y")));
        assert!(same_conclusion(&agent_item("缓存生效", "改完配置后缓存生效", "x"), &agent_item("缓存生效", "改完配置后缓存生效", "y")));
        assert_eq!(negations("非常重要，无论如何都要做"), 0);
        assert_eq!(negations("do not cache; it isn't safe"), 2);
    }

    #[test]
    fn refuted_ledger_checks_scope_and_numbers() {
        let conn = test_conn();
        let a = store::insert(&conn, agent_item("购物车上限 50 件", "单个购物车最多放 50 件商品", "model:p/m"), "t").unwrap();
        store::annotate(&conn, &a.memory_id, "inaccurate", "human", true, None).unwrap();
        // 同项目、同数字：挡
        assert!(matches!(insert(&conn, agent_item("购物车上限 50 件", "单个购物车最多放 50 件商品", "model:p/m"), "model:p/m").unwrap(), Gated::Refuted(_)));
        // 数字不同：是新结论，不挡
        assert!(matches!(insert(&conn, agent_item("购物车上限 100 件", "单个购物车最多放 100 件商品", "model:p/m"), "model:p/m").unwrap(), Gated::Inserted(_)));
        // 别的项目：不挡
        let mut other = agent_item("购物车上限 50 件", "单个购物车最多放 50 件商品", "model:p/m");
        other.project_dir = Some("/w/shop2".into());
        assert!(matches!(insert(&conn, other, "model:p/m").unwrap(), Gated::Inserted(_)));
    }

    #[test]
    fn secrets_are_blocked_or_hidden() {
        let conn = test_conn();
        let mut key = agent_item("服务器登录", "ssh 私钥", "agent:claude");
        key.body = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----".into();
        assert!(insert(&conn, key, "agent:claude").unwrap_err().contains("私钥"));
        let mut words = agent_item("钱包", "备份", "agent:claude");
        words.body = "abandon ability able about above absent absorb abstract absurd abuse access accident".into();
        assert!(insert(&conn, words, "agent:claude").unwrap_err().contains("助记词"));
        let mut zh = agent_item("钱包中文", "备份", "agent:claude");
        zh.body = "助记词：的 一 是 在 不 了 有 和 人 这 中 大".into();
        assert!(insert(&conn, zh, "agent:claude").unwrap_err().contains("助记词"));
        let mut api = agent_item("调用 OpenAI", "key 配在环境变量", "agent:claude");
        api.body = "OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz123456 password: hunter22".into();
        let Gated::Inserted(m) = insert(&conn, api, "agent:claude").unwrap() else { panic!() };
        assert!(!m.body.contains("sk-proj-abc") && !m.body.contains("hunter22"), "{}", m.body);
        assert!(m.body.contains("[已隐藏:密钥]") && m.body.contains("[已隐藏:密码]"), "{}", m.body);
        assert!(store::versions(&conn, &m.memory_id).unwrap()[0]["note"].as_str().unwrap_or_default().contains("已隐藏"));
        let mut env = agent_item("Stripe 沙箱", "测试 key", "agent:claude");
        env.body = "STRIPE_KEY=sk_test_abcdefghijklmnopqrstuvwx1234\nDB_PASSWORD=hunter2024x\nAPI_TOKEN=${{ secrets.API_TOKEN }}\nprimary_key: true".into();
        let Gated::Inserted(m) = insert(&conn, env, "agent:claude").unwrap() else { panic!() };
        assert!(!m.body.contains("sk_test_abc") && !m.body.contains("hunter2024x"), "{}", m.body);
        assert!(m.body.contains("API_TOKEN=${{ secrets.API_TOKEN }}") && m.body.contains("primary_key: true"), "占位符和普通配置不动：{}", m.body);
        // 普通中文句子、提交号不误伤
        let mut plain = agent_item("正常说明", "不是密钥", "agent:claude");
        plain.body = "这是一个很普通的中文句子没有空格隔开的单字所以不算助记词。提交 3f2a9c1d8e7b6a5f4e3d2c1b0a9f8e7d6c5b4a3f".into();
        let Gated::Inserted(m) = insert(&conn, plain.clone(), "agent:claude").unwrap() else { panic!() };
        assert_eq!(m.body, plain.body);
    }

    #[test]
    fn negation_words_and_empty_titles() {
        assert_eq!(negations("Redis 并非必填"), 1, "「并非」是否定");
        assert_ne!(negations("Redis 并非必填"), negations("Redis 必填"));
        assert_eq!(negations("日志级别是否要调高，否则区别很小"), 0, "级别 / 是否 / 否则 / 区别不是否定");
        // 标题分词为空（全是单字）时不能靠空集算子集
        assert!(!same_conclusion(&agent_item("用 A", "改完配置后缓存生效", "x"), &agent_item("的 B", "改完配置后缓存生效", "y")));
        assert!(same_conclusion(&agent_item("用 A", "改完配置后缓存生效", "x"), &agent_item("用 A", "改完配置后缓存生效", "y")));
    }

    #[test]
    fn refuted_found_even_when_many_active_look_alike() {
        let conn = test_conn();
        let bad = store::insert(&conn, agent_item("部署前要清 Redis 缓存", "每次部署前手动 FLUSHALL", "model:p/m"), "t").unwrap();
        store::annotate(&conn, &bad.memory_id, "inaccurate", "human", true, None).unwrap();
        // 一堆有效记忆和它很像，以前会把被否的那条挤出前 10
        for i in 0..15 {
            let mut m = agent_item(&format!("部署前要清 Redis 缓存 第{i}步"), &format!("每次部署前手动 FLUSHALL 第{i}步"), "agent:claude");
            m.project_dir = Some(format!("/w/app{i}"));
            store::insert(&conn, m, "t").unwrap();
        }
        let again = insert(&conn, agent_item("部署前要清 Redis 缓存", "每次部署前手动 FLUSHALL", "model:p/m"), "model:p/m").unwrap();
        assert!(matches!(again, Gated::Refuted(ref m) if m.memory_id == bad.memory_id), "{again:?}");
    }

    #[test]
    fn refuted_in_space_does_not_block_other_projects() {
        let conn = test_conn();
        // 被否条目只挂了空间、没挂项目
        let mut a = agent_item("购物车上限 50 件", "单个购物车最多放 50 件商品", "model:p/m");
        a.project_dir = None;
        a.space_id = Some("shop".into());
        let a = store::insert(&conn, a, "t").unwrap();
        store::annotate(&conn, &a.memory_id, "inaccurate", "human", true, None).unwrap();
        // 另一个项目（属于另一个已有空间）的写入不该被挡
        super::super::space::space_of_dir(&conn, "/w/blog").unwrap();
        let mut other = agent_item("购物车上限 50 件", "单个购物车最多放 50 件商品", "model:p/m");
        other.project_dir = Some("/w/blog".into());
        assert!(matches!(insert(&conn, other, "model:p/m").unwrap(), Gated::Inserted(_)));
    }
}
