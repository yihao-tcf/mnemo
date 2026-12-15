//! 用量统计命令（移植自 cc-switch，MIT）。用全局用量库 `database::global()`，同时给 devbridge 提供 `dispatch`。

use crate::error::AppError;
use crate::services::model_pricing::{ModelPricingInfo, ModelsDevSyncConfig, ModelsDevSyncState};
use crate::services::usage_stats::*;

/// 数据库操作放到阻塞线程池里跑：同步命令在 Tauri 2 里跑在主线程上。
/// 不仅聚合扫描会卡窗口，启动定价同步等小查询等待会话同步持有的锁时也会。
async fn run_db_query<T, F>(query: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&crate::database::Database) -> Result<T, AppError> + Send + 'static,
{
    let db = crate::database::global()?;
    tauri::async_runtime::spawn_blocking(move || query(&db))
        .await
        .map_err(|error| AppError::Message(format!("用量查询任务失败: {error}")))?
}

#[tauri::command]
pub async fn get_usage_summary(
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<UsageSummary, AppError> {
    run_db_query(move |db| {
        db.get_usage_summary(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

/// 获取按 app_type 拆分的使用量汇总
#[tauri::command]
pub async fn get_usage_summary_by_app(
    start_date: Option<i64>,
    end_date: Option<i64>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<UsageSummaryByApp>, AppError> {
    run_db_query(move |db| {
        db.get_usage_summary_by_app(
            start_date,
            end_date,
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_usage_trends(
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<DailyStats>, AppError> {
    run_db_query(move |db| {
        db.get_daily_trends(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

/// 单个会话的用量汇总（会话阅读页头部）：按会话 ID 查用量库，只数会话日志导入的行。
#[tauri::command]
pub async fn get_session_usage_summary(app_type: String, session_id: String) -> Result<UsageSummary, AppError> {
    run_db_query(move |db| db.get_session_usage_summary(&app_type, &session_id)).await
}

/// 获取最早有用量记录的日期（本地 `YYYY-MM-DD`），没有记录时为 null
#[tauri::command]
pub async fn get_usage_first_date(
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Option<String>, AppError> {
    run_db_query(move |db| {
        db.get_first_usage_date(
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_provider_stats(
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ProviderStats>, AppError> {
    run_db_query(move |db| {
        db.get_provider_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_model_stats(
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ModelStats>, AppError> {
    run_db_query(move |db| {
        db.get_model_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_request_logs(
    filters: LogFilters,
    page: u32,
    page_size: u32,
) -> Result<PaginatedLogs, AppError> {
    run_db_query(move |db| {
        db.get_request_logs(&filters, page, page_size)
    })
    .await
}

#[tauri::command]
pub async fn get_request_detail(
    request_id: String,
) -> Result<Option<RequestLogDetail>, AppError> {
    run_db_query(move |db| db.get_request_detail(&request_id)).await
}

#[tauri::command]
pub async fn get_model_pricing(
) -> Result<Vec<ModelPricingInfo>, AppError> {
    run_db_query(get_model_pricing_blocking).await
}

fn get_model_pricing_blocking(
    db: &crate::database::Database,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    log::info!("获取模型定价列表");
    db.ensure_model_pricing_seeded()?;
    crate::services::model_pricing::sync_local_model_pricing(db)?;

    let conn = crate::database::lock_conn!(db.conn);

    // 检查表是否存在
    let table_exists: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='model_pricing'",
            [],
            |row| row.get::<_, i64>(0).map(|count| count > 0),
        )
        .unwrap_or(false);

    if !table_exists {
        log::error!("model_pricing 表不存在,可能需要重启应用以触发数据库迁移");
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(
        "SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         ORDER BY display_name",
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(ModelPricingInfo {
            model_id: row.get(0)?,
            display_name: row.get(1)?,
            input_cost_per_million: row.get(2)?,
            output_cost_per_million: row.get(3)?,
            cache_read_cost_per_million: row.get(4)?,
            cache_creation_cost_per_million: row.get(5)?,
        })
    })?;

    let mut pricing = Vec::new();
    for row in rows {
        pricing.push(row?);
    }

    log::info!("成功获取 {} 条模型定价数据", pricing.len());
    Ok(pricing)
}

#[tauri::command]
pub async fn update_model_pricing(
    model_id: String,
    display_name: String,
    input_cost: String,
    output_cost: String,
    cache_read_cost: String,
    cache_creation_cost: String,
) -> Result<(), AppError> {
    run_db_query(move |db| {
        crate::services::model_pricing::update_model_pricing(
            db,
            ModelPricingInfo {
                model_id,
                display_name,
                input_cost_per_million: input_cost,
                output_cost_per_million: output_cost,
                cache_read_cost_per_million: cache_read_cost,
                cache_creation_cost_per_million: cache_creation_cost,
            },
        )?;
        Ok(())
    })
    .await
}

/// 批量更新模型定价（models.dev 自动同步仅触发一次历史成本回填）
#[tauri::command]
pub async fn update_model_pricing_batch(
    entries: Vec<ModelPricingInfo>,
) -> Result<usize, AppError> {
    run_db_query(move |db| {
        crate::services::model_pricing::update_model_pricing_batch(db, entries)
    })
    .await
}

#[tauri::command]
pub async fn get_models_dev_sync_config(
) -> Result<ModelsDevSyncState, AppError> {
    run_db_query(
        crate::services::model_pricing::get_models_dev_sync_state,
    )
    .await
}

#[tauri::command]
pub async fn save_models_dev_sync_config(
    config: ModelsDevSyncConfig,
) -> Result<(), AppError> {
    run_db_query(move |db| {
        crate::services::model_pricing::save_models_dev_sync_config(db, config)
    })
    .await
}

#[tauri::command]
pub async fn record_models_dev_sync_result(
    synced_at: Option<i64>,
    error: Option<String>,
) -> Result<(), AppError> {
    run_db_query(move |db| {
        crate::services::model_pricing::record_models_dev_sync_result(db, synced_at, error)
    })
    .await
}

/// 拉取 models.dev 数据，走后端代理感知 HTTP 客户端，避免 WebView 直连在代理环境下超时
#[tauri::command]
pub async fn fetch_models_dev() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(crate::services::model_pricing::fetch_models_dev)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn delete_model_pricing(
    model_id: String,
) -> Result<(), AppError> {
    run_db_query(move |db| {
        crate::services::model_pricing::delete_model_pricing(db, &model_id)?;
        log::info!("已删除模型定价: {model_id}");
        Ok(())
    })
    .await
}

/// 手动触发会话日志同步
#[tauri::command]
pub async fn sync_session_usage(
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    let db = crate::database::global()?;
    let _guard = crate::services::session_usage::session_sync_mutex()
        .lock()
        .await;
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::session_usage::sync_all_unlocked(&db)
    })
    .await
    .map_err(|error| AppError::Message(format!("会话用量同步任务失败: {error}")))
}

/// 会话日志扫描（后台定时或手动同步）最近一次完成的时间，毫秒时间戳；
/// 本次启动后还没扫过时为 `null`。
#[tauri::command]
pub fn get_session_usage_last_sync() -> Option<i64> {
    crate::services::session_usage::last_sync_completed_at()
}

/// Codex reset 成功后，无论重导是否导入新行或返回错误，都必须通知前端刷新。
/// 调用方应只在 reset 成功后调用，避免把未发生的数据变更误报为重建完成。
fn finish_codex_rebuild(
    result: Result<crate::services::session_usage::SessionSyncResult, AppError>,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    crate::usage_events::notify_log_recorded();
    result
}

/// 备份数据库后，仅重建 Codex session 用量。锁覆盖 backup → reset → import
/// 整个序列，避免后台同步在清理和重导之间插入数据。
#[tauri::command]
pub async fn rebuild_codex_usage(
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    let db = crate::database::global()?;
    let _guard = crate::services::session_usage::session_sync_mutex()
        .lock()
        .await;
    tauri::async_runtime::spawn_blocking(move || {
        db.backup_database_file()?;
        db.reset_codex_usage()?;
        let result = crate::services::session_usage_codex::sync_codex_usage(&db);
        finish_codex_rebuild(result)
    })
    .await
    .map_err(|error| AppError::Message(format!("Codex 用量重建任务失败: {error}")))?
}

/// 取 USD 对各显示币种的汇率：主源 open.er-api.com，失败退 floatrates.com。
/// 只用于金额换算显示；失败时前端保留上次缓存或手填的汇率。
#[tauri::command]
pub async fn fetch_exchange_rates(
) -> Result<crate::services::exchange_rates::FetchedExchangeRates, AppError> {
    tauri::async_runtime::spawn_blocking(crate::services::exchange_rates::fetch_usd_rates)
        .await
        .map_err(|error| AppError::Message(format!("获取汇率任务失败: {error}")))?
}


// ─── 会话用量 ──────────────────────────────────────────────────────────────

/// 后台会话用量同步：启动时补算缺失费用并同步一次，之后每 10 分钟兜底一次
/// （防 Agent 清理旧会话文件前漏导入）；用量面板打开时由前端按所选间隔加扫。
pub fn start_background_sync() {
    const SESSION_SYNC_INTERVAL_SECS: u64 = 10 * 60;

    async fn run_session_sync(backfill: bool) {
        // 手动扫描模式下跳过定时扫描；启动首轮仍补算费用
        if !backfill && !crate::settings::get_settings().session_auto_sync_enabled {
            return;
        }
        let Ok(db) = crate::database::global() else {
            log::warn!("用量库打开失败，跳过会话用量同步");
            return;
        };
        let _guard = crate::services::session_usage::session_sync_mutex().lock().await;
        let task = tauri::async_runtime::spawn_blocking(move || {
            if backfill {
                if let Err(error) = db.backfill_missing_usage_costs() {
                    log::warn!("Usage cost startup backfill failed: {error}");
                }
            }
            if !crate::settings::get_settings().session_auto_sync_enabled {
                return crate::services::session_usage::SessionSyncResult::default();
            }
            crate::services::session_usage::sync_all_unlocked(&db)
        });
        match task.await {
            Ok(result) if !result.errors.is_empty() => {
                log::warn!("Session usage sync completed with {} error(s): {:?}", result.errors.len(), result.errors);
            }
            Ok(_) => {}
            Err(error) => log::warn!("Session usage blocking task failed: {error}"),
        }
    }

    tauri::async_runtime::spawn(async move {
        run_session_sync(true).await;
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(SESSION_SYNC_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            run_session_sync(false).await;
        }
    });
}

/// 开发用（devbridge，浏览器预览）：按命令名调用，参数是前端 invoke 的 camelCase 对象
pub fn dispatch(cmd: &str, args: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    use serde_json::{to_value, Value};
    let s = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
    let i = |key: &str| args.get(key).and_then(Value::as_i64);
    let db = || crate::database::global().map_err(|e| e.to_string());
    fn out<T: serde::Serialize>(r: Result<T, AppError>) -> Result<Value, String> {
        r.map(|v| to_value(v).unwrap_or(Value::Null)).map_err(|e| e.to_string())
    }
    let result = match cmd {
        "get_usage_summary" => db().and_then(|db| {
            out(db.get_usage_summary(i("startDate"), i("endDate"), s("appType").as_deref(), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_session_usage_summary" => db().and_then(|db| {
            out(db.get_session_usage_summary(&s("appType").unwrap_or_default(), &s("sessionId").unwrap_or_default()))
        }),
        "get_usage_summary_by_app" => db().and_then(|db| {
            out(db.get_usage_summary_by_app(i("startDate"), i("endDate"), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_usage_trends" => db().and_then(|db| {
            out(db.get_daily_trends(i("startDate"), i("endDate"), s("appType").as_deref(), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_usage_first_date" => db().and_then(|db| {
            out(db.get_first_usage_date(s("appType").as_deref(), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_provider_stats" => db().and_then(|db| {
            out(db.get_provider_stats(i("startDate"), i("endDate"), s("appType").as_deref(), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_model_stats" => db().and_then(|db| {
            out(db.get_model_stats(i("startDate"), i("endDate"), s("appType").as_deref(), s("providerName").as_deref(), s("model").as_deref()))
        }),
        "get_request_logs" => db().and_then(|db| {
            let filters: LogFilters = serde_json::from_value(args["filters"].clone()).map_err(|e| e.to_string())?;
            out(db.get_request_logs(&filters, i("page").unwrap_or(0) as u32, i("pageSize").unwrap_or(20) as u32))
        }),
        "get_request_detail" => db().and_then(|db| out(db.get_request_detail(&s("requestId").unwrap_or_default()))),
        "get_model_pricing" => db().and_then(|db| out(get_model_pricing_blocking(&db))),
        "update_model_pricing" => db().and_then(|db| {
            out(crate::services::model_pricing::update_model_pricing(
                &db,
                ModelPricingInfo {
                    model_id: s("modelId").unwrap_or_default(),
                    display_name: s("displayName").unwrap_or_default(),
                    input_cost_per_million: s("inputCost").unwrap_or_default(),
                    output_cost_per_million: s("outputCost").unwrap_or_default(),
                    cache_read_cost_per_million: s("cacheReadCost").unwrap_or_default(),
                    cache_creation_cost_per_million: s("cacheCreationCost").unwrap_or_default(),
                },
            ))
        }),
        "update_model_pricing_batch" => db().and_then(|db| {
            let entries: Vec<ModelPricingInfo> = serde_json::from_value(args["entries"].clone()).map_err(|e| e.to_string())?;
            out(crate::services::model_pricing::update_model_pricing_batch(&db, entries))
        }),
        "get_models_dev_sync_config" => db().and_then(|db| out(crate::services::model_pricing::get_models_dev_sync_state(&db))),
        "save_models_dev_sync_config" => db().and_then(|db| {
            let config: ModelsDevSyncConfig = serde_json::from_value(args["config"].clone()).map_err(|e| e.to_string())?;
            out(crate::services::model_pricing::save_models_dev_sync_config(&db, config))
        }),
        "record_models_dev_sync_result" => db().and_then(|db| {
            out(crate::services::model_pricing::record_models_dev_sync_result(&db, i("syncedAt"), s("error")))
        }),
        "fetch_models_dev" => crate::services::model_pricing::fetch_models_dev().map(Value::String),
        "delete_model_pricing" => {
            db().and_then(|db| out(crate::services::model_pricing::delete_model_pricing(&db, &s("modelId").unwrap_or_default())))
        }
        "sync_session_usage" => db().and_then(|db| Ok(to_value(crate::services::session_usage::sync_all_unlocked(&db)).unwrap_or(Value::Null))),
        "get_session_usage_last_sync" => Ok(to_value(get_session_usage_last_sync()).unwrap_or(Value::Null)),
        "rebuild_codex_usage" => db().and_then(|db| {
            out((|| {
                db.backup_database_file()?;
                db.reset_codex_usage()?;
                crate::services::session_usage_codex::sync_codex_usage(&db)
            })())
        }),
        "fetch_exchange_rates" => out(crate::services::exchange_rates::fetch_usd_rates()),
        _ => return None,
    };
    Some(result)
}
