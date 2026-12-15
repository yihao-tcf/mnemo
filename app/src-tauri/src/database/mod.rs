//! 用量数据库（移植自 cc-switch，MIT）：
//!   - `proxy_request_logs`：每次模型请求一行（全部来自会话日志导入）
//!   - `model_pricing`：模型定价（内置种子见 `pricing_seed.rs`）
//!   - `usage_daily_rollups`：日汇总（不剪枝明细，表留着让查询原样可用）
//!   - `session_log_sync` / `session_usage_dedup`：会话日志增量同步的游标和去重账本
//!   - `providers`：空表，只为查询里的 `LEFT JOIN providers`
//!   - `settings`：键值设置（models.dev 同步配置等）
//!
//! 库文件在数据目录下 `usage.db`（默认 `~/.mnemo/usage.db`）。

pub mod dao;
mod pricing_seed;

pub use dao::UnreadableEntry;

use crate::config::get_app_config_dir;
use crate::error::AppError;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

/// 获取数据库的锁，锁中毒时清理后继续使用，见 [`lock_recovering`]。
macro_rules! lock_conn {
    ($mutex:expr) => {
        $crate::database::lock_recovering(&$mutex)?
    };
}

pub(crate) use lock_conn;

/// 持锁的任务 panic 后 `Mutex` 会中毒；取回锁内的值，清理成功后清除中毒标记照常返回。
pub(crate) fn lock_recovering<T: RecoverPoisoned>(
    mutex: &Mutex<T>,
) -> Result<MutexGuard<'_, T>, AppError> {
    mutex.lock().or_else(|poisoned| {
        let mut guard = poisoned.into_inner();
        guard.recover_poisoned()?;
        mutex.clear_poison();
        log::warn!("数据库锁因持锁任务 panic 而中毒，已清理后继续使用");
        Ok(guard)
    })
}

/// 锁中毒后、继续使用锁内的值之前要做的清理。
pub(crate) trait RecoverPoisoned {
    fn recover_poisoned(&mut self) -> Result<(), AppError>;
}

impl RecoverPoisoned for Connection {
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        if !self.is_autocommit() {
            if let Err(e) = self.execute_batch("ROLLBACK") {
                log::error!("数据库锁中毒后回滚未完成的事务失败: {e}");
            }
        }
        if self.is_autocommit() {
            Ok(())
        } else {
            Err(AppError::Database(
                "Mutex lock failed: connection is still in a transaction after poisoning".into(),
            ))
        }
    }
}

impl RecoverPoisoned for Option<crate::services::usage_stats::LogCountCache> {
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        *self = None;
        Ok(())
    }
}

#[derive(Clone)]
pub struct Database {
    pub(crate) conn: Arc<Mutex<Connection>>,
    /// 请求日志总数缓存，见 `services::usage_stats::LogCountCache`
    pub(crate) log_count_cache: Arc<Mutex<Option<crate::services::usage_stats::LogCountCache>>>,
}

static GLOBAL: LazyLock<Result<Arc<Database>, String>> =
    LazyLock::new(|| Database::open(&db_path()).map(Arc::new).map_err(|e| e.to_string()));

pub fn db_path() -> PathBuf {
    get_app_config_dir().join("usage.db")
}

/// 全局用量库（首次调用时打开、建表、写入内置定价）
pub fn global() -> Result<Arc<Database>, AppError> {
    GLOBAL.as_ref().map(Arc::clone).map_err(|e| AppError::Database(e.clone()))
}

impl Database {
    pub fn open(path: &std::path::Path) -> Result<Self, AppError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| AppError::io(dir, e))?;
        }
        let conn = Connection::open(path).map_err(|e| AppError::Database(e.to_string()))?;
        Self::from_conn(conn)
    }

    pub fn memory() -> Result<Self, AppError> {
        Self::from_conn(Connection::open_in_memory().map_err(|e| AppError::Database(e.to_string()))?)
    }

    fn from_conn(conn: Connection) -> Result<Self, AppError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(|e| AppError::Database(e.to_string()))?;
        Self::in_savepoint(&conn, "create_tables", || Self::create_tables(&conn))?;
        Self::ensure_model_pricing_seeded_on_conn(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            log_count_cache: Arc::new(Mutex::new(None)),
        })
    }

    fn create_tables(conn: &Connection) -> Result<(), AppError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS providers (
                id TEXT NOT NULL,
                app_type TEXT NOT NULL,
                name TEXT NOT NULL,
                settings_config TEXT NOT NULL DEFAULT '{}',
                meta TEXT NOT NULL DEFAULT '{}',
                PRIMARY KEY (id, app_type)
            );
            CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT);
            CREATE TABLE IF NOT EXISTS proxy_request_logs (
                request_id TEXT PRIMARY KEY, provider_id TEXT NOT NULL, app_type TEXT NOT NULL, model TEXT NOT NULL,
                request_model TEXT,
                pricing_model TEXT,
                input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0, cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0,
                input_cost_usd TEXT NOT NULL DEFAULT '0', output_cost_usd TEXT NOT NULL DEFAULT '0',
                cache_read_cost_usd TEXT NOT NULL DEFAULT '0', cache_creation_cost_usd TEXT NOT NULL DEFAULT '0',
                total_cost_usd TEXT NOT NULL DEFAULT '0', latency_ms INTEGER NOT NULL, first_token_ms INTEGER,
                duration_ms INTEGER, status_code INTEGER NOT NULL, error_message TEXT, session_id TEXT,
                provider_type TEXT, is_streaming INTEGER NOT NULL DEFAULT 0,
                cost_multiplier TEXT NOT NULL DEFAULT '1.0', created_at INTEGER NOT NULL,
                data_source TEXT NOT NULL DEFAULT 'proxy'
            );
            CREATE INDEX IF NOT EXISTS idx_request_logs_provider ON proxy_request_logs(provider_id, app_type);
            CREATE INDEX IF NOT EXISTS idx_request_logs_created_at ON proxy_request_logs(created_at);
            CREATE INDEX IF NOT EXISTS idx_request_logs_model ON proxy_request_logs(model);
            CREATE INDEX IF NOT EXISTS idx_request_logs_session ON proxy_request_logs(session_id);
            CREATE INDEX IF NOT EXISTS idx_request_logs_status ON proxy_request_logs(status_code);
            CREATE INDEX IF NOT EXISTS idx_request_logs_app_created_at ON proxy_request_logs(app_type, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_request_logs_dedup_lookup_expr
                ON proxy_request_logs(app_type, COALESCE(data_source, 'proxy'), input_tokens,
                                      output_tokens, cache_read_tokens, created_at,
                                      cache_creation_tokens);
            CREATE TABLE IF NOT EXISTS model_pricing (
                model_id TEXT PRIMARY KEY, display_name TEXT NOT NULL,
                input_cost_per_million TEXT NOT NULL, output_cost_per_million TEXT NOT NULL,
                cache_read_cost_per_million TEXT NOT NULL DEFAULT '0',
                cache_creation_cost_per_million TEXT NOT NULL DEFAULT '0'
            );
            CREATE TABLE IF NOT EXISTS usage_daily_rollups (
                date TEXT NOT NULL,
                app_type TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                model TEXT NOT NULL,
                request_model TEXT NOT NULL DEFAULT '',
                pricing_model TEXT NOT NULL DEFAULT '',
                request_count INTEGER NOT NULL DEFAULT 0,
                success_count INTEGER NOT NULL DEFAULT 0,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0,
                total_cost_usd TEXT NOT NULL DEFAULT '0',
                avg_latency_ms INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (date, app_type, provider_id, model, request_model, pricing_model)
            );
            CREATE TABLE IF NOT EXISTS session_log_sync (
                file_path TEXT PRIMARY KEY,
                last_modified INTEGER NOT NULL,
                last_line_offset INTEGER NOT NULL DEFAULT 0,
                last_synced_at INTEGER NOT NULL,
                last_byte_offset INTEGER,
                last_tail_fingerprint INTEGER,
                parser_state TEXT
            );
            CREATE TABLE IF NOT EXISTS session_usage_dedup (
                data_source TEXT NOT NULL,
                request_id TEXT NOT NULL,
                semantic_id TEXT NOT NULL,
                has_entry_id INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (data_source, request_id)
            );
            CREATE INDEX IF NOT EXISTS idx_session_usage_dedup_semantic
                ON session_usage_dedup(data_source, semantic_id, has_entry_id);
            -- MCP / Skill 管理（移植自 cc-switch，列与 cc-switch 当前版本一致）
            CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, server_config TEXT NOT NULL,
                description TEXT, homepage TEXT, docs TEXT, tags TEXT NOT NULL DEFAULT '[]',
                enabled_claude BOOLEAN NOT NULL DEFAULT 0, enabled_codex BOOLEAN NOT NULL DEFAULT 0,
                enabled_gemini BOOLEAN NOT NULL DEFAULT 0, enabled_grokbuild BOOLEAN NOT NULL DEFAULT 0,
                enabled_opencode BOOLEAN NOT NULL DEFAULT 0, enabled_hermes BOOLEAN NOT NULL DEFAULT 0,
                enabled_mcode BOOLEAN NOT NULL DEFAULT 0, enabled_pi BOOLEAN NOT NULL DEFAULT 0,
                enabled_agy BOOLEAN NOT NULL DEFAULT 0, enabled_kimi BOOLEAN NOT NULL DEFAULT 0,
                enabled_omp BOOLEAN NOT NULL DEFAULT 0, enabled_dsh BOOLEAN NOT NULL DEFAULT 0,
                enabled_copilot BOOLEAN NOT NULL DEFAULT 0, enabled_workbuddy BOOLEAN NOT NULL DEFAULT 0,
                enabled_codebuddy BOOLEAN NOT NULL DEFAULT 0, enabled_zcode BOOLEAN NOT NULL DEFAULT 0,
                enabled_qoder BOOLEAN NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS skills (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT, directory TEXT NOT NULL,
                repo_owner TEXT, repo_name TEXT, repo_branch TEXT DEFAULT 'main', readme_url TEXT,
                enabled_claude BOOLEAN NOT NULL DEFAULT 0, enabled_codex BOOLEAN NOT NULL DEFAULT 0,
                enabled_gemini BOOLEAN NOT NULL DEFAULT 0, enabled_grokbuild BOOLEAN NOT NULL DEFAULT 0,
                enabled_opencode BOOLEAN NOT NULL DEFAULT 0, enabled_hermes BOOLEAN NOT NULL DEFAULT 0,
                enabled_mcode BOOLEAN NOT NULL DEFAULT 0, enabled_agy BOOLEAN NOT NULL DEFAULT 0,
                enabled_kimi BOOLEAN NOT NULL DEFAULT 0, enabled_dsh BOOLEAN NOT NULL DEFAULT 0,
                enabled_copilot BOOLEAN NOT NULL DEFAULT 0, enabled_workbuddy BOOLEAN NOT NULL DEFAULT 0,
                enabled_codebuddy BOOLEAN NOT NULL DEFAULT 0, enabled_zcode BOOLEAN NOT NULL DEFAULT 0,
                enabled_qoder BOOLEAN NOT NULL DEFAULT 0,
                installed_at INTEGER NOT NULL DEFAULT 0, content_hash TEXT,
                updated_at INTEGER NOT NULL DEFAULT 0, repo_host TEXT
            );
            CREATE TABLE IF NOT EXISTS skill_repos (
                owner TEXT NOT NULL, name TEXT NOT NULL, branch TEXT NOT NULL DEFAULT 'main',
                enabled BOOLEAN NOT NULL DEFAULT 1, host TEXT NOT NULL DEFAULT 'github.com',
                PRIMARY KEY (owner, name)
            );",
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 在 SAVEPOINT 里执行一组写入：成功 RELEASE，失败 ROLLBACK TO 再 RELEASE。
    pub(crate) fn in_savepoint<T>(
        conn: &Connection,
        name: &str,
        f: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        conn.execute_batch(&format!("SAVEPOINT {name};"))
            .map_err(|e| AppError::Database(format!("开启 savepoint {name} 失败: {e}")))?;
        match f() {
            Ok(value) => {
                conn.execute_batch(&format!("RELEASE {name};"))
                    .map_err(|e| AppError::Database(format!("提交 savepoint {name} 失败: {e}")))?;
                Ok(value)
            }
            Err(err) => {
                let _ = conn.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name};"));
                Err(err)
            }
        }
    }

    /// 重建 Codex 用量前的备份：复制一份到数据目录 `backups/usage-<时间>.db`
    pub(crate) fn backup_database_file(&self) -> Result<Option<PathBuf>, AppError> {
        let conn = lock_conn!(self.conn);
        let dir = get_app_config_dir().join("backups");
        std::fs::create_dir_all(&dir).map_err(|e| AppError::io(&dir, e))?;
        let path = dir.join(format!("usage-{}.db", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let mut dest = Connection::open(&path).map_err(|e| AppError::Database(e.to_string()))?;
        rusqlite::backup::Backup::new(&conn, &mut dest)
            .and_then(|b| b.run_to_completion(256, std::time::Duration::from_millis(0), None))
            .map_err(|e| AppError::Database(format!("备份用量库失败: {e}")))?;
        Ok(Some(path))
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);
        match conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0)) {
            Ok(value) => Ok(Some(value)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    pub fn get_bool_flag(&self, key: &str) -> Result<bool, AppError> {
        Ok(matches!(self.get_setting(key)?.as_deref(), Some("true") | Some("1")))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params![key, value],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}
