//! 历史会话检索与 MCP 服务。
//!
//! | 模块 | 内容 | 存储 |
//! | --- | --- | --- |
//! | `index` | 会话规则分段、清洗、中文词 + trigram 全文索引，增量同步 | `~/.mnemo/index.db`（可重建） |
//! | `journal` | MCP 连接、链路、调用、检索结果 | `~/.mnemo/mnemo.db`（不可重建） |
//! | `embed` | 可选的向量模型（OpenAI 兼容接口），只给记忆条目用 | `~/.mnemo/vectors.db` |
//! | `timeq` | 查询里的时间说法 → 日期窗口（规则，传基准日期） | — |
//! | `search` | 打分 `R^α × T × N × S`、查看片段 | — |
//! | `mcp` | 给 Agent 的 MCP 工具（stdio：`mnemo-mcp` 程序；HTTP：见 `http`） | — |
//! | `http` | HTTP 方式的 MCP 服务（Streamable HTTP，端口、认证见设置） | — |
//! | `service` | 智忆本体里常驻：定时同步、启停 HTTP MCP、认证 Token | `~/.mnemo/mcp-token` |
//! | `api` | 界面调用入口 | — |
//!
//! 向量存 SQLite BLOB、在 Rust 里算余弦；相对新旧 N 在检索时对候选两两比较得出；MCP 程序直接读索引，没有单独的服务进程。

pub mod api;
pub mod embed;
pub mod http;
pub mod index;
pub mod journal;
pub mod mcp;
pub mod search;
pub mod service;
pub mod text;
pub mod timeq;
