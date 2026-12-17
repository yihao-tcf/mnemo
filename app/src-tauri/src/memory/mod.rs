//! 记忆体系：
//!
//! | 模块 | 内容 |
//! | --- | --- |
//! | `llm` | 模型服务：服务配置、钥匙串、测试连接、拉取模型、能力检测、汇总调用、多轮工具调用 |
//! | `store` | 记忆条目、版本、报告、召回记录，`fts_memory` 全文索引；Agent 原生记忆导入；空间、笔记、Wiki、Dreaming 等表 |
//! | `gate` | 统一写入口：否决账本、写入去重 / 佐证（密钥拦截在 `store`）、回声判定 |
//! | `anchor` | V0 规则核验：抽锚点（文件、行号、章节、Wiki、daily、符号、提交），对照文件系统标疑似过期（08） |
//! | `observe` | 观察：依据、证据数、新鲜度、规则分诊、V2 整理信号（08） |
//! | `echo` | 回声防护：这次会话看过的记忆被写回来，不算独立佐证（08） |
//! | `entity` | 规则抽实体：写入时存 `memory_entity`，检索时作为实体路线（08） |
//! | `hygiene` | 自动清理：已退休的软归档、版本裁剪、过期 Dreaming 备份；遗忘曲线关着时按「180 天没用」归档 |
//! | `forget` | 遗忘曲线：ACT-R 激活、活跃 / 渐冷 / 冷三档、判冷归档、时效退役、被用到自动恢复、每空间上限、预演（08） |
//! | `replay` | Dreaming 前后的检索回放（真实查询出题，命中率、丢失题） |
//! | `usage` | 使用信号：召回 / 取用 / 采用 / 被否汇总（`memory_usage`），排序因子和常驻层门槛 |
//! | `recall` | 记忆检索（BM25 列加权 + 代码子串 + 可选向量 + 时间 / 实体 / 术语路线 + 一跳扩展，RRF 融合，可靠度 / 时间 / 项目 / 空间加权，规则重排、观察优先与同源折叠），索引行 |
//! | `glossary` | 中英术语对照：查询扩展同义词（08） |
//! | `space` | 空间（Project → Space 两级作用域） |
//! | `vault` | Markdown 真身目录（`~/.mnemo/vault`）：读写、文件监听、双向同步 |
//! | `notes` | 每日笔记：解析、人工行同步、只追加写入、大月历 / 详情 |
//! | `daily` | 每日笔记的每小时增量整理、导入历史会话 |
//! | `profile` | 身份与规则：四张卡片、跨 Agent 受控投喂 |
//! | `wiki` | 问题页 Wiki：文件夹、增量刷新、按小节编辑、页面历史、按问题搜页（08） |
//! | `dream` | 闲时离线 Dreaming：调度门禁、五阶段工具调用 Agent（扫描、核验、观察整合、问题页、提升）、审计回滚、提议 |
//! | `connect` | L1 主动读写协议内核（MCP / REST / CLI 共用）：daily_append / wiki_read |
//! | `connector` | 一键接入：钩子 / MCP / 技能 / 指引按 Agent 开关、MCP 自动注册、清单与备份、目录范围、注入策略、接入统计和等级（08） |
//! | `work` | 主动层的数据：事、打开的问题、事件与撤销、卡片、运行记录；每小时整理搭车（09） |
//! | `proactive` | 主动层：规则（状态流转、卡片、打分、冷却）、此刻、快捷问句、简报与定时推送、新会话注入、首次回扫、Dreaming 收尾建议（09） |
//! | `push` | 受控推送：最近的关键决定 / 踩坑 / 与事实不符提醒写进 Bot 工作区规则文件的受控块（08） |
//! | `rest` | 本机 HTTP REST API |
//! | `hook` | 自动召回与纠偏的运行、安装、检查 |
//! | `api` | 界面调用入口 |
//!
//! 数据在 `mnemo.db`（不可重建）和 Vault；记忆向量在 `vectors.db` 的 `memory_vec`。

pub mod activity;
pub mod anchor;
pub mod api;
pub mod assistant;
pub mod brief;
pub mod cli;
pub mod connect;
pub mod connector;
pub mod daily;
pub mod dream;
pub mod dream_external;
pub mod dsh_bridge;
pub mod echo;
pub mod entity;
pub mod explain;
pub mod forget;
pub mod gate;
pub mod glossary;
pub mod guide;
pub mod hook;
pub mod hygiene;
pub mod llm;
pub mod mcp_tools;
pub mod notes;
pub mod notes_index;
pub mod observe;
mod openviking;
mod viking_sync;
pub mod profile;
pub mod push;
pub mod recall;
pub mod replay;
pub mod report;
pub mod rest;
pub mod sensitive;
pub mod skill;
pub mod space;
pub mod store;
pub mod usage;
pub mod vault;
pub mod wiki;
pub mod work;
pub mod proactive;

/// 桌面版 / devbridge 启动时调用一次：迁移旧向量配置、初始化 Vault 和文件监听、各后台调度、REST API
pub fn start_background() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    viking_sync::start();
    std::thread::spawn(|| {
        let n = crate::retrieval::embed::migrate_legacy();
        if n > 0 {
            log::info!("旧的向量模型配置已迁移到模型服务：{n} 个");
        }
        crate::retrieval::embed::drop_session_vectors();
        report::purge_expired();
        // 08：已有记忆补抽实体（只跑一次）
        if let Ok(conn) = store::open() {
            match entity::backfill(&conn) {
                Ok(n) if n > 0 => log::info!("记忆实体已补抽：{n} 条"),
                Err(e) => log::warn!("补抽记忆实体失败：{e}"),
                _ => {}
            }
        }
        // 上次崩溃 / 强退留下的「运行中」Dreaming：标成失败，界面能继续或回滚（调度循环里也会再查）
        if let Ok(conn) = store::open() {
            let n = dream::reap_stale(&conn, crate::retrieval::journal::now_ms());
            if n > 0 {
                log::info!("Dreaming：{n} 次中断的运行已标为失败");
            }
        }
        match vault::init() {
            Ok(root) => {
                if let Err(e) = vault::rescan() {
                    log::warn!("Vault 扫描失败：{e}");
                }
                log::info!("Vault：{}", root.display());
            }
            Err(e) => log::warn!("{e}"),
        }
        vault::start_watcher();
        rest::apply();
        // 已装的生命周期钩子指向旧程序、或是只装了每次提问的旧版本：重新装一遍（补上会话启动钩子）
        let n = hook::refresh_installed();
        if n > 0 {
            log::info!("生命周期钩子已更新：{n} 个 Agent");
        }
        // 已写入的智忆使用说明与 Skill 跟着最新文字走
        let n = guide::refresh_installed();
        if n > 0 {
            log::info!("智忆使用说明已更新：{n} 个 Agent");
        }
        // 技能目录改过位置的（Antigravity）：在新位置补装
        let nmig = connector::migrate_skill_targets();
        if nmig > 0 {
            log::info!("智忆 Skill 已挪到新位置：{nmig} 个 Agent");
        }
        let ns = skill::refresh_installed();
        if ns > 0 {
            log::info!("智忆 Skill 已更新：{ns} 个目录");
        }
        // 一键接入写过的 MCP 服务：程序路径变了就一起刷新（08 第九节第 2 小节第 8 项）
        let nm = connector::refresh_mcp();
        if nm > 0 {
            log::info!("MCP 服务路径已更新：{nm} 个 Agent");
        }
        push::refresh_all();
    });
    // 导入 Agent 原生记忆、增量提取每日笔记、补记忆向量
    daily::start_scheduler();
    dream::start_scheduler();
    // 主动层（09）：规则每 10 分钟一次、定时推送每 30 秒查一次
    brief::start_scheduler();
}

/// 设置保存后：REST 按新配置启停、Vault 监听跟着目录走
pub fn settings_changed() {
    rest::settings_changed();
    skill::refresh_installed();
    // 使用说明里有 REST / CLI 的写法，受控推送跟着目录范围走：改了设置一起刷新
    guide::refresh_installed();
    std::thread::spawn(|| {
        push::refresh_all();
    });
}
