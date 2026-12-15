//! 开发用：扫描本机会话并打印统计，`cargo run --example scan`
use std::collections::HashMap;

fn main() {
    let started = std::time::Instant::now();
    let sessions = mnemo_lib::session_manager::scan_sessions();
    let elapsed = started.elapsed();
    let mut by_provider: HashMap<&str, usize> = HashMap::new();
    for s in &sessions {
        *by_provider.entry(s.provider_id.as_str()).or_default() += 1;
    }
    println!("扫描耗时 {:?}，共 {} 个会话：{:?}", elapsed, sessions.len(), by_provider);
    let ids: std::collections::HashSet<_> = sessions.iter().map(|s| (&s.provider_id, &s.session_id)).collect();
    let subs: Vec<_> = sessions.iter().filter(|s| s.relation.is_some()).collect();
    let linked = subs.iter().filter(|s| s.parent_session_id.as_ref().is_some_and(|p| ids.contains(&(&s.provider_id, p)))).count();
    println!("子 Agent 会话 {} 个，其中父会话也在列表里的 {} 个", subs.len(), linked);
    let no_title = sessions.iter().filter(|s| s.title.is_none() && s.summary.is_none()).count();
    let no_dir = sessions.iter().filter(|s| s.project_dir.is_none()).count();
    println!("无标题 {no_title} 个，无工作目录 {no_dir} 个");
    for provider in ["claude", "codex", "dsh"] {
        if let Some(s) = sessions.iter().find(|s| s.provider_id == provider) {
            let t = std::time::Instant::now();
            let n = mnemo_lib::session_manager::load_transcript(provider, s.source_path.as_deref().unwrap_or(""))
                .map(|l| (l.transcript.messages.len(), l.transcript.turns.len()));
            println!("{provider} 最新会话读取：{:?}，耗时 {:?}", n, t.elapsed());
        }
    }
}
