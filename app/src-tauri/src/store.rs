//! MCP / Skill 命令共用的状态（移植自 cc-switch `store.rs`，只保留数据库和按应用的切换锁）。
use crate::database::Database;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 按应用串行化写配置的锁（cc-switch 里挂在 `ProxyService` 上，这里沿用同一个字段名）
#[derive(Clone, Default)]
pub struct SwitchLocks {
    locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl SwitchLocks {
    pub(crate) async fn lock_switch_for_app(&self, app_type: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(app_type.to_string()).or_default().clone()
        };
        lock.lock_owned().await
    }
}

/// 全局应用状态
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub proxy_service: SwitchLocks,
}

impl AppState {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db, proxy_service: SwitchLocks::default() }
    }
}
