# 公开基准评测

## LoCoMo 只测检索

把 LoCoMo 的 10 段长对话当成历史会话写进索引，看**历史会话检索**能不能把每道题标注的「证据那几轮」排进前 K。
不调用大模型、不作答、不判分，所以和别家报的 LoCoMo 准确率（检索 + 作答 + 判分）**不是同一个数**，不能直接比。

### 数据（CC BY-NC 4.0，只用于评测，不随软件分发）

- `data/locomo/locomo10.json`：<https://github.com/snap-research/locomo>（`data/locomo10.json`）
- `data/locomo/locomo-audit-errors.json`：<https://github.com/dial481/locomo-audit>（commit `ded8d0f0`，`errors.json`，和 EverOS 用的同一版）

### 运行

```bash
cd app/src-tauri
cargo run --release --example locomo_eval -- \
  --data ../../bench/data/locomo/locomo10.json \
  --audit ../../bench/data/locomo/locomo-audit-errors.json \
  --out ../../bench/results/locomo-pair-ps2.json
```

可选：`--unit turn`（一轮一段，默认 `pair` 按智忆的规则分段）、`--per-session N`（同一会话最多占结果几个位置，默认用设置里的 2）。
索引和设置都放在临时目录（`MNEMO_DATA_DIR`），不碰 `~/.mnemo`；30 秒左右跑完。

### 指标

- **Hit@K**：前 K 段里有任一证据轮
- **Full@K**：证据轮全部在前 K 段里（多跳题看它）
- **Recall@K**：证据轮被前 K 段覆盖的比例
- **MRR**：第一个含证据的段的名次倒数（看前 50）
- **Turns@K**：前 K 段一共多少轮对话，代表交给 Agent 的上下文量

第 5 类（对抗题）按惯例不算；4 道没有证据标注的跳过，共 1,536 道。每个数按「原始证据」和「审计修订证据」（95 道题的证据被改过）各算一遍。

### 基线（2026-12-10，默认设置，原始证据）

| 配置 | Hit@5 | Hit@10 | Full@10 | Recall@10 | Recall@20 | MRR | Turns@10 | 检索中位 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **pair，per_session=2（产品默认）** | **54.0** | **66.7** | **53.9** | **59.3** | **64.9** | **0.430** | 19.8 | 18.8 ms |
| pair，per_session=50 | 55.5 | 70.6 | 58.5 | 63.6 | 71.3 | 0.437 | 19.8 | 19.2 ms |
| turn，per_session=2 | 50.1 | 54.7 | 44.3 | 48.9 | 52.5 | 0.385 | 10.0 | 17.5 ms |
| turn，per_session=50 | 53.1 | 60.4 | 49.7 | 54.4 | 62.4 | 0.400 | 10.0 | 17.5 ms |

产品默认配置分题型（原始证据 / 修订证据）：

| 题型 | 题数 | Hit@10 | Full@10 | Recall@10 | MRR |
|---|---:|---:|---:|---:|---:|
| 单跳 | 841 | 74.3 / 74.8 | 71.1 / 70.4 | 72.6 / 72.5 | 0.517 / 0.519 |
| 多跳 | 282 | 54.6 / 55.7 | 8.9 / 8.9 | 27.3 / 28.0 | 0.291 / 0.306 |
| 时间 | 321 | 66.0 / 67.3 | 59.5 / 60.1 | 62.4 / 63.3 | 0.387 / 0.396 |
| 开放域 | 92 | 35.9 / 34.8 | 15.2 / 15.2 | 24.4 / 24.1 | 0.209 / 0.208 |

完整结果在 `results/`。改检索或分段后重跑，和这张表对照。
