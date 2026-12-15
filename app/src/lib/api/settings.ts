// 设置：各 Agent 的会话目录等
import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "@/lib/api";

export interface AppSettings {
  /** zh / en；空 = 跟随系统 */
  language?: string;
  /** system / light / dark */
  theme?: string;
  launchOnStartup?: boolean;
  minimizeToTrayOnClose?: boolean;
  /** 各 Agent 指定的目录：Agent id → 目录；没有的用默认 */
  agentDirs?: Record<string, string>;
  /** 各 Agent 指定的记忆目录：Agent id → 目录；没有的由 Agent 目录推导 */
  memoryDirs?: Record<string, string>;
  /** 历史检索与 MCP */
  retrieval?: RetrievalSettings;
  /** 记忆体系：按天汇总、周报、模型分工、自动召回 */
  memory?: import("./memories").MemorySettings;
  /** 诊断日志 */
  diagnostics?: { enabled: boolean; level: "error" | "warn" | "info" | "debug" | "trace" };
  /** 用量统计：面板打开时扫描会话日志的间隔（毫秒） */
  usageDashboardRefreshIntervalMs?: number;
  /** 用量统计：自动扫描会话日志（缺省开启） */
  sessionAutoSyncEnabled?: boolean;
  /** 用量统计：金额显示币种与汇率、请求日志列、趋势图样式 */
  usageDisplay?: import("@/types").UsageDisplaySettings;
}

export type ToolCallsLevel = "none" | "summary" | "full";

export interface McpSettings {
  /** HTTP 方式的 MCP 服务（stdio 方式不受影响） */
  httpEnabled: boolean;
  port: number;
  /** 允许局域网访问（监听 0.0.0.0），开启时强制认证 */
  allowLan: boolean;
  authEnabled: boolean;
  /** 工具默认返回的工具调用细节 */
  toolCallsDefault: ToolCallsLevel;
}

export interface RetrievalSettings {
  autoSync: boolean;
  syncIntervalMinutes: number;
  syncOnStartup: boolean;
  gapMinutes: number;
  partChars: number;
  defaultTopK: number;
  perSession: number;
  halfLifeDays: number;
  sameProjectBoost: number;
  mcp: McpSettings;
  /** 08 第七节：记忆检索的各项优化，每项单独开关 */
  features: RetrievalFeatures;
  /** 用户加的中英术语对照：每行一组，用 | 分隔 */
  glossary: string[];
}

export interface RetrievalFeatures {
  timeRoute: boolean;
  entityRoute: boolean;
  expand: boolean;
  fold: boolean;
  rerank: boolean;
  glossary: boolean;
}

export interface MemoryDirInfo {
  id: AppId;
  resolvedDir: string;
  defaultDir: string;
  /** 实际读取的位置 */
  reading: string[];
  exists: boolean;
}

export interface AgentDirInfo {
  id: AppId;
  /** 当前生效的目录 */
  resolvedDir: string;
  /** 不指定时的目录（环境变量或默认） */
  defaultDir: string;
  /** 实际扫描会话的目录 */
  sessionRoots: string[];
  exists: boolean;
}

export interface AppSettingsPayload {
  settings: AppSettings;
  agents: AgentDirInfo[];
  /** 支持读取记忆的 Agent 的记忆目录 */
  memories: MemoryDirInfo[];
}

export const settingsApi = {
  get: () => invoke<AppSettingsPayload>("get_app_settings"),
  save: (settings: AppSettings) => invoke<AppSettingsPayload>("save_app_settings", { settings }),
  pickDirectory: (defaultPath?: string) => invoke<string | null>("pick_directory", { defaultPath }),
  /** 用系统浏览器打开 http(s) 链接（MCP / Skill 页的主页、文档、仓库链接） */
  async openExternal(url: string): Promise<void> {
    try {
      const u = new URL(url);
      const scheme = u.protocol.replace(":", "").toLowerCase();
      if (scheme !== "http" && scheme !== "https") {
        throw new Error("Unsupported URL scheme");
      }
    } catch {
      throw new Error("Invalid URL");
    }
    await invoke("open_external", { url });
  },
};
