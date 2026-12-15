<div align="center">

[简体中文](README.md) · **English**

# Mnemo

**Personal agent memory: one shared memory brain for every AI agent on your machine**

Mnemo collects the sessions of Claude Code, Codex, Cursor, Antigravity, Kimi, Qoder and other agents, together with the memories they write themselves,
turns them into memories you can search, verify and roll back, and feeds them to the next agent through hooks and MCP so it picks up where the last one left off.

`Tauri 2` · `Rust` · `React + TypeScript` · `SQLite + Markdown` · `MCP`

[Getting started (Chinese)](docs/上手指南.md) · [MIT License](LICENSE) · [Features](#features) · [Architecture](#architecture) · [Storage](#memory-storage) · [Integration](#four-ways-to-connect-an-agent) · [Build from source](#build-from-source)

![Home](docs/assets/screenshots/01-home.png)

</div>

> This is a personal open-source project, provided for learning and technical exchange only, as is and without any warranty. Please read the [Disclaimer](#disclaimer) before use.
>
> The app UI supports Simplified Chinese and English (Settings → Language). Screenshots below show the Chinese UI with fictional demo data (demo user Alex, projects acme-shop / fiber-monitor / blog-site); no real sessions are included.

---

## Why

Every agent has its own memory, and none of them talk to each other:

- A plan you settled with Claude Code yesterday has to be explained again when you switch to Codex today;
- Once sessions pile up, "how did we fix this last time?" is hard to find, and Claude Code deletes old sessions after 30 days by default;
- Nobody checks the memories agents write for themselves, so outdated or wrong ones keep getting injected;
- The same personal preferences and rules have to be maintained separately in CLAUDE.md, AGENTS.md and GEMINI.md.

Mnemo's approach: **local and neutral, read-only on raw records, every conclusion traceable to the original words**. It does not replace any agent; it sits beside them as a shared memory layer.

## Features

| Module | What it does |
| --- | --- |
| **Session history** | Read-only scan of session files from 30+ agents, archived by agent → project → working directory → session → sub-agent; reader view, trace view, token and cost stats, one-click resume in the terminal |
| **Memory** | Three views: agent-native memory (each agent's own memory files), all memories (Mnemo's structured store) and a linked wiki (question-oriented pages + graph) |
| **Daily notes** | Every hour, new sessions are summarized into today's note and memories are extracted; past sessions can be imported once; daily / weekly / monthly reports are generated in the background |
| **Dreaming** | Offline consolidation when idle: scan → verify → consolidate observations → edit wiki → refresh the resident layer; every step is logged and a whole run can be rolled back |
| **Proactive** | Automatically derives "threads" from agent conversations: where things stand, next steps, blockers and questions waiting for you; a briefing is pushed every day at 8:30 |
| **Chat** | A built-in Mnemo assistant that queries memories and past sessions through the local MCP and writes reports; memories / sessions / pages in answers are clickable |
| **Identity & rules** | Four cards — USER / IDENTITY / SOUL / AGENTS — edited once and synced in a controlled way to each agent's native rule files |
| **Connector hub** | One click installs hooks, MCP, skills and usage notes for detected agents; directory scope controls which projects are visible; calls are audited |
| **MCP / Skills manager** | Manage MCP servers and Skills for all agents in one place (ported from cc-switch) |

### Proactive: threads derived from your conversations

No manual to-do list. Mnemo groups each project's agent sessions into threads, marking progress, next steps and open questions for you. Each thread has a timeline whose entries jump back to the original session; you can "continue in the original agent" or copy a hand-off prompt to another agent.

![Proactive threads](docs/assets/screenshots/02-proactive.png)

![Thread detail and timeline](docs/assets/screenshots/03-proactive-detail.png)

### Session history: read-only archive with conversation and trace views

![Session reader](docs/assets/screenshots/04-session-reader.png)

The trace view expands each turn and step into three timelines: input, model and tools.

![Trace view](docs/assets/screenshots/05-trace.png)

### Memory: structured, sourced, verifiable

Each memory has a type, layer, source, confidence, activity and edit history. You can mark it "correct / outdated / wrong", or write a new one that supersedes it.

![All memories](docs/assets/screenshots/07-all-memory.png)

Native memories written by agents (such as Claude Code's `memory/*.md`) are shown read-only as they are, and are also imported into the store for retrieval:

![Agent-native memory](docs/assets/screenshots/06-agent-memory.png)

### Linked wiki: knowledge pages organized by question

Each page answers one question (for example "How do we prevent overselling when deducting stock during a sale?"). Pages link to each other with `[[wikilinks]]` and cluster into a graph by project space. The wiki is synthesized from memories by Dreaming; paragraphs you edit by hand are marked "manually revised" and are never overwritten.

![Wiki graph](docs/assets/screenshots/08-wiki-graph.png)

### Daily notes: what you did each day at a glance

![Notes calendar](docs/assets/screenshots/09-daily-calendar.png)

### Identity & rules: edit once, sync to every agent

![Identity cards](docs/assets/screenshots/10-identity.png)

### Connector hub: connect agents in one click

![One-click connect](docs/assets/screenshots/11-connector.png)

### Dreaming: offline consolidation when idle

Runs automatically only when the time window, keyboard/mouse idle, session quiet, power connected and incremental threshold conditions all hold. You can also click "Run now", or invite another AI to do it through MCP.

![Dreaming schedule](docs/assets/screenshots/12-dreaming.png)

## Quick start

> Full steps, screenshots and FAQ are in the **[getting started guide (Chinese)](docs/上手指南.md)**.

1. **Install**: drag `Mnemo.app` from `Mnemo_1.0.0_aarch64.dmg` into Applications. The package is only ad-hoc signed, so run this before opening it the first time:
   ```bash
   xattr -cr /Applications/Mnemo.app
   ```
2. **Open it and wait a minute**: it scans agent sessions read-only and imports their own memories.
3. **Configure a model**: Settings → Models, add a model provider (Anthropic / OpenAI-compatible / Ollama), then pick the daily-summary model and the Dreaming model under "Model roles".
4. **Import history**: Notes calendar → Consolidation settings, turn on background consolidation, then use "Import past sessions" to choose how many days (check the token estimate before confirming).
5. **Connect agents**: Settings → Connector hub → Connect agents → "Connect all", then **restart** your agent sessions.

## Architecture

<p align="center"><img src="docs/assets/architecture.en.svg" alt="Mnemo architecture" width="100%"></p>

Key trade-offs:

- **Raw records are read-only**: session files and agent-native memories are never modified. When writing back to agent config, only the `<!-- mnemo:managed -->` block is changed; hand-written content outside it is preserved byte for byte and restored when sync is turned off.
- **Retrieval does not call an LLM**: recall uses BM25 + rule-based scoring (with optional local or remote embedding models), so hook injection finishes in milliseconds. LLMs are only used for daily consolidation, Dreaming, reports and the chat assistant, and all of these are optional.
- **Two sources of memory, one merge path**: agents write through MCP when they finish a task, and the background extracts from sessions; both go through the same gate (sensitive-content scan → dedup → ADD / UPDATE / SUPERSEDE / NOOP).
- **Deterministic triggering**: recall at session start and on every prompt is triggered by the host's hooks, not by the model remembering to call a tool.

## Memory storage

### Storage: Markdown as the source of truth, SQLite as the index

<p align="center"><img src="docs/assets/storage.en.svg" alt="Storage: Markdown source + SQLite index" width="100%"></p>

- Before writing a file, Mnemo records its content hash in `vault_file`; when the watcher sees a matching hash it knows the change is its own, avoiding loops;
- When you edit files in an external editor: daily notes re-parse the manual content, identity / rules re-publish their managed blocks, and the wiki re-indexes and marks the page "manually revised";
- On startup, all hashes are compared once to pick up changes made while Mnemo was not running; the vault directory can be changed in settings (triggers a full re-parse).

### Memory layers and lifecycle

<p align="center"><img src="docs/assets/memory-lifecycle.en.svg" alt="Memory layers and lifecycle" width="100%"></p>

- **Confidence and status**: each memory carries its source (`writer`), confidence, verification status (verified / contradicted / possibly stale) and supersede chain; manual annotations take precedence over model judgments;
- **Five Dreaming stages**: `scan` (no model calls; collects increments and runs zero-token rule checks) → `fact_check` (verifies increments by reading code / Git / sessions, read-only) → `consolidate` (merges into observations, changing at most 25% per run) → `wiki` (edits question pages) → `promote` (refreshes MEMORY.md and drafts identity-card diffs for your confirmation);
- **Safety boundaries**: Dreaming's read-only tools are confined to the project directory of the space, sensitive files are refused, and content is redacted before going to a remote model; it never runs arbitrary commands or modifies business code or agent-native files; every step is audited, snapshots are taken before changes, and a whole run can be rolled back;
- **Directory scope**: exclude private projects or allow only a whitelist; every outlet — MCP / HTTP / CLI / hooks / proactive — is filtered by the same scope.

## Four ways to connect an agent

| Method | Description |
| --- | --- |
| **Lifecycle hooks** | At session start, inject space rules, the identity contract and usage tips; on every prompt, retrieve and inject index lines of relevant memories (by default up to 3, about 1,200 tokens) |
| **MCP server** | `mnemo-mcp` ships with the app and supports stdio and HTTP (token auth, optional LAN access) |
| **Command line** | `/Applications/Mnemo.app/Contents/MacOS/mnemo-mcp search / get / explain / write / annotate / note / wiki` |
| **Local HTTP API** | Off by default, port 7822, for tools that do not support MCP |

### MCP tools

| Tool | Purpose |
| --- | --- |
| `memory_search` | Search memories, also returning related note / wiki passages and session snippets; supports multiple phrasings, token budget and point-in-time queries |
| `memory_get` | Read a memory's body and evidence |
| `memory_explain` | Trace a memory (or note line): source, confidence and supersede chain |
| `memory_write` | Add / update / supersede memories (batch writes, automatic dedup) |
| `memory_annotate` | Mark a memory as correct / wrong / outdated |
| `memory_index` | List the memory index |
| `wiki_read` | Read wiki question pages by topic or question |
| `history_session_search` | Keyword search over raw session history |
| `history_session_inspect` | Inspect details of a session segment |
| `daily_append` | Append to today's daily note |
| `dream_next` / `dream_act` | Let an external AI run Dreaming on Mnemo's behalf |

### Supported agents

Session reading: Claude Code, Codex, DeepSeek Harness, OpenCode, Antigravity, Qoder, WorkBuddy, Qwen Office, Kimi Code, Cursor, Kiro, Octop, ZCode, Copilot, Pi, Hermes, OpenClaw, Qwen Code and more; custom session sources can be added in settings.

One-click connect (hooks / MCP / skills / notes): the connector hub lists 30+ agents (including some, like Gemini CLI, that only get hooks and MCP and whose sessions are not read yet), shown according to what is detected on your machine. Config file locations and formats for each agent are in [`hook.rs`](app/src-tauri/src/memory/hook.rs) and [`connector.rs`](app/src-tauri/src/memory/connector.rs).

> Agents with encrypted storage (Trae, Doubao, Qoder IDE) cannot be read; Muse keeps its data on a cloud VM and needs a separately configured mirror.

## Project layout

```text
mnemo/
├─ app/                          Desktop app (Tauri 2)
│  ├─ src/                       Frontend: React + TypeScript + Tailwind
│  │  ├─ components/             Pages: sessions, memory, daily, wiki, proactive, dream, profile, connectors …
│  │  ├─ i18n/                   Chinese and English strings
│  │  └─ lib/api/                Frontend API layer
│  ├─ src-tauri/
│  │  ├─ src/session_manager/    Session reading and parsing (per-agent providers, ported from cc-switch)
│  │  ├─ src/agent_memory.rs     Agent-native memory scanning and parsing
│  │  ├─ src/retrieval/          Retrieval: segment index, BM25, embeddings, MCP HTTP server
│  │  ├─ src/memory/             Memory brain: store, recall, daily, vault, wiki, dream, hook, connector,
│  │  │                          mcp_tools, forget, gate, sensitive, proactive, report, assistant …
│  │  ├─ src/bin/                mnemo-mcp (MCP server / recall hook / CLI)
│  │  └─ tests/ examples/        Integration tests, devbridge (browser preview backend), scan, locomo_eval
│  └─ scripts/build-mac.sh       Build the macOS package
├─ docs/
│  ├─ 上手指南.md                 Getting started (Chinese)
│  ├─ plans/                     Design docs per phase (01–10, Chinese)
│  ├─ assets/                    README diagrams and screenshots
│  └─ prototype/                 Early interactive prototype docs
├─ prototype/                    Early single-file HTML prototype
└─ bench/                        Retrieval benchmarks
```

## Build from source

Requirements: Rust 1.95, Node.js 20+, pnpm.

```bash
cd app
pnpm install
```

```bash
pnpm tauri dev
```

Build the macOS package (compiles a release `mnemo-mcp` first and bundles it into the app as a sidecar):

```bash
./scripts/build-mac.sh
```

Backend tests:

```bash
cd app/src-tauri && cargo test
```

Preview the UI in a browser with demo data, without the desktop shell:

```bash
cd app/src-tauri && HOME=/tmp/mnemo-demo MNEMO_NO_KEYCHAIN=1 cargo run --example devbridge
```

```bash
cd app && pnpm dev
```

Notes:

- The main app must be built with `pnpm tauri build` (already included in `build-mac.sh`); building with `cargo build` alone and packaging misses the embedded frontend and gives a blank window;
- When debugging `mnemo-mcp` or hooks locally, set `HOME=/tmp/...` first so nothing is written into your real memory store;
- `src-tauri/.cargo/config.toml` configures the Tsinghua TUNA mirror for this project only.

## Privacy and security

- **All data stays local**: in `~/.mnemo/`, with no cloud account and no telemetry;
- **Read-only**: never modifies or deletes any agent's session files;
- **Write gate**: private keys, tokens, passwords and other sensitive content are scanned before truncation and the whole entry is rejected on a hit; sensitive personal topics such as health, religion and finances are not recorded by default (can be enabled in settings);
- **Model calls are optional**: session archive, search, hook recall and MCP all work without a model; when a model is configured, content sent to remote services is redacted first;
- **Reversible**: the first time a config file is modified during connection it is backed up as `.mnemo-bak`, and disconnecting removes only the items recorded in the connection manifest; Dreaming changes can be rolled back as a whole run.

## Known limitations

- Only an Apple Silicon macOS package is provided; for Intel, build it yourself with `build-mac.sh x86_64-apple-darwin`; there is no Windows package yet;
- The package is ad-hoc signed and not notarized: you need `xattr -cr` before the first launch, and macOS asks for keychain access again after each reinstall;
- Daily consolidation, Dreaming and agent connection are all off by default after installation; turn them on following the [getting started guide (Chinese)](docs/上手指南.md);
- After upgrading, agent sessions that are already open still use the old `mnemo-mcp`; restart them to get the new tools.

## Acknowledgements

- Session reading and the reader view are ported from [cc-switch](https://github.com/farion1231/cc-switch) (MIT); see `app/src-tauri/src/session_manager/LICENSE-cc-switch`;
- The trace view styling is taken from the Trajectory component of [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) (MIT).

## Disclaimer

By using this software, you acknowledge that you have read and agree to the following:

1. **Nature of the project**: Mnemo is a personal open-source project, provided for learning and technical exchange only, "as is", without warranty of any kind, express or implied, including availability, accuracy or fitness for a particular purpose (see the [MIT License](LICENSE)). The author is not liable for any direct or indirect loss arising from its use.
2. **No affiliation**: this project is not affiliated with, endorsed by or sponsored by Anthropic, OpenAI, Cursor, Google or any other company or product mentioned here. Product names and trademarks belong to their respective owners.
3. **Your data, your responsibility**: Mnemo only reads local files that agents have already created on your own computer, and stores its data in `~/.mnemo/` on your machine. The author does not collect, upload or have access to any of your data. Use it only on devices and data you are authorized to access, and comply with the terms of service of each agent and related service.
4. **Model providers are your responsibility**: model providers are configured by you. Once configured, relevant content is sent to that provider according to your settings. Content is redacted before sending, but rules cannot guarantee that all sensitive information is detected. Any costs, data processing and your agreement with the provider are your own responsibility.
5. **Generated content is for reference only**: memories, notes, wiki pages, reports and Dreaming results may be generated by LLMs and may be inaccurate or out of date. Verify them yourself before relying on them for decisions.
6. **Config changes**: connecting an agent modifies its config files (hooks, MCP, the managed block of rule files). Files are backed up as `.mnemo-bak` before the first change, but you should still back up important configuration yourself.
7. **Prohibited use**: do not use this project in ways that violate laws or regulations or infringe on the rights of others, such as reading devices, accounts or data that do not belong to you.

## License

[MIT](LICENSE)
