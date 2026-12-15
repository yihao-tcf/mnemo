//! LoCoMo 只测检索：把公开数据集的对话当成历史会话写进索引，看历史会话检索能不能把「证据那几轮」排进前 K。
//!
//! 不调用大模型、不作答、不判分，所以和别家报的 LoCoMo 准确率（检索 + 作答 + 判分）不是一个数；
//! 它和智忆自己的检索回放（38 条标准查询）互补：题多（1,540 道，四类）、公开、别人能复现。
//!
//! ```text
//! cargo run --release --example locomo_eval -- \
//!   --data ../../bench/data/locomo/locomo10.json \
//!   --audit ../../bench/data/locomo/locomo-audit-errors.json \
//!   [--unit pair|turn] [--per-session 2] [--out result.json]
//! ```
//!
//! - 数据：snap-research/locomo 的 `locomo10.json`；审计：dial481/locomo-audit 的 `errors.json`（`correct_evidence` 修订证据）；
//! - 每段对话单独建一个临时索引（`MNEMO_DATA_DIR` 指到临时目录，不碰 `~/.mnemo`），一个 LoCoMo session = 一个会话；
//! - `--unit pair`（默认）：speaker_a 当用户、speaker_b 当助手，按智忆的规则分段（一问到下一问，一段约两轮）；
//!   `--unit turn`：每一轮都当提问，一轮一段；
//! - 图片轮带上数据集里的 BLIP 描述（`[shares a photo: …]`），和别家的做法一致；
//! - 第 5 类（对抗题，答案是「没提过」）按惯例不算，剩 1,540 道；
//! - 指标：Hit@K（前 K 段里有任一证据轮）、Full@K（证据轮全在前 K）、Recall@K（证据轮覆盖比例）、MRR、Turns@K（前 K 段一共多少轮，代表上下文成本）；
//!   每个数按「原始证据」和「审计修订证据」各算一遍。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use mnemo_lib::retrieval::{index, search};
use mnemo_lib::session_manager::model::SessionBlock;
use mnemo_lib::session_manager::{SessionMessage, SessionMeta};
use serde_json::{json, Value};

const KS: [usize; 6] = [1, 3, 5, 10, 20, 50];
const CATEGORY: [(u64, &str); 4] = [(1, "multi-hop"), (2, "temporal"), (3, "open-domain"), (4, "single-hop")];

struct Args {
    data: String,
    audit: Option<String>,
    unit: String,
    per_session: Option<u32>,
    out: Option<String>,
}

fn args() -> Args {
    let mut a = Args { data: String::new(), audit: None, unit: "pair".into(), per_session: None, out: None };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_default();
        match k.as_str() {
            "--data" => a.data = v,
            "--audit" => a.audit = Some(v),
            "--unit" => a.unit = v,
            "--per-session" => a.per_session = v.parse().ok(),
            "--out" => a.out = Some(v),
            _ => panic!("不认识的参数 {k}"),
        }
    }
    assert!(!a.data.is_empty(), "要传 --data locomo10.json");
    assert!(matches!(a.unit.as_str(), "pair" | "turn"), "--unit 只能是 pair / turn");
    a
}

/// `D8:6; D9:17`、`D9:1 D4:4`、`D:11:26` 这类写法都拆成规范的 `D8:6`
fn parse_evidence(v: &Value) -> Vec<String> {
    let re = regex::Regex::new(r"D:?(\d+):(\d+)").unwrap();
    let mut out = Vec::new();
    for e in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        for c in re.captures_iter(e) {
            let id = format!("D{}:{}", &c[1], &c[2]);
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// 「1:56 pm on 8 May, 2023」→ 毫秒
fn parse_when(s: &str) -> Option<i64> {
    let s = s.trim().replace(" am ", " AM ").replace(" pm ", " PM ");
    ["%I:%M %p on %d %B, %Y", "%I:%M %p on %d %b, %Y"]
        .iter()
        .find_map(|f| chrono::NaiveDateTime::parse_from_str(&s, f).ok())
        .map(|t| t.and_utc().timestamp_millis())
}

#[derive(Default, Clone)]
struct Acc {
    n: usize,
    hit: [f64; KS.len()],
    full: [f64; KS.len()],
    recall: [f64; KS.len()],
    turns: [f64; KS.len()],
    rr: f64,
}

impl Acc {
    fn add(&mut self, ranked: &[HashSet<String>], evidence: &[String]) {
        self.n += 1;
        let ev: HashSet<&String> = evidence.iter().collect();
        if let Some(i) = ranked.iter().position(|seg| seg.iter().any(|d| ev.contains(d))) {
            self.rr += 1.0 / (i as f64 + 1.0);
        }
        for (ki, &k) in KS.iter().enumerate() {
            let top: HashSet<&String> = ranked.iter().take(k).flatten().collect();
            let got = ev.iter().filter(|d| top.contains(**d)).count();
            self.hit[ki] += (got > 0) as u8 as f64;
            self.full[ki] += (got == ev.len()) as u8 as f64;
            self.recall[ki] += got as f64 / ev.len() as f64;
            self.turns[ki] += top.len() as f64;
        }
    }

    fn to_value(&self) -> Value {
        let n = self.n.max(1) as f64;
        let per = |a: &[f64; KS.len()], scale: f64| -> Value {
            KS.iter().zip(a).map(|(k, v)| (format!("@{k}"), json!(((v / n) * scale * 10.0).round() / 10.0))).collect::<serde_json::Map<_, _>>().into()
        };
        json!({
            "questions": self.n,
            "hit": per(&self.hit, 100.0),
            "full": per(&self.full, 100.0),
            "recall": per(&self.recall, 100.0),
            "turns": per(&self.turns, 1.0),
            "mrr": ((self.rr / n) * 1000.0).round() / 1000.0,
        })
    }
}

fn main() {
    let a = args();
    let tmp = std::env::temp_dir().join(format!("mnemo-locomo-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    // 设置和索引都放临时目录，不碰 ~/.mnemo
    std::env::set_var("MNEMO_DATA_DIR", &tmp);
    let mut settings = mnemo_lib::settings::load();
    if let Some(p) = a.per_session {
        settings.retrieval.per_session = p;
    }
    let settings = mnemo_lib::settings::save(settings).expect("写临时设置");
    let per_session = settings.retrieval.per_session;

    let data: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&a.data).expect("读 --data")).expect("LoCoMo JSON");
    // 审计：question_id = locomo_<对话序号>_qa<题目序号>（都从 0 起）
    let audit: HashMap<String, Vec<String>> = a
        .audit
        .as_deref()
        .map(|p| serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(p).expect("读 --audit")).expect("审计 JSON"))
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let ev = parse_evidence(&e["correct_evidence"]);
            (!ev.is_empty()).then(|| (e["question_id"].as_str().unwrap_or_default().to_string(), ev))
        })
        .collect();

    let mut orig: BTreeMap<String, Acc> = BTreeMap::new();
    let mut revised: BTreeMap<String, Acc> = BTreeMap::new();
    let mut skipped = 0usize;
    let mut changed = 0usize;
    let mut latencies: Vec<f64> = Vec::new();
    let mut segments_total = 0usize;
    let started = Instant::now();

    for (ci, sample) in data.iter().enumerate() {
        let sample_id = sample["sample_id"].as_str().unwrap_or("conv").to_string();
        let conv = &sample["conversation"];
        let speaker_a = conv["speaker_a"].as_str().unwrap_or_default();
        // 每段对话一个干净的索引
        for f in ["index.db", "index.db-wal", "index.db-shm"] {
            let _ = std::fs::remove_file(tmp.join(f));
        }
        let mut sessions: Vec<(usize, &Vec<Value>, Option<i64>)> = conv
            .as_object()
            .unwrap()
            .iter()
            .filter_map(|(k, v)| {
                let n: usize = k.strip_prefix("session_")?.parse().ok()?;
                Some((n, v.as_array()?, conv[format!("session_{n}_date_time")].as_str().and_then(parse_when)))
            })
            .collect();
        sessions.sort_by_key(|s| s.0);
        // 片段 ID → 里面的轮次（dia_id）
        let mut seg_turns: HashMap<String, HashSet<String>> = HashMap::new();
        let mut last_ms = 0i64;
        for (n, turns, when) in &sessions {
            let base = when.unwrap_or(1_672_531_200_000 + *n as i64 * 86_400_000);
            let messages: Vec<SessionMessage> = turns
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let speaker = t["speaker"].as_str().unwrap_or_default();
                    let mut text = format!("{speaker}: {}", t["text"].as_str().unwrap_or_default());
                    if let Some(c) = t["blip_caption"].as_str() {
                        text.push_str(&format!(" [shares a photo: {c}]"));
                    }
                    let role = if a.unit == "turn" || speaker == speaker_a { "user" } else { "assistant" };
                    SessionMessage {
                        role: role.into(),
                        content: text.clone(),
                        ts: Some(base + i as i64 * 60_000),
                        id: t["dia_id"].as_str().map(str::to_string),
                        blocks: vec![SessionBlock::Text { text, full: None }],
                        ..Default::default()
                    }
                })
                .collect();
            last_ms = last_ms.max(base + messages.len() as i64 * 60_000);
            let meta = SessionMeta {
                provider_id: "locomo".into(),
                session_id: format!("{sample_id}-s{n}"),
                project_dir: Some(format!("/locomo/{sample_id}")),
                created_at: Some(base),
                last_active_at: Some(base + messages.len() as i64 * 60_000),
                source_path: Some(format!("locomo://{sample_id}/session_{n}")),
                ..Default::default()
            };
            let segs = index::index_messages(&meta, &messages).expect("写索引");
            segments_total += segs.len();
            for s in segs {
                let ids: HashSet<String> = messages[s.first_msg_index..=s.last_msg_index].iter().filter_map(|m| m.id.clone()).collect();
                seg_turns.insert(s.segment_id, ids);
            }
        }

        for (qi, q) in sample["qa"].as_array().into_iter().flatten().enumerate() {
            let cat = q["category"].as_u64().unwrap_or(0);
            let Some(name) = CATEGORY.iter().find(|c| c.0 == cat).map(|c| c.1) else { continue };
            let ev = parse_evidence(&q["evidence"]);
            if ev.is_empty() {
                skipped += 1;
                continue;
            }
            let ev_rev = audit.get(&format!("locomo_{ci}_qa{qi}")).cloned().unwrap_or_else(|| ev.clone());
            changed += (ev_rev != ev) as usize;
            let req = search::SearchRequest {
                query: q["question"].as_str().unwrap_or_default().to_string(),
                project: Some("all".into()),
                top_k: 50,
                anchor_ms: Some(last_ms),
                ..Default::default()
            };
            let t = Instant::now();
            let out = search::search(&req).expect("检索");
            latencies.push(t.elapsed().as_secs_f64() * 1000.0);
            let ranked: Vec<HashSet<String>> = out.hits.iter().map(|h| seg_turns.get(&h.target_id).cloned().unwrap_or_default()).collect();
            for key in ["all", name] {
                orig.entry(key.into()).or_default().add(&ranked, &ev);
                revised.entry(key.into()).or_default().add(&ranked, &ev_rev);
            }
        }
        eprintln!("{sample_id}：{} 个会话，累计 {segments_total} 段，用时 {:.1}s", sessions.len(), started.elapsed().as_secs_f64());
    }

    latencies.sort_by(f64::total_cmp);
    let median = latencies.get(latencies.len() / 2).copied().unwrap_or(0.0);
    let p95 = latencies.get(latencies.len() * 95 / 100).copied().unwrap_or(0.0);
    let result = json!({
        "unit": a.unit,
        "per_session": per_session,
        "segments": segments_total,
        "skipped_no_evidence": skipped,
        "revised_evidence_questions": changed,
        "latency_ms": { "median": (median * 10.0).round() / 10.0, "p95": (p95 * 10.0).round() / 10.0 },
        "original": orig.iter().map(|(k, v)| (k.clone(), v.to_value())).collect::<serde_json::Map<_, _>>(),
        "revised": revised.iter().map(|(k, v)| (k.clone(), v.to_value())).collect::<serde_json::Map<_, _>>(),
    });

    println!("\nLoCoMo 只测检索 · unit={} · per_session={} · {} 段 · 检索中位 {:.1} ms（p95 {:.1}）", a.unit, per_session, segments_total, median, p95);
    for (label, accs) in [("原始证据", &orig), ("审计修订证据", &revised)] {
        println!("\n{label}");
        println!("| 题型 | 题数 | Hit@5 | Hit@10 | Full@10 | Recall@10 | Recall@20 | MRR | Turns@10 |");
        println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
        for key in ["all", "single-hop", "multi-hop", "temporal", "open-domain"] {
            let Some(v) = accs.get(key).map(Acc::to_value) else { continue };
            println!(
                "| {key} | {} | {} | {} | {} | {} | {} | {} | {} |",
                v["questions"], v["hit"]["@5"], v["hit"]["@10"], v["full"]["@10"], v["recall"]["@10"], v["recall"]["@20"], v["mrr"], v["turns"]["@10"]
            );
        }
    }
    if let Some(p) = &a.out {
        std::fs::write(p, serde_json::to_string_pretty(&result).unwrap()).expect("写 --out");
        eprintln!("\n完整结果：{p}");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
