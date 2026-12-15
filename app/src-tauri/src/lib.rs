//! 智忆 Mnemo 桌面端。
pub mod agent_memory;
pub mod data_store;
pub mod diag_log;
pub mod memory;
pub mod retrieval;
mod agy_config;
// MCP / Skill 管理（移植自 cc-switch，MIT）
#[allow(dead_code)]
mod app_config;
#[allow(dead_code)]
mod ccx;
#[allow(dead_code)]
mod claude_mcp;
#[allow(dead_code)]
mod codebuddy_config;
#[allow(dead_code)]
mod copilot_config;
pub mod ext_commands;
#[allow(dead_code)]
mod gemini_config;
#[allow(dead_code)]
mod gemini_mcp;
#[allow(dead_code)]
mod grok_config;
mod host_open;
#[allow(dead_code)]
mod jsonc_document;
#[allow(dead_code)]
mod kimi_config;
mod login_shell;
#[allow(dead_code)]
mod mcode_config;
#[allow(dead_code)]
mod mcp;
#[allow(dead_code)]
mod omp_config;
#[allow(dead_code)]
mod pi_config;
mod store;
#[allow(dead_code)]
mod zcode_config;
mod codex_config;
#[allow(dead_code)] // 部分函数只在其他 Agent 中使用
mod codex_rollout_file;
#[allow(dead_code)] // 部分函数只在其他 Agent 中使用
mod codex_state_db;
mod commands;
#[allow(dead_code)] // 部分函数只给其他入口用
pub mod database;
#[allow(dead_code)]
mod proxy;
#[allow(dead_code)]
pub mod services;
pub mod usage_commands;
mod usage_events;
#[allow(dead_code)] // 部分函数只在其他 Agent 中使用
mod config;
mod dsh_config;
mod hermes_config;
mod openclaw_config;
mod agent_dirs;
mod kimi_session;
mod qoder_config;
mod qwenwork_config;
mod opencode_config;
mod workbuddy_config;
#[allow(dead_code)] // 部分函数只在其他 Agent 中使用
mod error;
#[allow(dead_code)] // 移植的上游代码，保持原样
pub mod session_manager;
pub mod settings;
mod shell;
#[allow(dead_code)] // 部分函数只在其他 Agent 中使用
mod sync_utils;
pub mod workspace;

/// 开发用（devbridge）：设置页的数据
pub fn settings_payload_json() -> serde_json::Value {
    serde_json::to_value(commands::settings_payload()).unwrap_or_default()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    diag_log::init("mnemo");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            #[cfg(target_os = "windows")]
            app.remove_menu()?;
            shell::setup_tray(app.handle())?;
            shell::remember_app(app.handle());
            // ⌘Q：按一次只提示，连按两次或长按才退出（⌘W 仍是系统原生的关闭窗口）
            shell::install_quit_guard(app.handle());
            // 用量统计：新用量写入时通知前端刷新；启动时补算费用并同步一次会话日志，之后每 10 分钟兜底一次
            usage_events::init(app.handle().clone());
            usage_commands::start_background_sync();
            // 检索：定时增量同步 + 按设置开启 HTTP 方式的 MCP 服务
            let handle = app.handle().clone();
            retrieval::service::start(Some(std::sync::Arc::new(move |status| {
                use tauri::Emitter;
                let _ = handle.emit("retrieval-sync-status", status);
            })));
            // 记忆：Vault 双向同步、导入原生记忆、增量提取每日笔记、闲时 Dreaming、REST API
            memory::start_background();
            // MCP / Skill 管理（移植自 cc-switch）：数据存在用量库里，首次启动写入默认 Skill 仓库
            {
                use tauri::Manager;
                let db = database::global().map_err(|e| e.to_string())?;
                match db.init_default_skill_repos() {
                    Ok(count) if count > 0 => log::info!("已写入 {count} 个默认 Skill 仓库"),
                    Ok(_) => {}
                    Err(e) => log::warn!("写入默认 Skill 仓库失败: {e}"),
                }
                app.manage(store::AppState::new(db));
                app.manage(ext_commands::skill::SkillServiceState(std::sync::Arc::new(
                    services::SkillService::new(),
                )));
            }
            Ok(())
        })
        .menu(shell::app_menu)
        .on_menu_event(shell::on_menu_event)
        .on_window_event(shell::on_window_event)
        .invoke_handler(tauri::generate_handler![
            shell::quit_application,
            commands::list_sessions,
            commands::get_session_block_content,
            commands::get_session_image,
            commands::reveal_session_path,
            commands::export_session_markdown,
            commands::export_session_raw,
            commands::sync_session_index,
            commands::search_session_content,
            commands::get_session_messages,
            commands::stream_session_messages,
            commands::launch_session_terminal,
            commands::open_external,
            commands::copy_text_to_clipboard,
            usage_commands::get_session_usage_summary,
            usage_commands::get_usage_summary,
            usage_commands::get_usage_summary_by_app,
            usage_commands::get_usage_trends,
            usage_commands::get_usage_first_date,
            usage_commands::get_provider_stats,
            usage_commands::get_model_stats,
            usage_commands::get_request_logs,
            usage_commands::get_request_detail,
            usage_commands::get_model_pricing,
            usage_commands::update_model_pricing,
            usage_commands::update_model_pricing_batch,
            usage_commands::get_models_dev_sync_config,
            usage_commands::save_models_dev_sync_config,
            usage_commands::record_models_dev_sync_result,
            usage_commands::fetch_models_dev,
            usage_commands::delete_model_pricing,
            usage_commands::sync_session_usage,
            usage_commands::get_session_usage_last_sync,
            usage_commands::rebuild_codex_usage,
            usage_commands::fetch_exchange_rates,
            commands::get_app_settings,
            commands::save_app_settings,
            commands::pick_directory,
            commands::list_agent_memories,
            commands::read_agent_memory,
            commands::retrieval_call,
            commands::memory_call,
            commands::data_call,
            commands::reveal_data_path,
            // MCP 管理（移植自 cc-switch）
            ext_commands::mcp::start_mcp_connectivity_checks,
            ext_commands::mcp::cancel_mcp_connectivity_checks,
            ext_commands::mcp::get_mcp_servers,
            ext_commands::mcp::get_unreadable_mcp_servers,
            ext_commands::mcp::upsert_mcp_server,
            ext_commands::mcp::delete_mcp_server,
            ext_commands::mcp::toggle_mcp_app,
            ext_commands::mcp::import_mcp_from_apps,
            ext_commands::mcp::resync_mcp_to_apps,
            // Skill 管理（移植自 cc-switch）
            ext_commands::skill::get_installed_skills,
            ext_commands::skill::refresh_local_skill_metadata,
            ext_commands::skill::get_skill_backups,
            ext_commands::skill::delete_skill_backup,
            ext_commands::skill::install_skill_unified,
            ext_commands::skill::uninstall_skill_unified,
            ext_commands::skill::restore_skill_backup,
            ext_commands::skill::toggle_skill_app,
            ext_commands::skill::scan_unmanaged_skills,
            ext_commands::skill::import_skills_from_apps,
            ext_commands::skill::discover_available_skills,
            ext_commands::skill::discover_repo_skills,
            ext_commands::skill::check_skill_updates,
            ext_commands::skill::resync_skills_to_apps,
            ext_commands::skill::update_skill,
            ext_commands::skill::migrate_skill_storage,
            ext_commands::skill::get_cc_switch_skills_dir,
            ext_commands::skill::open_cc_switch_skills_dir,
            ext_commands::skill::open_skill_dir,
            ext_commands::skill::search_skills_sh,
            ext_commands::skill::get_skill_repos,
            ext_commands::skill::add_skill_repo,
            ext_commands::skill::remove_skill_repo,
            ext_commands::skill::get_skill_repo_tokens,
            ext_commands::skill::set_skill_repo_token,
            ext_commands::skill::delete_skill_repo_token,
            ext_commands::skill::install_skills_from_zip,
            ext_commands::skill::get_skill_settings,
            ext_commands::skill::set_skill_sync_method,
            commands::restart_app,
        ])
        .build(tauri::generate_context!())
        .expect("智忆启动失败")
        .run(|app, event| {
            // macOS：窗口最小化到托盘后，点 Dock 图标重新打开
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                shell::show_main(app);
            }
            let _ = (app, event);
        });
}
