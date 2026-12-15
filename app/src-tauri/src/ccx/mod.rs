//! cc-switch 各应用配置模块里 MCP / Skill 用到的部分（MIT）。智忆已有同名模块的，
//! 移植代码放在这里，再由同名模块 `pub(crate) use` 出去。
pub(crate) mod agy;
pub(crate) mod codex;
pub(crate) mod dsh;
pub(crate) mod hermes;
pub(crate) mod opencode;
pub(crate) mod qoder;
pub(crate) mod config;
