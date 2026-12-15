//! 智忆的 MCP 服务（stdio）。给 Agent 用：
//!   claude mcp add --scope user mnemo -- /path/to/mnemo-mcp
//!   codex mcp add mnemo -- /path/to/mnemo-mcp
//! 工具：记忆 memory_search / memory_index / memory_get / memory_write / memory_annotate，
//! 每日笔记 daily_append、问题页 wiki_read（先按问题搜页，再读整页），
//! 历史会话 history_session_search / history_session_inspect，
//! 替智忆做 Dreaming dream_next / dream_act（见 memory::dream_external）；调用记录写在 ~/.mnemo/mnemo.db。
//!
//! hook（由智忆在设置里安装）：
//!   mnemo-mcp recall-hook --agent <id> [--event start|stop]   生命周期钩子：每次提问时召回与纠偏 / 会话启动时注入规则 / 一轮结束时回写回复（会话读不到的 Agent）
//!     （id：claude / codex / qoder / gemini / agy / cursor / opencode，见 memory::hook）
//!   mnemo-mcp stop-hook                            旧版装的收尾 hook，保留为空操作，避免报错
//!
//! 命令行（以 `mnemo` 名字调用，或 `mnemo-mcp <子命令>`）：search / get / write / annotate / explain / note / wiki / help

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let agent = || args.iter().position(|a| a == "--agent").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "claude".into());
    match args.get(1).map(String::as_str) {
        Some("recall-hook") => {
            mnemo_lib::diag_log::init("mnemo-recall");
            let ev = args.iter().position(|a| a == "--event").and_then(|i| args.get(i + 1)).map(String::as_str);
            let event = match ev {
                Some("start") => mnemo_lib::memory::hook::Event::Start,
                Some("stop") => mnemo_lib::memory::hook::Event::Stop,
                _ => mnemo_lib::memory::hook::Event::Prompt,
            };
            mnemo_lib::memory::hook::run_hook(&agent(), event);
            return;
        }
        // 旧版装进 Agent 配置的 Stop hook：什么都不做、以 0 退出（重装或卸载召回 hook 时会一并清掉）
        Some("stop-hook") => return,
        _ => {}
    }
    // 以 mnemo 名字调用（软链接）或带了命令行子命令：走 CLI
    let invoked = std::path::Path::new(args.first().map(String::as_str).unwrap_or_default()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let sub = args.get(1).map(String::as_str);
    let cli = invoked == "mnemo" || sub.is_some_and(|s| mnemo_lib::memory::cli::SUBCOMMANDS.contains(&s) || s == "--help" || s == "-h");
    if cli {
        mnemo_lib::diag_log::init("mnemo-cli");
        // 只有放在子命令位置的 --help / -h 当成 help；跟在子命令后面的交给 cli::run（显示用法，不能当成标题写进记忆）
        let rest: Vec<String> = args.iter().skip(1).enumerate().map(|(i, a)| if i == 0 && (a == "--help" || a == "-h") { "help".to_string() } else { a.clone() }).collect();
        let (code, out) = mnemo_lib::memory::cli::run(&rest);
        if code == 0 {
            println!("{out}");
        } else {
            eprintln!("{out}");
        }
        std::process::exit(code);
    }
    mnemo_lib::diag_log::init("mnemo-mcp");
    match mnemo_lib::retrieval::mcp::Server::new() {
        Ok(server) => server.run_stdio(),
        Err(e) => {
            eprintln!("mnemo-mcp 启动失败：{e}");
            std::process::exit(1);
        }
    }
}
