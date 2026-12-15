// 「对话」助手（后端 memory/assistant.rs）：单一对话，可以切新话题、清空历史。
// 发消息后后台回答（流式），界面轮询 poll 拿正在生成的正文和工具调用；离开页面也会跑完。
import { memoryCall } from "./memories";
import type { Followup } from "./proactive";

export interface ChatTool {
  name: string;
  /** 一行摘要（查询词、日期…） */
  arg?: string | null;
  /** 完整输入 */
  args?: unknown;
  /** 结果（截断） */
  result?: string | null;
  ok?: boolean;
  status?: "running" | "done";
}

export interface ChatMessage {
  id: number;
  topic: number;
  /** summary = 自动压缩的摘要；topic = 新话题分隔；proactive = 智忆主动推送（定时简报、即时的待你拍板） */
  role: "user" | "assistant" | "summary" | "topic" | "proactive";
  content: string;
  tools: ChatTool[];
  compressed: boolean;
  error: boolean;
  createdAt: number;
  /** 回答的用量（旧记录、用户消息为空）；缓存为 0 表示接口没报或没命中。智忆主动消息的 model 是推送名 */
  usage?: ChatUsage | null;
  /** 回答末尾的追问 / 推送消息下面的问句（带 link 的点了直接跳） */
  followups?: Followup[];
}

export interface ChatUsage {
  /** 输入 Token（含命中缓存的部分） */
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  model?: string | null;
  thinking?: string | null;
}

/** 正在进行的回答 */
export interface ChatLive {
  running: boolean;
  userId?: number;
  text?: string;
  tools?: ChatTool[];
  startedAt?: number;
}

export interface ChatHistory {
  messages: ChatMessage[];
  topic: number;
  more: boolean;
  /** 对话用的模型（没选时为空） */
  model?: string | null;
  live: ChatLive;
}

export const chatApi = {
  history: (before?: number, limit = 200) => memoryCall<ChatHistory>("chatHistory", { before, limit }),
  /** 发出消息，立刻返回这条用户消息；回答在后台进行 */
  /** topicMessage：距上次对话超过 30 分钟时后端先插的新话题分隔 */
  send: (text: string) => memoryCall<{ user: ChatMessage; topicMessage?: ChatMessage | null }>("chatSend", { text }),
  poll: () => memoryCall<ChatLive>("chatPoll"),
  stop: () => memoryCall<{ stopping: boolean }>("chatStop"),
  newTopic: () => memoryCall<{ topic: number; created: boolean; message?: ChatMessage }>("chatNewTopic"),
  clear: () => memoryCall<{ deleted: number }>("chatClear"),
};

/** 回答正文里的应用内链接：`mnemo:go/<页面>?参数`、`mnemo:memory/<记忆 ID>` */
export interface ChatTarget {
  page: "dashboard" | "chat" | "memory" | "history" | "daily" | "reports" | "dream" | "settings" | "profile" | "proactive";
  tab?: "native" | "wiki" | "all";
  memoryId?: string;
  session?: string;
  date?: string;
  reportId?: string;
  section?: string;
  /** 设置页里的分页（如 mcp → traces） */
  settingsTab?: string;
  /** 主动页：打开某件事（wt_…）/ 某个分页（needs / threads / ideas / brief / settings） */
  thread?: string;
  proTab?: string;
}

const PAGES = new Set<ChatTarget["page"]>(["dashboard", "chat", "memory", "history", "daily", "reports", "dream", "settings", "profile", "proactive"]);

export function parseMnemoLink(url: string): ChatTarget | null {
  const memory = /^mnemo:memory\/([^?#\s]+)/i.exec(url);
  if (memory) return { page: "memory", tab: "all", memoryId: decodeURIComponent(memory[1]) };
  const go = /^mnemo:go\/([a-z_]+)(?:\?(.*))?$/i.exec(url.trim());
  if (!go) return null;
  const page = go[1].toLowerCase() as ChatTarget["page"];
  if (!PAGES.has(page)) return null;
  const q = new URLSearchParams(go[2] ?? "");
  const tab = q.get("tab");
  return {
    page,
    tab: tab === "native" || tab === "wiki" || tab === "all" ? tab : undefined,
    memoryId: q.get("id") && page === "memory" ? q.get("id")! : undefined,
    session: q.get("session") ?? undefined,
    date: q.get("date") ?? undefined,
    reportId: page === "reports" ? (q.get("id") ?? undefined) : undefined,
    section: q.get("section") ?? undefined,
    settingsTab: page === "settings" ? (q.get("tab") ?? undefined) : undefined,
    thread: page === "proactive" ? (q.get("thread") ?? undefined) : undefined,
    proTab: page === "proactive" ? (q.get("tab") ?? undefined) : undefined,
  };
}
