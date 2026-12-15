// 主动层（后端 memory/proactive.rs、memory/brief.rs、memory/work.rs）：此刻、需要你、事、建议、简报、设置。
// 全部从各 Agent 的对话和记忆里自动分析出来，用户只对卡片表态，没有手动建待办。
import { memoryCall } from "./memories";

export type CardKind =
  | "ask"
  | "promise"
  | "looks_done"
  | "basis_changed"
  | "stalled"
  | "learned"
  | "repeat_work"
  | "dream"
  | "skill"
  | "orphan"
  | "repeat_pitfall"
  | "implied_thread"
  | "doc_waiting";

export const NEEDS_KINDS: CardKind[] = ["ask", "promise", "looks_done", "basis_changed", "stalled", "learned"];
export const IDEA_KINDS: CardKind[] = ["repeat_work", "dream", "skill", "orphan", "repeat_pitfall", "implied_thread", "doc_waiting"];

/** 卡片上的按钮 */
export type CardAction = "answer" | "dismiss" | "mute" | "done" | "keep" | "drop" | "review" | "open" | "view" | "more" | "nope" | "track" | "rule" | "skill" | "handoff";

export interface CardSource {
  agent?: string | null;
  agentName?: string | null;
  /** `<agent>:<会话 ID>` */
  sessionId?: string | null;
  at?: number | null;
  /** 所属项目（工作区 / 文件夹）的名字；不属于某个项目时为空 */
  project?: string | null;
  /** 项目归属的 key（`space:<空间>` / `dir:<目录>`；不属于某个项目是空串），筛选和分组用 */
  projectKey?: string | null;
  threadTitle?: string | null;
}

export interface ProCard {
  cardId: string;
  grp: "needs_you" | "idea";
  kind: CardKind;
  threadId?: string | null;
  loopId?: string | null;
  title: string;
  reason: string;
  evidence: Array<Record<string, unknown>> | null;
  /** 按钮（后端定的顺序：第一个是主按钮） */
  actions: CardAction[] | null;
  score: number;
  status: string;
  feedback?: string | null;
  createdAt: number;
  source: CardSource;
  quote?: string | null;
}

export interface ProThread {
  threadId: string;
  spaceId?: string | null;
  projectDir?: string | null;
  project: string;
  projectKey?: string | null;
  title: string;
  progress?: string | null;
  nextStep?: string | null;
  blocker?: string | null;
  status: "active" | "waiting" | "idle" | "done" | "dropped" | "merged";
  horizon: "short" | "long";
  /** Agent → 次数 */
  agents: Record<string, number>;
  sessions: number;
  days: number;
  memoryIds: string[];
  docAnchor?: string | null;
  userLocked: string[];
  firstSeenAt: number;
  lastTouchedAt: number;
  closedAt?: number | null;
  closedBy?: string | null;
  closeNote?: string | null;
  last?: { sessionId?: string | null; agent?: string | null; at: number; text?: string | null };
  openLoops: number;
}

export interface ProEvent {
  eventId: string;
  at: number;
  kind: "touch" | "loop" | "status" | "merge" | "rename" | "feedback" | "summary" | "undo";
  actor: string;
  sessionId?: string | null;
  agent?: string | null;
  activityId?: string | null;
  text?: string | null;
  undone: boolean;
  undoable: boolean;
}

export interface ProLoop {
  loopId: string;
  threadId: string;
  kind: "ask" | "promise";
  text: string;
  who: string;
  dueOn?: string | null;
  status: "open" | "answered" | "done" | "dropped" | "expired";
  evidence: Array<{ seg?: string; session?: string; quote?: string | null }>;
  seenAt?: number | null;
  createdAt: number;
}

export interface ThreadDetail {
  thread: ProThread;
  events: ProEvent[];
  conclusionEventId?: string | null;
  loops: ProLoop[];
  memories: { memoryId: string; title: string; kind: string; status: string; verifyStatus: string }[];
  cards: ProCard[];
}

export interface NowSession {
  sessionId: string;
  agent: string;
  agentName: string;
  project: string;
  projectKey?: string | null;
  what: string;
  threadId?: string | null;
  threadTitle?: string | null;
  at: number;
}

export interface ProOverview {
  level: ProLevel;
  now: { sessions: NowSession[]; notes: string[] };
  needs: ProCard[];
  threads: ProThread[];
  ideas: ProCard[];
  badge: number;
  brief?: { reportId: string; title?: string | null; createdAt: number } | null;
  backfillNeeded: boolean;
}

export type ProLevel = "off" | "low" | "default" | "high";

export interface PushEvent {
  id: string;
  kind: "brief" | "needs_you" | "long_weekly";
  time: string;
  days: "everyday" | "weekdays" | "monday";
  include: string[];
  to: { chat: boolean; notify: boolean };
  enabled: boolean;
}

export interface ProSettings {
  level: ProLevel;
  quietHours: [string, string] | string[];
  pushes: PushEvent[];
  instantAsk: boolean;
  briefPrompt: string;
  kinds: Record<string, boolean>;
  inject: boolean;
  home: boolean;
  quickPrompts: boolean;
  backfillDoneAt?: number | null;
  restored?: Record<string, number>;
}

export interface BriefItem {
  reportId: string;
  title?: string | null;
  content: string;
  createdAt: number;
  model?: string | null;
  tokensIn?: number | null;
  tokensOut?: number | null;
  pushed: boolean;
}

export interface BriefJob {
  running: boolean;
  reportId?: string;
  error?: string;
  startedAt?: number;
  finishedAt?: number;
}

export interface FeedbackRow {
  kind: CardKind;
  group: "needs_you" | "idea";
  total: number;
  handled: number;
  rejected: number;
  more: number;
  demoted: boolean;
  enabled: boolean;
}

export interface BackfillEstimate {
  days: number;
  rows: number;
  projects: number;
  calls: number;
  inputTokens: number;
  outputTokens: number;
  done?: number | null;
}

export interface BackfillStatus {
  running: boolean;
  done?: number;
  total?: number;
  threads?: number;
  error?: string;
  startedAt?: number;
  finishedAt?: number;
}

export interface ProRun {
  runId: string;
  at: number;
  trigger: string;
  read: Record<string, unknown> | null;
  produced: Record<string, unknown> | null;
  tokensIn?: number | null;
  tokensOut?: number | null;
  status: string;
  error?: string | null;
}

export const proactiveApi = {
  overview: () => memoryCall<ProOverview>("proactiveOverview"),
  home: () => memoryCall<{ items: ProCard[]; total: number }>("proactiveHome"),
  quickPrompts: () => memoryCall<{ prompts: string[] }>("proactiveQuickPrompts"),
  badge: () => memoryCall<number>("proactiveBadge"),
  thread: (id: string) => memoryCall<ThreadDetail>("proactiveThread", { id }),
  cardAct: (id: string, action: CardAction) => memoryCall<{ eventId: string; threadId?: string; proposalId?: string }>("proactiveCardAct", { id, action }),
  threadAct: (id: string, action: string, extra?: Record<string, unknown>) => memoryCall<{ eventId: string }>("proactiveThreadAct", { id, action, ...extra }),
  /** removed：为那次动作新开、撤销时删掉的事（界面开着它的抽屉就关掉） */
  undo: (eventId: string) => memoryCall<{ undone: string; unmuteKind?: string; removed?: string }>("proactiveUndo", { eventId }),
  handoff: (id: string) => memoryCall<{ text: string }>("proactiveHandoff", { id }),
  refresh: () => memoryCall<Record<string, unknown>>("proactiveRefresh"),
  feedback: () => memoryCall<FeedbackRow[]>("proactiveFeedback"),
  restoreKind: (kind: string) => memoryCall<boolean>("proactiveRestoreKind", { kind }),
  injectPreview: (cwd?: string) => memoryCall<{ cwd?: string | null; text?: string | null }>("proactiveInjectPreview", { cwd }),
  runs: (limit = 30) => memoryCall<ProRun[]>("proactiveRuns", { limit }),
  settings: () => memoryCall<ProSettings>("proactiveSettings"),
  saveSettings: (settings: ProSettings) => memoryCall<ProSettings>("proactiveSaveSettings", { settings }),
  briefs: (limit = 30) => memoryCall<{ briefs: BriefItem[]; job: BriefJob }>("proactiveBriefs", { limit }),
  generateBrief: () => memoryCall<BriefJob>("proactiveBriefGenerate"),
  pushTest: (id: string) => memoryCall<{ delivered?: string[]; silent?: boolean; skipped?: string }>("proactivePushTest", { id }),
  backfillEstimate: () => memoryCall<BackfillEstimate>("proactiveBackfillEstimate"),
  backfillStart: () => memoryCall<BackfillStatus>("proactiveBackfillStart"),
  backfillStatus: () => memoryCall<BackfillStatus>("proactiveBackfillStatus"),
};

/** 聊天里的问句：字符串（回答末尾的追问）或 {text, link}（推送消息下面的，带 link 的点了直接跳） */
export type Followup = string | { text: string; link?: string };
export const followupText = (f: Followup) => (typeof f === "string" ? f : f.text);
