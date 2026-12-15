//! MCP / Skill 管理的 Tauri 命令（移植自 cc-switch `commands/mcp.rs`、`commands/skill.rs`，MIT）
pub mod mcp;
pub mod skill;

/// 要等数据库连接锁的命令放到阻塞线程池里跑，免得卡住主线程（同 cc-switch `commands/mod.rs`）
async fn run_db_task<T, E, F>(
    state: &tauri::State<'_, crate::store::AppState>,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    E: Into<String> + Send + 'static,
    F: FnOnce(&crate::store::AppState) -> Result<T, E> + Send + 'static,
{
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || task(&state))
        .await
        .map_err(|error| format!("数据库任务失败: {error}"))?
        .map_err(Into::into)
}

/// 开发用（devbridge）：浏览器预览里调用 MCP / Skill 命令。不认识的命令返回 None。
pub fn devbridge_dispatch(cmd: &str, args: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    use crate::app_config::{AppType, McpServer};
    use crate::services::{McpService, SkillService};
    use serde_json::{json, Value};
    use std::str::FromStr;
    use std::sync::{Arc, LazyLock};

    static STATE: LazyLock<Result<crate::store::AppState, String>> = LazyLock::new(|| {
        let db = crate::database::global().map_err(|e| e.to_string())?;
        let _ = db.init_default_skill_repos();
        Ok(crate::store::AppState::new(db))
    });
    static SKILLS: LazyLock<Arc<SkillService>> = LazyLock::new(|| Arc::new(SkillService::new()));
    static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime")
    });

    fn s(args: &Value, key: &str) -> String {
        args[key].as_str().unwrap_or_default().to_string()
    }
    fn to<T: serde::Serialize, E: ToString>(r: Result<T, E>) -> Result<Value, String> {
        r.map(|v| serde_json::to_value(v).unwrap_or(Value::Null)).map_err(|e| e.to_string())
    }
    fn de<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
        serde_json::from_value(args[key].clone()).map_err(|e| e.to_string())
    }

    let state = match STATE.as_ref() {
        Ok(state) => state,
        Err(e) => return Some(Err(e.clone())),
    };
    let db = &state.db;
    let result = match cmd {
        "get_mcp_servers" => to(McpService::get_all_servers(state)),
        "get_unreadable_mcp_servers" => to(McpService::list_unreadable(state)),
        "upsert_mcp_server" => de::<McpServer>(args, "server").and_then(|server| to(McpService::upsert_server(state, server))),
        "delete_mcp_server" => to(McpService::delete_server(state, &s(args, "id"))),
        "toggle_mcp_app" => (|| {
            let app = AppType::from_str(&s(args, "app")).map_err(|e| e.to_string())?;
            let enabled = args["enabled"].as_bool().unwrap_or(false);
            to(RT.block_on(McpService::toggle_app_locked(state, &s(args, "serverId"), app, enabled)))
        })(),
        "import_mcp_from_apps" => to(McpService::import_from_all_apps(state)),
        "resync_mcp_to_apps" => (|| {
            let apps: Option<Vec<String>> = de(args, "apps").unwrap_or(None);
            let targets = McpService::resync_targets(apps.as_deref()).map_err(|e| e.to_string())?;
            to::<_, String>(Ok(targets.iter().map(|app| McpService::resync_app(state, app)).collect::<Vec<_>>()))
        })(),
        "start_mcp_connectivity_checks" => Ok(json!("devbridge")),
        "cancel_mcp_connectivity_checks" => Ok(Value::Null),
        "get_installed_skills" => to(SkillService::get_all_installed(db)),
        "refresh_local_skill_metadata" => to(SkillService::refresh_local_skill_metadata(db)),
        "get_skill_backups" => to(SkillService::list_backups()),
        "scan_unmanaged_skills" => to(SkillService::scan_unmanaged(db)),
        "import_skills_from_apps" => de(args, "imports").and_then(|imports| to(SkillService::import_from_apps(db, imports))),
        "toggle_skill_app" => (|| {
            let app = AppType::from_str(&s(args, "app")).map_err(|e| e.to_string())?;
            SkillService::toggle_app(db, &s(args, "id"), &app, args["enabled"].as_bool().unwrap_or(false))
                .map_err(|e| e.to_string())?;
            Ok(json!(true))
        })(),
        "uninstall_skill_unified" => to(SkillService::uninstall(db, &s(args, "id"))),
        "install_skill_unified" => (|| {
            let app = AppType::from_str(&s(args, "currentApp")).map_err(|e| e.to_string())?;
            let skill = de(args, "skill")?;
            to(RT.block_on(SKILLS.install(db, &skill, &app)))
        })(),
        "discover_available_skills" => to(RT.block_on(
            SKILLS.discover_available_for_db(db, args["forceRefresh"].as_bool().unwrap_or(false)),
        )),
        "check_skill_updates" => to(RT.block_on(SKILLS.check_updates_report(db))),
        "resync_skills_to_apps" => to::<_, String>(Ok(SkillService::resync_all_apps(db))),
        "search_skills_sh" => to(RT.block_on(SkillService::search_skills_sh(
            &s(args, "query"),
            args["limit"].as_u64().unwrap_or(20) as usize,
            args["offset"].as_u64().unwrap_or(0) as usize,
        ))),
        "get_skill_repos" => to(db.get_skill_repos()),
        "get_skill_repo_tokens" => to(SKILLS.repo_token_list()),
        "get_cc_switch_skills_dir" => Ok(json!(crate::config::get_app_config_dir().join("skills").to_string_lossy())),
        "get_skill_settings" => Ok(skill::get_skill_settings()),
        _ => return None,
    };
    Some(result)
}
