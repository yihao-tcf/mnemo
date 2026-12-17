//! 前端可调用的命令。只读：不提供删除会话等修改原始记录的操作。
#![allow(non_snake_case)]

use serde::Serialize;
use std::collections::HashMap;
use tauri::ipc::{Channel, IpcResponse, InvokeResponseBody, Response};
use tauri::Emitter;
use tauri_plugin_dialog::DialogExt;

use crate::session_manager;
use crate::session_manager::content::{self, BlockContent};
use crate::session_manager::cache::chunk_ranges;
use crate::session_manager::model::{ContentRef, ImageRef, TranscriptChunk};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionList {
    sessions: Vec<session_manager::SessionMeta>,
    /// 工作目录 → 项目归属
    workspaces: HashMap<String, crate::workspace::WorkspaceInfo>,
}

/// 扫描三类 Agent 的全部会话（按最后活跃时间倒序），并解析各工作目录所属项目
#[tauri::command]
pub async fn list_sessions() -> Result<SessionList, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let sessions = session_manager::scan_sessions();
        let workspaces = crate::workspace::resolve_all(
            sessions.iter().filter_map(|session| session.project_dir.clone()),
        );
        SessionList { sessions, workspaces }
    })
    .await
    .map_err(|e| format!("扫描会话失败: {e}"))
}

/// 按 [`ContentRef`] 取工具输出、参数、思考、diff 的全文，按字符分页
#[tauri::command]
pub async fn get_session_block_content(
    providerId: String,
    sourcePath: String,
    contentRef: ContentRef,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<BlockContent, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let source = content::validate_source(&providerId, &sourcePath)?;
        let full = content::resolve_content_ref(&source, &contentRef)?;
        Ok(content::paginate(&full, offset, limit))
    })
    .await
    .map_err(|e| format!("读取全文失败: {e}"))?
}

/// 读取会话里的图片原始字节，前端按 `ImageRef.mediaType` 生成 Blob URL
#[tauri::command]
pub async fn get_session_image(
    providerId: String,
    sourcePath: String,
    image: ImageRef,
) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let source = content::validate_source(&providerId, &sourcePath)?;
        content::load_image(&source, &image).map(Response::new)
    })
    .await
    .map_err(|e| format!("读取图片失败: {e}"))?
}

/// 在文件管理器中显示会话文件
#[tauri::command]
pub async fn reveal_session_path(path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = content::resolve_reveal_path(&path)?;
        tauri_plugin_opener::reveal_item_in_dir(&path)
            .map_err(|_| "无法在文件管理器中显示该路径".to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| format!("打开文件管理器失败: {e}"))?
}

/// 弹出保存对话框，返回用户选的路径；取消时返回 None
fn pick_save_path<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    default_name: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Result<Option<std::path::PathBuf>, String> {
    let picked = app
        .dialog()
        .file()
        .add_filter(filter_name, extensions)
        .set_file_name(default_name)
        .blocking_save_file();
    match picked {
        None => Ok(None),
        Some(path) => path
            .into_path()
            .map(Some)
            .map_err(|e| format!("无效的保存路径: {e}")),
    }
}

/// 把前端生成的 Markdown 保存到用户在对话框里选的位置。前端不能指定任意写入路径。
#[tauri::command]
pub async fn export_session_markdown<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    defaultName: String,
    content: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = pick_save_path(&app, &defaultName, "Markdown", &["md"])? else {
            return Ok(None);
        };
        crate::config::atomic_write(&path, content.as_bytes()).map_err(|e| e.to_string())?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| format!("导出失败: {e}"))?
}

/// 下载原始记录：把校验过的会话源文件原样复制到用户选的位置（不修改原件）
#[tauri::command]
pub async fn export_session_raw<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    providerId: String,
    sourcePath: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let source = content::validate_source(&providerId, &sourcePath)?;
        let original = std::path::PathBuf::from(source.load_path());
        if !original.is_file() {
            return Err("该会话的原始记录不是单个文件，暂不支持下载".to_string());
        }
        let file_name = original
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "session.jsonl".to_string());
        let extension = original
            .extension()
            .map(|ext| ext.to_string_lossy().into_owned())
            .unwrap_or_else(|| "jsonl".to_string());
        let Some(path) = pick_save_path(&app, &file_name, "原始记录", &[extension.as_str()])? else {
            return Ok(None);
        };
        std::fs::copy(&original, &path).map_err(|e| format!("复制原始记录失败: {e}"))?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| format!("下载失败: {e}"))?
}

/// 在后台同步会话全文索引，进度通过 `session-index-status` 事件推送
#[tauri::command]
pub async fn sync_session_index<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<session_manager::search::IndexStatus, String> {
    Ok(session_manager::search::start_sync(move |status| {
        let _ = app.emit("session-index-status", status);
    }))
}

/// 在消息正文里搜索，按会话聚合
#[tauri::command]
pub async fn search_session_content(
    query: String,
    providerIds: Option<Vec<String>>,
    limit: Option<usize>,
) -> Result<session_manager::search::ContentSearchResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        session_manager::search::search(
            &query,
            providerIds,
            limit.unwrap_or(session_manager::search::DEFAULT_LIMIT),
        )
    })
    .await
    .map_err(|e| format!("检索失败: {e}"))
}

/// 一次性返回全部消息（「复制整段」等一次性场景用）。走解析缓存。
#[tauri::command]
pub async fn get_session_messages(
    providerId: String,
    sourcePath: String,
) -> Result<InvokeResponseBody, String> {
    tauri::async_runtime::spawn_blocking(move || {
        session_manager::load_transcript(&providerId, &sourcePath).and_then(|loaded| {
            (&loaded.transcript.messages)
                .body()
                .map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| format!("读取会话失败: {e}"))?
}

/// 分块流式读取会话：依次发送 `Header` → 若干 `Messages` → `Done`；
/// 读取失败时先发一个 `Error` 包，再以同样的文案返回 `Err`。
#[tauri::command]
pub async fn stream_session_messages(
    providerId: String,
    sourcePath: String,
    onChunk: Channel,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let send = |chunk: TranscriptChunk<'_>| {
            let body = chunk
                .body()
                .map_err(|e| format!("序列化会话分块失败: {e}"))?;
            onChunk
                .send(body)
                .map_err(|e| format!("发送会话分块失败: {e}"))
        };
        let loaded = match session_manager::load_transcript(&providerId, &sourcePath) {
            Ok(loaded) => loaded,
            Err(message) => {
                let _ = send(TranscriptChunk::Error { message: &message });
                return Err(message);
            }
        };
        let transcript = loaded.transcript;
        send(TranscriptChunk::Header {
            total: transcript.messages.len(),
            turns: &transcript.turns,
            cached: loaded.cached,
            parse_ms: loaded.parse_ms,
        })?;
        for (start, end) in chunk_ranges(&transcript.message_bytes) {
            send(TranscriptChunk::Messages {
                start,
                messages: &transcript.messages[start..end],
            })?;
        }
        send(TranscriptChunk::Done {
            payload_bytes: transcript.approx_bytes as u64,
        })
    })
    .await
    .map_err(|e| format!("读取会话失败: {e}"))?
}

/// 在终端里恢复会话（macOS 默认用「终端」App）。命令来自会话记录里的恢复命令，
/// 工作目录做了单引号转义，见 `session_manager::terminal::shell_escape`。
#[tauri::command]
pub async fn launch_session_terminal(
    command: String,
    cwd: Option<String>,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        session_manager::terminal::launch_terminal("terminal", &command, cwd.as_deref(), None)
    })
    .await
    .map_err(|e| format!("打开终端失败: {e}"))??;
    Ok(true)
}

/// 外链只放行 http / https / mailto
fn validate_external_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let parsed = match url::Url::parse(raw) {
        Ok(parsed) => parsed,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            url::Url::parse(&format!("https://{raw}")).map_err(|_| "链接格式无效".to_string())?
        }
        Err(_) => return Err("链接格式无效".to_string()),
    };
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some_and(|h| !h.is_empty()) => Ok(parsed.into()),
        "mailto" => Ok(parsed.into()),
        "http" | "https" => Err("链接格式无效".to_string()),
        _ => Err("只能打开 http、https 或 mailto 链接".to_string()),
    }
}

/// 用系统浏览器打开回复里的链接
#[tauri::command]
pub async fn open_external<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    url: String,
) -> Result<bool, String> {
    use tauri_plugin_opener::OpenerExt;
    let url = validate_external_url(&url)?;
    app.opener()
        .open_url(&url, None::<String>)
        .map_err(|e| format!("打开链接失败: {e}"))?;
    Ok(true)
}

/// 写入系统剪贴板（WebView 剪贴板在失去焦点等情况下会被拒绝）
#[tauri::command]
pub async fn copy_text_to_clipboard<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    text: String,
) -> Result<bool, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard()
        .write_text(text)
        .map_err(|e| format!("写入系统剪贴板失败: {e}"))?;
    Ok(true)
}


/// 历史检索与标注：`action` 见 `retrieval::api::dispatch`；索引同步进度推 `retrieval-sync-status` 事件
#[tauri::command]
pub async fn retrieval_call<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    action: String,
    args: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let emit: crate::retrieval::api::Emit = std::sync::Arc::new(move |status| {
        let _ = app.emit("retrieval-sync-status", status);
    });
    tauri::async_runtime::spawn_blocking(move || {
        crate::retrieval::api::dispatch(&action, &args.unwrap_or(serde_json::Value::Null), Some(emit))
    })
    .await
    .map_err(|e| format!("检索失败: {e}"))?
}

/// 记忆体系：模型服务、记忆条目、按天汇总、周报、自动召回。`action` 见 `memory::api::dispatch`
#[tauri::command]
pub async fn memory_call(action: String, args: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::memory::api::dispatch(&action, &args.unwrap_or(serde_json::Value::Null)))
        .await
        .map_err(|e| format!("操作失败: {e}"))?
}

/// 扫描各 Agent 的记忆文件（只读）
#[tauri::command]
pub async fn list_agent_memories() -> Result<crate::agent_memory::MemoryList, String> {
    tauri::async_runtime::spawn_blocking(crate::agent_memory::list)
        .await
        .map_err(|e| format!("读取 Agent 记忆失败: {e}"))
}

/// 读取一个记忆文件的内容
#[tauri::command]
pub async fn read_agent_memory(path: String) -> Result<crate::agent_memory::MemoryDocument, String> {
    tauri::async_runtime::spawn_blocking(move || crate::agent_memory::read(&path))
        .await
        .map_err(|e| format!("读取 Agent 记忆失败: {e}"))?
}

/// 设置页里一个 Agent 的目录信息
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDirInfo {
    id: &'static str,
    /// 当前生效的目录
    resolved_dir: String,
    /// 不指定时的目录（环境变量或默认）
    default_dir: String,
    /// 实际扫描会话的目录
    session_roots: Vec<String>,
    /// 生效目录是否存在
    exists: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsPayload {
    settings: crate::settings::AppSettings,
    agents: Vec<AgentDirInfo>,
    /// 支持读取记忆的 Agent 的记忆目录
    memories: Vec<crate::agent_memory::MemoryDirInfo>,
}

pub(crate) fn settings_payload() -> AppSettingsPayload {
    use session_manager::providers::{agy, codex, copilot, cursor, dsh, kimi, kiro, mcode, octop, pi, qoder, qwen, workbuddy, zcode};
    let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let texts = |ps: Vec<std::path::PathBuf>| ps.iter().map(|p| text(p)).collect::<Vec<_>>();
    // (id, 生效目录, 默认目录, 实际读取的位置)，顺序即设置页的顺序
    let rows: Vec<(&'static str, std::path::PathBuf, std::path::PathBuf, Vec<String>)> = vec![
        {
            let dir = crate::config::get_claude_config_dir();
            ("claude", dir.clone(), crate::config::default_claude_config_dir(), texts(vec![dir.join("projects")]))
        },
        ("codex", crate::codex_config::get_codex_config_dir(), crate::codex_config::default_codex_config_dir(), texts(codex::session_roots())),
        ("dsh", crate::dsh_config::data_dir(), crate::dsh_config::default_data_dir(), texts(dsh::session_roots())),
        {
            let dir = crate::opencode_config::get_opencode_data_dir();
            ("opencode", dir.clone(), crate::opencode_config::default_data_dir(), texts(vec![crate::opencode_config::get_opencode_db_path(), dir.join("storage")]))
        },
        {
            let dir = crate::openclaw_config::get_openclaw_dir();
            ("openclaw", dir.clone(), crate::openclaw_config::default_openclaw_dir(), texts(vec![dir.join("agents")]))
        },
        {
            let dir = crate::hermes_config::get_hermes_dir();
            ("hermes", dir.clone(), crate::hermes_config::default_dir(), texts(vec![dir.join("state.db"), dir.join("sessions")]))
        },
        ("agy", crate::agy_config::agy_dir(), crate::agy_config::default_agy_dir(), texts(agy::session_roots())),
        ("qoder_cn", crate::qoder_config::cn_dir(), crate::qoder_config::default_cn_dir(), texts(qoder::cn_roots())),
        ("qoder", crate::qoder_config::data_dir(), crate::qoder_config::default_data_dir(), texts(qoder::session_roots())),
        ("workbuddy", crate::workbuddy_config::data_dir(), crate::workbuddy_config::default_data_dir(), texts(workbuddy::session_roots())),
        ("qwenwork", crate::qwenwork_config::data_dir(), crate::qwenwork_config::default_data_dir(), texts(vec![crate::qwenwork_config::db_path()])),
        {
            let dir = zcode::data_dir();
            ("zcode", dir.clone(), zcode::default_data_dir(), texts(vec![dir.join("zcode.db")]))
        },
    ];
    // 第二批：目录规则都在 agent_dirs
    let mut rows = rows;
    for (id, roots) in [
        ("kimi", kimi::session_roots()),
        ("pi", pi::session_roots()),
        ("kiro", kiro::session_roots()),
        ("octop", vec![octop::db_path()]),
        ("mcode", vec![mcode::database_path()]),
        ("qwen", qwen::session_roots()),
        ("cursor", [cursor::session_roots(), vec![session_manager::providers::cursor_editor::db_path()]].concat()),
        ("copilot", copilot::session_roots()),
    ] {
        rows.push((id, crate::agent_dirs::data_dir(id), crate::agent_dirs::default_dir(id), texts(roots)));
    }
    let agents = rows
        .into_iter()
        .map(|(id, resolved, default, session_roots)| AgentDirInfo {
            id,
            // 主目录或任一读取位置存在就算识别到（如 Antigravity 只装了 IDE）
            exists: resolved.is_dir() || session_roots.iter().any(|p| std::path::Path::new(p).exists()),
            resolved_dir: text(&resolved),
            default_dir: text(&default),
            session_roots,
        })
        .collect();
    AppSettingsPayload { settings: crate::settings::load(), agents, memories: crate::agent_memory::dir_infos() }
}

/// 读取设置与各 Agent 的目录
#[tauri::command]
pub async fn get_app_settings() -> Result<AppSettingsPayload, String> {
    tauri::async_runtime::spawn_blocking(settings_payload)
        .await
        .map_err(|e| format!("读取设置失败: {e}"))
}

/// 保存设置（目录留空表示恢复默认），返回保存后的目录信息；开机自启同步到系统登录项
#[tauri::command]
pub async fn save_app_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    mut settings: crate::settings::AppSettings,
) -> Result<AppSettingsPayload, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if settings.launch_on_startup != crate::settings::load().launch_on_startup {
            settings.launch_on_startup = crate::shell::apply_autostart(&app, settings.launch_on_startup)?;
        }
        crate::settings::save(settings)?;
        crate::retrieval::service::settings_changed();
        crate::memory::settings_changed();
        Ok(settings_payload())
    })
    .await
    .map_err(|e| format!("保存设置失败: {e}"))?
}

/// 弹出选择文件夹对话框；取消时返回 None
#[tauri::command]
pub async fn pick_directory<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    defaultPath: Option<String>,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file();
        if let Some(path) = defaultPath.filter(|p| !p.trim().is_empty()) {
            let path = crate::settings::expand_home(&path);
            if path.is_dir() {
                dialog = dialog.set_directory(path);
            }
        }
        match dialog.blocking_pick_folder() {
            None => Ok(None),
            Some(path) => path
                .into_path()
                .map(|p| Some(p.to_string_lossy().into_owned()))
                .map_err(|e| format!("无效的目录: {e}")),
        }
    })
    .await
    .map_err(|e| format!("打开目录选择失败: {e}"))?
}

/// 设置 → 数据：存储位置、各项大小、换位置（可选迁移）、诊断日志尾部。`action` 见 `data_store::dispatch`
#[tauri::command]
pub async fn data_call(action: String, args: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::data_store::dispatch(&action, &args.unwrap_or(serde_json::Value::Null)))
        .await
        .map_err(|e| format!("操作失败: {e}"))?
}

/// 在访达里显示智忆数据目录里的文件（只允许数据目录内的路径）
#[tauri::command]
pub async fn reveal_data_path(path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = crate::data_store::reveal_target(&path)?;
        tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|_| "无法在文件管理器中显示该路径".to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| format!("打开文件管理器失败: {e}"))?
}

/// 重启智忆（换数据目录后用）
#[tauri::command]
pub fn restart_app<R: tauri::Runtime>(app: tauri::AppHandle<R>) {
    log::info!("按用户要求重启");
    app.restart();
}

