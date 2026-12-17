// 各 Agent 自己写下的记忆（只读，不标注）。后端见 src-tauri/src/agent_memory.rs
import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "@/lib/api";
import type { WorkspaceInfo } from "@/types";

/** 支持读取记忆的 Agent（顺序同后端 MEMORY_AGENTS） */
export const MEMORY_APP_IDS = ["claude", "codex", "qoder", "qoder_cn", "workbuddy", "qwenwork", "hermes", "kimi", "qwen", "kiro", "octop", "muse", "cma"] as const satisfies readonly AppId[];
export type MemoryAppId = (typeof MEMORY_APP_IDS)[number];

export interface MemoryFile {
  providerId: MemoryAppId;
  /** 绝对路径，也是这条记忆的标识 */
  path: string;
  /** 相对记忆目录的路径 */
  relPath: string;
  scope: "global" | "project";
  /** 所属项目的工作目录（能还原时） */
  projectDir?: string;
  /** 还原不出工作目录时显示的项目名 */
  projectLabel?: string;
  /** 分组：千问办公的档案名 */
  group?: string;
  kind: "index" | "memory" | "profile";
  title: string;
  description?: string;
  /** 记忆类型：Claude 的 user / feedback / project / reference，Qoder 的分类目录 */
  memoryType?: string;
  keywords?: string[];
  /** 写下这条记忆的会话 ID */
  originSessionId?: string;
  /** 毫秒 */
  modifiedAt?: number;
  size: number;
  /** 用 § 分隔的条目数 */
  entryCount?: number;
}

export interface MemoryList {
  files: MemoryFile[];
  workspaces: Record<string, WorkspaceInfo>;
}

export interface MemoryDocument {
  path: string;
  frontmatter: { key: string; value: string }[];
  body: string;
  /** 用 § 分隔的条目；不是这种格式时为空 */
  entries: string[];
  truncated: boolean;
}

export const memoryApi = {
  list: () => invoke<MemoryList>("list_agent_memories"),
  read: (path: string) => invoke<MemoryDocument>("read_agent_memory", { path }),
};
