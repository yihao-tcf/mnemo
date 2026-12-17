//! SQLite owns edits and permissions. Triggers enqueue only identifiers in the same transaction.
use super::{openviking::Viking, sensitive, store, vault, wiki};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;
fn err(e: rusqlite::Error) -> String {
    e.to_string()
}

pub fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS ov_config(
        id INTEGER PRIMARY KEY CHECK(id=1), namespace TEXT NOT NULL, enabled INTEGER NOT NULL,
        root TEXT, failure TEXT);
        CREATE TABLE IF NOT EXISTS ov_mode(namespace TEXT PRIMARY KEY, mode TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS ov_hook(namespace TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS ov_profile(namespace TEXT PRIMARY KEY, identity TEXT UNIQUE, info TEXT NOT NULL, root TEXT);
        CREATE TABLE IF NOT EXISTS ov_history(namespace TEXT,kind TEXT, local_id TEXT,digest TEXT,sending TEXT,PRIMARY KEY(namespace,kind,local_id));
        CREATE TABLE IF NOT EXISTS ov_doc(
        kind TEXT NOT NULL, local_id TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1,
        remote_key TEXT UNIQUE, dirty INTEGER NOT NULL DEFAULT 1, digest TEXT, sending TEXT, failure TEXT,
        retry_at INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(kind,local_id));
        CREATE INDEX IF NOT EXISTS ov_pending ON ov_doc(dirty,failure);")?;
    for (kind, table, key, cols) in [
        (
            "memory",
            "memory_item",
            "memory_id",
            "title,description,body,status,archived_at,kind",
        ),
        (
            "wiki",
            "wiki_page",
            "page_id",
            "file_path,title,updated_at,summary,question",
        ),
    ] {
        for (op, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
            let fields = if op == "UPDATE" {
                format!(" OF {cols}")
            } else {
                String::new()
            };
            db.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS ov_{kind}_{op} AFTER {op}{fields} ON {table}
            WHEN EXISTS(SELECT 1 FROM ov_config)
            BEGIN INSERT INTO ov_doc(kind,local_id) VALUES('{kind}',{row}.{key})
            ON CONFLICT(kind,local_id) DO UPDATE SET revision=revision+1,dirty=1,failure=NULL,retry_at=0;
            END;"
            ))?;
        }
    }
    Ok(())
}

// One worker per desktop. Pause before changing the destination and drain in-flight writes.
static SYNC: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save_profile(input: Value) -> Result<Value> {
    let cfg: super::openviking::Config =
        serde_json::from_value(input).map_err(|_| "连接配置无效")?;
    if cfg.name.trim().is_empty() {
        return Err("请填写配置名称".into());
    }
    let info = cfg.public()?;
    let probe = std::thread::spawn(move || -> Result<_> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let client = rt.block_on(Viking::with_config("probe", &cfg))?;
        Ok((cfg, client.root))
    })
    .join()
    .map_err(|_| "连接验证失败")??;
    let (cfg, home) = probe;
    let identity = hash(&json!([info["url"], info["account"], home]).to_string());
    let db = store::open()?;
    let _guard = SYNC.try_lock().map_err(|_| "同步尚未结束，请稍后重试")?;
    let tx = db.unchecked_transaction().map_err(err)?;
    if config(&tx)?.is_some() {
        return Err("请先暂停同步".into());
    }
    let ns = tx
        .query_row(
            "SELECT namespace FROM ov_profile WHERE identity=?1",
            [&identity],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(err)?
        .unwrap_or_else(|| format!("profile-{}", uuid::Uuid::new_v4()));
    let root = format!(
        "{}{}",
        home.strip_suffix("probe").ok_or("用户目录异常")?,
        ns
    );
    tx.execute("INSERT INTO ov_profile(namespace,identity,info,root) VALUES(?1,?2,?3,?4) ON CONFLICT(namespace) DO UPDATE SET info=excluded.info",
        params![ns,identity,info.to_string(),root]).map_err(err)?;
    cfg.save(&ns)?;
    tx.execute(
        "INSERT OR IGNORE INTO ov_profile(namespace,identity,info) VALUES(?1,'cli','{}')",
        [uuid::Uuid::new_v4().to_string()],
    )
    .map_err(err)?;
    select(&tx, &ns)?;
    tx.commit().map_err(err)?;
    status(&db)
}

fn select(db: &Connection, ns: &str) -> Result<()> {
    if config(db)?.is_some() {
        return Err("请先暂停同步".into());
    }
    db.execute_batch("INSERT OR REPLACE INTO ov_history SELECT namespace,kind,local_id,digest,sending FROM ov_doc CROSS JOIN ov_config;
        UPDATE ov_profile SET root=(SELECT root FROM ov_config) WHERE namespace IN (SELECT namespace FROM ov_config);
        DELETE FROM ov_hook; DELETE FROM ov_doc; DELETE FROM ov_config;").map_err(err)?;
    if db.execute("INSERT INTO ov_config(id,namespace,enabled,root) SELECT 1,namespace,0,root FROM ov_profile WHERE namespace=?1",[ns]).map_err(err)?!=1{
        return Err("连接不存在".into())
    }
    db.execute("INSERT INTO ov_doc(kind,local_id,digest,sending) SELECT kind,local_id,digest,sending FROM ov_history WHERE namespace=?1",[ns]).map_err(err)?;
    db.execute("DELETE FROM ov_history WHERE namespace=?1", [ns])
        .map_err(err)?;
    Ok(())
}

pub fn switch_profile(db: &Connection, ns: &str) -> Result<Value> {
    let _guard = SYNC.try_lock().map_err(|_| "同步尚未结束，请稍后重试")?;
    let tx = db.unchecked_transaction().map_err(err)?;
    select(&tx, ns)?;
    tx.commit().map_err(err)?;
    status(db)
}

pub fn configure(db: &Connection, enabled: bool) -> Result<Value> {
    let tx = db.unchecked_transaction().map_err(err)?;
    tx.execute(
        "INSERT INTO ov_config(id,namespace,enabled) VALUES(1,?1,?2)
        ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,failure=NULL",
        params![uuid::Uuid::new_v4().to_string(), enabled],
    )
    .map_err(err)?;
    tx.execute_batch("INSERT OR IGNORE INTO ov_profile(namespace,identity,info) SELECT namespace,'cli','{}' FROM ov_config;").map_err(err)?;
    if enabled {
        tx.execute_batch("INSERT OR IGNORE INTO ov_doc(kind,local_id) SELECT 'memory',memory_id FROM memory_item;
            INSERT OR IGNORE INTO ov_doc(kind,local_id) SELECT 'wiki',page_id FROM wiki_page;
            UPDATE ov_doc SET dirty=1,failure=NULL,retry_at=0;").map_err(err)?;
    }
    tx.commit().map_err(err)?;
    status(db)
}

pub fn set_mode(db: &Connection, ns: &str, mode: &str) -> Result<Value> {
    if !matches!(mode, "local" | "openviking" | "hybrid") {
        return Err("未知检索模式".into());
    }
    if db.execute("INSERT OR REPLACE INTO ov_mode SELECT namespace,?2 FROM ov_config WHERE namespace=?1 AND enabled=1",params![ns,mode]).map_err(err)?!=1{return Err("连接已变更".into())}
    status(db)
}

pub fn local_vectors(db: &Connection) -> bool {
    db.query_row("SELECT NOT EXISTS(SELECT 1 FROM ov_config JOIN ov_mode USING(namespace) WHERE enabled=1 AND mode='openviking')",[],|r|r.get(0)).unwrap_or(true)
}

pub fn hook_consent(db: &Connection, ns: &str, allow: bool) -> Result<Value> {
    let changed = db.execute(if allow {
        "INSERT OR REPLACE INTO ov_hook SELECT namespace FROM ov_config WHERE namespace=?1 AND enabled=1"
    } else {
        "DELETE FROM ov_hook WHERE namespace=?1"
    }, [ns]).map_err(err)?;
    if changed == 0 && allow {
        return Err("连接已变更，请刷新".into());
    }
    status(db)
}

pub fn status(db: &Connection) -> Result<Value> {
    let mut stmt = db
        .prepare("SELECT namespace,info FROM ov_profile ORDER BY rowid")
        .map_err(err)?;
    let profiles=stmt.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"info":serde_json::from_str::<Value>(&r.get::<_,String>(1)?).unwrap_or_default()}))).map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
    db.query_row("SELECT enabled,root,coalesce(failure,(SELECT failure FROM ov_doc WHERE failure IS NOT NULL LIMIT 1)),
        (SELECT count(*) FROM ov_doc WHERE dirty=1),
        (SELECT count(*) FROM ov_doc WHERE dirty=0 AND digest IS NOT NULL),namespace,EXISTS(SELECT 1 FROM ov_hook h WHERE h.namespace=ov_config.namespace),coalesce((SELECT mode FROM ov_mode WHERE namespace=ov_config.namespace),'hybrid')
        FROM ov_config",[],|r|Ok(json!({"mode":r.get::<_,String>(7)?,"hook":r.get::<_,bool>(6)?,"profiles":profiles,"current":r.get::<_,String>(5)?,"enabled":r.get::<_,bool>(0)?,"root":r.get::<_,Option<String>>(1)?,
        "error":r.get::<_,Option<String>>(2)?,"pending":r.get::<_,i64>(3)?,"synced":r.get::<_,i64>(4)?})))
        .optional().map_err(err).map(|v|v.unwrap_or(json!({"enabled":false,"pending":0,"synced":0})))
}

fn safe(text: &str) -> bool {
    let scan = crate::retrieval::text::secret_scan(text);
    scan.blocked.is_empty() && scan.replaced.is_empty()
}

fn document(db: &Connection, kind: &str, id: &str) -> Result<Option<String>> {
    let text = match kind {
        "memory" => {
            let Some(m) = store::get(db, id)? else {
                return Ok(None);
            };
            if m.owner == "agent_native"
                || m.status != "active"
                || m.archived_at.is_some()
                || sensitive::topic_of(&m).is_some()
            {
                return Ok(None);
            }
            format!("# {}\n\n{}\n\n{}", m.title, m.description, m.body)
        }
        "wiki" => {
            let Some(p) = wiki::get(db, id)? else {
                return Ok(None);
            };
            vault::read(&p.file_path).ok_or("Wiki 文件暂不可读")?
        }
        _ => return Err("未知文档类型".into()),
    };
    Ok((!text.trim().is_empty() && safe(&text)).then_some(text))
}

fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn key(kind: &str, id: &str) -> String {
    format!("{kind}-{}", hash(id))
}

fn config(db: &Connection) -> Result<Option<(String, Option<String>)>> {
    db.query_row(
        "SELECT namespace,root FROM ov_config WHERE enabled=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(err)
}
async fn connect(db: &Connection) -> Result<Viking> {
    let (ns, root) = config(db)?.ok_or("已暂停同步")?;
    let client = Viking::connect(&ns).await?;
    if root.is_some_and(|r| r != client.root) {
        return Err("OpenViking 用户已变化，已停止访问原索引".into());
    }
    db.execute(
        "UPDATE ov_config SET root=?1 WHERE root IS NULL",
        [&client.root],
    )
    .map_err(err)?;
    Ok(client)
}
struct Job {
    kind: String,
    id: String,
    revision: i64,
    digest: Option<String>,
    sending: Option<String>,
}

async fn sync(db: &Connection, client: &Viking, j: &Job) -> Result<()> {
    let name = key(&j.kind, &j.id);
    let local = document(db, &j.kind, &j.id)?;
    let digest = local.as_deref().map(hash);
    if digest.is_none() && j.digest.is_none() && j.sending.is_none() {
        db.execute(
            "UPDATE ov_doc SET dirty=0,failure=NULL WHERE kind=?1 AND local_id=?2 AND revision=?3",
            params![j.kind, j.id, j.revision],
        )
        .map_err(err)?;
        return Ok(());
    }
    let remote = client.read(&name).await?.as_deref().map(hash);
    if remote.is_some() && remote != j.digest && remote != j.sending && remote != digest {
        return Err(format!("远端内容已修改，保留双方版本：{name}"));
    }
    if config(db)?.is_none() {
        return Ok(());
    }
    if remote != digest || (j.sending.is_some() && digest.is_some()) {
        let changed = db
            .execute(
                "UPDATE ov_doc SET sending=?1 WHERE kind=?2 AND local_id=?3 AND revision=?4",
                params![digest, j.kind, j.id, j.revision],
            )
            .map_err(err)?;
        if changed == 0 {
            return Ok(());
        }
        if let Some(text) = local {
            client.write(&name, &text, remote.is_none()).await?;
            if client.read(&name).await?.as_deref().map(hash) != digest {
                return Err("OpenViking 回读校验失败".into());
            }
        } else if remote.is_some() {
            client.remove(&name).await?;
        }
    }
    db.execute("UPDATE ov_doc SET digest=?1,sending=NULL,dirty=(revision!=?2),failure=NULL,remote_key=?3 WHERE kind=?4 AND local_id=?5",
        params![digest,j.revision,name,j.kind,j.id]).map_err(err)?;
    Ok(())
}

async fn batch(db: &Connection) -> Result<bool> {
    if config(db)?.is_none() {
        return Ok(false);
    }
    let mut stmt = db
        .prepare(
            "SELECT kind,local_id,revision,digest,sending FROM ov_doc
        WHERE dirty=1 AND retry_at<=unixepoch() ORDER BY retry_at,rowid LIMIT 32",
        )
        .map_err(err)?;
    let jobs = stmt
        .query_map([], |r| {
            Ok(Job {
                kind: r.get(0)?,
                id: r.get(1)?,
                revision: r.get(2)?,
                digest: r.get(3)?,
                sending: r.get(4)?,
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    drop(stmt);
    if jobs.is_empty() {
        return Ok(false);
    }
    let client = connect(db).await?;
    let mut ok = true;
    for j in jobs {
        if config(db)?.is_none() {
            break;
        }
        if let Err(e) = sync(db, &client, &j).await {
            db.execute(
                "UPDATE ov_doc SET failure=?1,retry_at=unixepoch()+60 WHERE kind=?2 AND local_id=?3 AND revision=?4",
                params![e, j.kind, j.id, j.revision],
            )
            .map_err(err)?;
            ok = false;
        }
    }
    Ok(ok)
}

pub fn start() {
    std::thread::spawn(|| {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let mut connection = None;
        loop {
            let mut delay = 3;
            if connection.is_none() {
                connection = store::open().ok();
            }
            if let Some(db) = connection.as_ref() {
                let Ok(_guard) = SYNC.lock() else { return };
                match rt.block_on(batch(db)) {
                    Ok(more) => {
                        let _ = db.execute(
                            "UPDATE ov_config SET failure=NULL WHERE failure IS NOT NULL",
                            [],
                        );
                        if more {
                            delay = 0
                        }
                    }
                    Err(e) => {
                        let _ = db.execute("UPDATE ov_config SET failure=?1", [e]);
                        delay = 10;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(delay));
        }
    });
}

// Only serve a verified copy. The vault remains the optimistic concurrency base for edits.
pub fn wiki_content(db: &Connection, id: &str, local: String) -> (String, &'static str) {
    let Ok(Some((ns, Some(root)))) = config(db) else {
        return (local, "local");
    };
    let Ok(digest) = db.query_row(
        "SELECT digest FROM ov_doc WHERE kind='wiki' AND local_id=?1 AND dirty=0",
        [id],
        |r| r.get::<_, String>(0),
    ) else {
        return (local, "pending");
    };
    let remote = std::thread::scope(|scope| {
        scope
            .spawn(move || -> Result<Option<String>> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                rt.block_on(async {
                    let client = Viking::connect(&ns).await?;
                    if client.root != root {
                        return Err("用户不匹配".into());
                    }
                    tokio::time::timeout(Duration::from_secs(3), client.read(&key("wiki", id)))
                        .await
                        .map_err(|_| "读取超时")?
                })
            })
            .join()
    });
    match remote {
        Ok(Ok(Some(text))) if text == local && hash(&text) == digest => (text, "OpenViking"),
        Ok(Ok(_)) => {
            let _=db.execute("UPDATE ov_doc SET dirty=1,revision=revision+1 WHERE kind='wiki' AND local_id=?1 AND digest=?2",params![id,digest]);
            (local, "pending")
        }
        _ => (local, "offline"),
    }
}

// Recall also runs from synchronous MCP and hook entry points, sometimes inside Tokio.
pub fn find(db: &Connection, kind: &str, query: &str) -> Vec<String> {
    find_scoped(db, kind, query, false)
}

pub fn find_scoped(db: &Connection, kind: &str, query: &str, hook: bool) -> Vec<String> {
    lookup(db, kind, query, hook, None)
}

pub fn duplicates(db: &Connection, query: &str) -> Vec<String> {
    lookup(db, "memory", query, false, Some(0.85))
}

fn lookup(
    db: &Connection,
    kind: &str,
    query: &str,
    hook: bool,
    min_score: Option<f64>,
) -> Vec<String> {
    let Ok(Some((ns, Some(root)))) = config(db) else {
        return vec![];
    };
    if !db
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM ov_mode WHERE namespace=?1 AND mode='local')",
            [&ns],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    {
        return vec![];
    }
    if hook
        && !db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ov_hook WHERE namespace=?1)",
                [&ns],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    {
        return vec![];
    }
    if query.trim().is_empty() || !safe(query) {
        return vec![];
    }
    let result = std::thread::scope(|scope| {
        scope
            .spawn(move || -> Result<Vec<String>> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                let lookup = async {
                    let client = Viking::connect(&ns).await?;
                    if client.root != root {
                        return Err("用户不匹配".into());
                    }
                    client.find(query, min_score).await
                };
                if hook {
                    rt.block_on(async {
                        tokio::time::timeout(Duration::from_millis(1100), lookup)
                            .await
                            .unwrap_or_else(|_| Ok(vec![]))
                    })
                } else {
                    rt.block_on(lookup)
                }
            })
            .join()
    });
    let Ok(Ok(keys)) = result else { return vec![] };
    let Ok(mut stmt)=db.prepare("SELECT local_id FROM ov_doc WHERE kind=?1 AND remote_key=?2 AND dirty=0 AND digest IS NOT NULL") else{return vec![]};
    let mut ids = Vec::new();
    for name in keys {
        if let Ok(id) = stmt.query_row(params![kind, name], |r| r.get::<_, String>(0)) {
            if !ids.contains(&id) {
                ids.push(id)
            }
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        let db = store::test_conn();
        let state = configure(&db, true).unwrap();
        let ns = state["current"].as_str().unwrap();
        assert_eq!(state["mode"], "hybrid");
        assert!(set_mode(&db, "stale", "local").is_err());
        assert!(set_mode(&db, ns, "invalid").is_err());
        set_mode(&db, ns, "openviking").unwrap();
        assert!(!local_vectors(&db));
        configure(&db, false).unwrap();
        assert!(local_vectors(&db));
        assert_eq!(configure(&db, true).unwrap()["mode"], "openviking");
        set_mode(&db, ns, "local").unwrap();
        assert!(local_vectors(&db));
    }

    fn fixture(db: &Connection) -> String {
        store::insert(
            db,
            store::MemoryItem {
                owner: "mnemo".into(),
                writer: "agent:test".into(),
                kind: "project".into(),
                title: "Cobalt lighthouse".into(),
                description: "Powered by solar batteries".into(),
                trust: 0.7,
                ..Default::default()
            },
            "test",
        )
        .unwrap()
        .memory_id
    }

    #[test]
    fn profile_isolation_and_offline_queue() {
        let db = store::test_conn();
        let id = fixture(&db);
        let cli = configure(&db, true).unwrap()["current"]
            .as_str()
            .unwrap()
            .to_owned();
        db.execute("UPDATE ov_doc SET digest='local',dirty=0", [])
            .unwrap();
        db.execute("INSERT INTO ov_profile(namespace,identity,info) VALUES('profile-unavailable','other','{}')",[]).unwrap();
        assert!(switch_profile(&db, "profile-unavailable").is_err());
        configure(&db, false).unwrap();
        switch_profile(&db, "profile-unavailable").unwrap();
        assert_eq!(status(&db).unwrap()["synced"], 0);
        configure(&db, true).unwrap();
        assert_eq!(status(&db).unwrap()["pending"], 1);
        store::delete_hard(&db, &id).unwrap();
        configure(&db, false).unwrap();
        assert!(switch_profile(&db, "missing").is_err());
        switch_profile(&db, &cli).unwrap();
        assert_eq!(configure(&db, true).unwrap()["pending"], 1);
        assert_eq!(
            db.query_row("SELECT digest FROM ov_doc", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "local"
        );
    }

    #[test]
    fn native_memory_stays_local() {
        let db = store::test_conn();
        let id = fixture(&db);
        assert!(document(&db, "memory", &id).unwrap().is_some());
        db.execute("UPDATE memory_item SET owner='agent_native'", [])
            .unwrap();
        assert!(document(&db, "memory", &id).unwrap().is_none());
    }

    #[test]
    fn migration_and_transactional_queue() {
        let db = store::test_conn();
        let id = fixture(&db);
        assert_eq!(status(&db).unwrap()["pending"], 0);
        configure(&db, true).unwrap();
        configure(&db, true).unwrap();
        assert_eq!(status(&db).unwrap()["pending"], 1);
        db.execute("UPDATE ov_doc SET dirty=0", []).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        tx.execute("UPDATE memory_item SET title='Rollback'", [])
            .unwrap();
        assert_eq!(status(&tx).unwrap()["pending"], 1);
        tx.rollback().unwrap();
        assert_eq!(status(&db).unwrap()["pending"], 0);
        configure(&db, false).unwrap();
        db.execute("UPDATE memory_item SET archived_at=1", [])
            .unwrap();
        assert!(document(&db, "memory", &id).unwrap().is_none());
        assert_eq!(status(&db).unwrap()["pending"], 1);
        assert!(config(&db).unwrap().is_none());
    }

    #[test]
    #[ignore = "requires a temporary MNEMO_DATA_DIR and local OpenViking"]
    fn live_wiki_restart() {
        assert!(
            vault::sandboxed(),
            "set MNEMO_DATA_DIR to a temporary directory"
        );
        let db = store::test_conn();
        let path = db.path().unwrap().to_owned();
        let space = format!("ov{}", uuid::Uuid::new_v4().simple());
        db.execute("INSERT INTO memory_space (space_id,name,description,project_dirs_json,created_at,updated_at) VALUES (?1,?1,'','[]',0,0)",[&space]).unwrap();
        let page = wiki::create_question_page(
            &db,
            &space,
            "Beacon",
            None,
            None,
            Some("Solar lights by the ocean"),
        )
        .unwrap();
        let other =
            wiki::create_question_page(&db, &space, "Harbor", None, None, Some("See [[Beacon]]"))
                .unwrap();
        configure(&db, true).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(rt.block_on(batch(&db)).unwrap(), "{:?}", status(&db));
        let view = wiki::read(&db, &page.page_id).unwrap();
        assert_eq!(view["contentSource"], "OpenViking");
        assert!(!view["backlinks"].as_array().unwrap().is_empty());
        let updated = view["content"].as_str().unwrap().replace(
            "Solar lights by the ocean",
            "Wind turbine maintenance schedule",
        );
        wiki::save_page(&db, &page.page_id, &updated, view["hash"].as_str()).unwrap();
        drop(db);
        let db = Connection::open(path).unwrap();
        assert!(rt.block_on(batch(&db)).unwrap(), "{:?}", status(&db));
        let reopened = wiki::read(&db, &page.page_id).unwrap();
        let hits = find(&db, "wiki", "Wind turbine maintenance");
        wiki::delete_page(&db, &other.page_id).unwrap();
        wiki::delete_page(&db, &page.page_id).unwrap();
        assert!(rt.block_on(batch(&db)).unwrap());
        assert_eq!(reopened["contentSource"], "OpenViking");
        assert_eq!(reopened["content"], updated);
        assert!(hits.contains(&page.page_id));
        assert_eq!(status(&db).unwrap()["synced"], 0);
    }

    #[test]
    #[ignore = "requires local OpenViking"]
    fn live_sync() {
        let db = store::test_conn();
        configure(&db, true).unwrap();
        let id = fixture(&db);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(rt.block_on(batch(&db)).unwrap(), "{:?}", status(&db));
        let hits = find(&db, "memory", "solar lighthouse");
        assert!(find_scoped(&db, "memory", "solar lighthouse", true).is_empty());
        let ns = status(&db).unwrap()["current"].as_str().unwrap().to_owned();
        set_mode(&db, &ns, "local").unwrap();
        assert!(find(&db, "memory", "solar lighthouse").is_empty());
        set_mode(&db, &ns, "openviking").unwrap();
        assert!(duplicates(&db, "Cobalt lighthouse Powered by solar batteries").contains(&id));
        assert!(duplicates(&db, "Italian pasta recipes").is_empty());
        assert!(hook_consent(&db, "wrong", true).is_err());
        hook_consent(&db, &ns, true).unwrap();
        let automatic = super::super::recall::search_hook(
            &db,
            &super::super::recall::RecallRequest {
                query: "solar lighthouse".into(),
                vectors: Some("none".into()),
                budget: Some("low".into()),
                ..Default::default()
            },
        )
        .unwrap();
        hook_consent(&db, &ns, false).unwrap();
        assert!(automatic
            .hits
            .iter()
            .any(|h| h.via.iter().any(|s| s == "openviking")));
        let recall = crate::memory::recall::search(
            &db,
            &crate::memory::recall::RecallRequest {
                query: "solar lighthouse".into(),
                ..Default::default()
            },
        )
        .unwrap();
        db.execute(
            "UPDATE memory_item SET description='Powered by tidal turbines'",
            [],
        )
        .unwrap();
        assert!(find(&db, "memory", "solar lighthouse").is_empty());
        assert!(rt.block_on(batch(&db)).unwrap(), "{:?}", status(&db));
        let client = rt.block_on(connect(&db)).unwrap();
        let name = key("memory", &id);
        let updated = rt.block_on(client.read(&name)).unwrap().unwrap();
        store::delete_hard(&db, &id).unwrap();
        assert!(rt.block_on(batch(&db)).unwrap());
        assert_eq!(rt.block_on(client.read(&name)).unwrap(), None);
        assert_eq!(hits, vec![id]);
        assert!(updated.contains("tidal turbines"));
        assert!(recall.vector_models.iter().any(|m| m == "OpenViking"));
        assert!(!recall.hits.is_empty());
    }
}
