// 超级记忆大脑：每日笔记、空间、Vault、身份与规则、Wiki、Dreaming、
// 连接器（REST / CLI）。后端入口同记忆体系：memory_call（src-tauri/src/memory/api.rs）
import type { MemoryItem, ModelRef } from "@/lib/api/memories";
import { memoryCall } from "@/lib/api/memories";

/** 后台活动（memory/activity.rs）：同一来源同一小时合成一条 */
export interface BackgroundEvent {
  time: number;
  kind: "daily" | "dream" | "write" | "native" | "recall" | "mcp" | "report" | "hygiene" | "memory" | "proactive";
  title: string;
  detail: string;
  status: "ok" | "failed" | "running" | "warning";
  /** 应用内链接 mnemo:go/… / mnemo:memory/… */
  link?: string | null;
}

/** 动态：一次对话 / 一次搜索 / 记下的一条（memory/activity.rs feed） */
export interface FeedItem {
  time: number;
  kind: "chat" | "search" | "memory";
  title: string;
  detail: string;
  status?: "ok" | "failed" | "running" | "warning";
  link?: string | null;
  /** 谁做的：Agent 名 / 对话助手 / 从对话提取 */
  agentName?: string;
  agent?: string;
  project?: string | null;
  sessionId?: string;
  /** 对话还没整理，标题和结果是原话截的 */
  raw?: boolean;
}

export interface ProfileAvatar {
  dataUrl: string | null;
  updatedAt?: number | null;
}

// ── 每日笔记 ──
export interface NoteTopic {
  title: string;
  isUpdate: boolean;
  /** 同一主题的「更新 —」段数 */
  updates: number;
  anchor: string;
}

export interface CalendarDay {
  topics: NoteTopic[];
  hasHuman: boolean;
  extractions: number;
  sessions: number;
  agents: Record<string, number>;
  /** 没有笔记时的会话主话题预览 */
  preview: string[];
  dreamed: boolean;
  note: boolean;
}
export type NotesCalendar = Record<string, CalendarDay>;

export interface NoteExtraction {
  kind: string;
  salience: string;
  text: string;
  claim?: string | null;
  quote?: string | null;
  sources: string[];
}

export interface NoteSection {
  title: string;
  kind: "topic" | "update" | "extraction" | "meta";
  topic: string;
  anchor: string;
  time?: string | null;
  runId?: string | null;
  bullets: string[];
  extractions: NoteExtraction[];
  supersedes: string[];
  line: number;
}

export interface NoteSession {
  sessionKey?: string | null;
  sessionId: string;
  agent: string;
  title: string;
  projectDir?: string | null;
  firstAt?: number | null;
  lastAt?: number | null;
  firstMessage?: number | null;
  segments: number;
}

export interface DayNote {
  date: string;
  content: string;
  hash: string;
  path: string;
  exists: boolean;
  sections: NoteSection[];
  topics: NoteTopic[];
  items: MemoryItem[];
  sessions: NoteSession[];
  segments: { total: number; extracted: number };
}

export interface DailyRun {
  runId: string;
  date: string;
  trigger: string;
  segments: number;
  topics: number;
  memories: number;
  model?: string | null;
  tokensIn?: number | null;
  tokensOut?: number | null;
  status: string;
  error?: string | null;
  createdAt: number;
}

// ── 空间 / Vault ──
export interface Space {
  spaceId: string;
  name: string;
  description?: string | null;
  projectDirs: string[];
  createdAt: number;
  updatedAt: number;
}
export interface SpaceOverview extends Space {
  memories: number;
  wikiPages: number;
}
export interface VaultInfo {
  root: string;
  default: string;
  custom?: string | null;
  watch: { watching: boolean; root?: string | null; error?: string | null; recent?: { at: number; path: string; message: string }[] };
}

// ── 身份与规则 ──
export type CardKey = "user" | "identity" | "soul" | "agents";
export interface ProfileCard {
  /** user / identity / soul / agents，空间规则是 space:<id> */
  key: string;
  path: string;
  rel: string;
  content: string;
  hash: string;
  exists: boolean;
  space?: Space;
  /** 文件最后修改时间（毫秒） */
  updatedAt?: number | null;
}
export type SyncMode = "managed_block" | "standalone_file" | "workspace_files" | "hook_only";
export interface ProfileTarget {
  def: { agent: string; name: string; modes: SyncMode[]; category: "coding" | "chat"; defaultPath: string; projectFile?: string | null };
  state: { agent: string; enabled: boolean; mode: SyncMode; targetPath?: string | null; backupPath?: string | null; lastSyncedHash?: string | null; lastSyncedAt?: number | null; lastError?: string | null; projectRules: boolean };
  path: string;
  exists: boolean;
  upToDate: boolean;
  drift: boolean;
}
export interface DiffLine {
  op: " " | "+" | "-";
  text: string;
}
export interface ProfilePreview {
  mode: SyncMode;
  files: { path: string; exists: boolean; diff: DiffLine[]; changed: boolean }[];
  compiled?: string;
  /** hook_only：首轮注入的精简契约 */
  inject?: string;
}

// ── Wiki ──
export interface WikiPage {
  pageId: string;
  spaceId: string;
  slug: string;
  title: string;
  summary?: string | null;
  filePath: string;
  sources: string[];
  tags: string[];
  humanEdited: boolean;
  lastDreamId?: string | null;
  updatedAt: number;
  /** 08：这页回答的问题（有的叫问题页） */
  question?: string | null;
  /** 08：所在文件夹（只是归类） */
  folder?: string | null;
  /** 08：Dreaming 最近一次把变化并进这页的时间 */
  refreshedAt?: number | null;
  /** 08：有多少条新知识还没并入（列表和页头都有） */
  pending?: number;
  stale?: boolean;
}
/** 08：按问题搜页 */
export interface WikiSearchHit {
  pageId: string;
  title: string;
  question?: string | null;
  folder?: string | null;
  space: string;
  snippet: string;
  stale: boolean;
  pending: number;
}
export interface WikiVersion {
  version: number;
  createdAt: number;
  by: string;
  size: number;
}
export interface WikiPageView {
  contentSource?: "OpenViking" | "local" | "pending" | "offline" | "missing";
  page: WikiPage;
  content: string;
  body: string;
  hash: string;
  path: string;
  /** 05：Wiki 检查出的这一页的问题 */
  issues?: WikiIssue[];
  outlinks: { title: string; pageId?: string | null }[];
  backlinks: { title: string; pageId: string; spaceId: string }[];
  evidence: MemoryItem[];
  /** 08：新鲜度、历史版本数 */
  pending?: number;
  stale?: boolean;
  versions?: number;
}
/** 05：Wiki 检查出的问题 */
export interface WikiIssue {
  kind: "broken_link" | "orphan" | "invalid_evidence" | "all_evidence_invalid" | "stale" | "duplicate" | "duplicate_slug";
  detail: string;
  refs: string[];
}
export interface WikiGraph {
  nodes: { id: string; title: string; spaceId?: string; degree: number; ghost: boolean }[];
  edges: { from: string; to: string }[];
}

// ── Dreaming ──
export interface DreamSettings {
  enabled: boolean;
  allDay: boolean;
  windowStart: string;
  windowEnd: string;
  weekdays: number[];
  idleMinutes: number;
  quietMinutes: number;
  minChanges: number;
  /** 距上次成功至少间隔这么多小时才自动启动（0 = 不限） */
  minIntervalHours?: number;
  /** 待并入观察或疑似过期脏条目门槛 */
  minDirty?: number;
  acOnly: boolean;
  /** 自动运行时是否开启逐条读代码的模型核验（默认关闭） */
  autoCodeVerify?: boolean;
  /** 兼容旧配置文件，不再使用 */
  maxSteps: number;
  /** 核验时每条记忆最多几轮模型请求：每批预算 = 条数 × 这个数 */
  roundsPerMemory: number;
  /** 每晚最多几轮，0 = 不限 */
  maxRounds: number;
  /** 单次防死循环请求安全丝，0 = 不限 */
  maxCalls?: number;
  /** 只核验最近这么多天发生的（更早的最近用到才核验），0 = 全部 */
  verifyRecentDays: number;
  maxSessions: number;
  dailyTokenBudget: number;
}
export interface DreamMetrics {
  ruleHandled: number;
  llmHandled: number;
  llmCalls: number;
  batchCalls: number;
  anchorChecked: number;
  anchorFlagged: number;
  anchorRestored: number;
  v1Skipped: number;
  consolidateRule: number;
  consolidateLlm: number;
  wikiSkipped: number;
  wikiLlm: number;
  promoteSkipped: number;
  promoteLlm: number;
  conflictsRaised: number;
}
export interface DreamRun {
  dreamId: string;
  triggerKind: "idle_schedule" | "manual" | "external" | "page";
  scopeSpaceId?: string | null;
  status: "running" | "paused" | "completed" | "failed" | "canceled" | "rolled_back";
  phase: "scan" | "fact_check" | "wiki" | "consolidate" | "promote" | "done";
  progressPct: number;
  model?: string | null;
  sessionsRead: number;
  memoriesChecked: number;
  mismatchesFound: number;
  wikiPagesTouched: number;
  proposalsCreated: number;
  tokensIn: number;
  tokensOut: number;
  /** 输入里缓存命中的部分（含在 tokensIn 里，按缓存价计费） */
  tokensCache?: number;
  error?: string | null;
  startedAt: number;
  endedAt?: number | null;
  /** 05：检索回放（开始前 / 结束后） */
  eval?: DreamEval | null;
  /** 「41/50 → 43/50」 */
  evalLabel?: string | null;
  /** 05：备份过期已删除，之后不能回滚 */
  backupPurgedAt?: number | null;
  /** 可观测指标（零 Token 拦截、调用次数、冲突数） */
  metrics?: DreamMetrics | null;
}
export interface ReplayQuestion {
  query: string;
  memoryId: string;
  beforeRank?: number | null;
  afterRank?: number | null;
  afterVia?: string | null;
  /** 08：successor = 由取代它的命中 / observation = 由观察接替 / folded = 折叠进了同源的另一条 */
  afterViaKind?: "successor" | "observation" | "folded" | null;
  /** 目标这次被有意移出检索（与事实不符 / 已归档 / 已作废 / 已过时） */
  removed?: string | null;
  /** 整理前 / 后这道题的前 5（记忆 ID） */
  beforeTop?: string[];
  afterTop?: string[];
}
export interface DreamEval {
  skipped?: string;
  before?: { hit: number; total: number; meanRank: number };
  after?: { hit: number; total: number; meanRank: number };
  /** 去掉被有意移出的题后的之前成绩（和 after 同一批题） */
  beforeKept?: { hit: number; total: number; meanRank: number };
  lost: ReplayQuestion[];
  removed?: ReplayQuestion[];
  questions: ReplayQuestion[];
  worse: boolean;
}
export interface DreamGate {
  key: "enabled" | "model" | "window" | "cooldown" | "idle" | "quiet" | "changes" | "power" | "budget";
  ok: boolean;
  detail: string;
}
export interface DreamStatus {
  running?: DreamRun | null;
  paused: boolean;
  /** 模型接口出错、正在重试（运行中才有） */
  retrying?: { attempt: number; max: number; error: string; waitSecs: number; at: number } | null;
  last?: DreamRun | null;
  pendingProposals: number;
  pendingConflicts?: number;
  todayTokens: number;
  settings: DreamSettings;
  gates: { gates: DreamGate[]; ready: boolean };
  /** 外部 AI 的运行：信箱状态和邀请语 */
  external?: { mailbox?: DreamMailbox | null; invite: string } | null;
}
/** 外部 AI 信箱：智忆出到第几轮、对方有没有来领 / 交 */
export interface DreamMailbox {
  turn: number;
  askedAt: number;
  answeredAt?: number | null;
  fetchedAt?: number | null;
  agent?: string | null;
  /** 这一轮还在等外部 AI 交答 */
  waiting: boolean;
  /** 当前轮次模式：批包 JSON 或工具循环 */
  mode?: "batch_json" | "tools";
}
export interface DreamStep {
  seq: number;
  phase: string;
  kind: "thought" | "tool_call" | "tool_result" | "decision" | "batch_start" | "batch_done" | "wiki_done";
  tool?: string | null;
  summary: string;
  payload?: unknown;
  at: number;
}
export interface ProfileBootstrapPreview {
  files: { agent: string; label: string; path: string; chars: number }[];
  memories: number;
  model?: string | null;
}

export interface ProfileBootstrapStatus {
  status: "idle" | "running" | "done" | "failed";
  startedAt?: number;
  finishedAt?: number;
  error?: string;
  proposals?: string[];
  sources?: string[];
  tokensIn?: number;
  tokensOut?: number;
}

export interface DreamProposal {
  id: string;
  dreamId: string;
  /** memory_edit：深度整合对人工记录的修改建议（target 是记忆 ID） */
  kind: "user_md" | "soul_md" | "agents_md" | "identity_md" | "memory_conflict" | "memory_edit" | "wiki_delete" | "wiki_edit" | "wiki_question";
  target: string;
  title: string;
  reason: string;
  body: {
    before?: string;
    after?: string;
    diff?: DiffLine[];
    memories?: { id: string; title: string; description?: string; date?: string; owner: string; kind: string; agent?: string | null; verify?: string; trust?: number }[];
    options?: { label: string; action: "keep" | "mismatch" | "coexist" | "retire_all"; id: string }[];
    conflictPoint?: string;
    recommendedId?: string | null;
    evidence?: unknown[];
    /** wiki_delete：内容合并进了哪一页 */
    mergedInto?: string | null;
    /** wiki_edit / wiki_question：哪一页 */
    pageId?: string;
  };
  /** replaced = 被同一文件更新的提议替换；void = 所属 Dreaming 已回滚 */
  status: "pending" | "approved" | "rejected" | "replaced" | "void";
  createdAt: number;
  resolvedAt?: number | null;
  /** 05：拒绝原因（进否决账本） */
  resolveNote?: string | null;
}
export interface DreamDetail {
  run: DreamRun;
  steps: DreamStep[];
  /** 步骤太多时省略掉的最早几步 */
  stepsOmitted?: number;
  files: { path: string; created: boolean; diff: DiffLine[] }[];
  memories: { id: string; title?: string | null; before?: { status: string; verify: string; trust: number; archived?: boolean } | null; after?: { status: string; verify: string; trust: number; note?: string | null; archived?: boolean; supersededBy?: string | null } | null }[];
  proposals: DreamProposal[];
}
export interface DreamBrief {
  last?: DreamRun | null;
  recent: DreamRun[];
  pendingProposals: number;
  pendingByKind: Record<string, number>;
  mismatches: number;
  running?: string | null;
}

// ── 连接器 ──
export interface RestInfo {
  enabled: boolean;
  port: number;
  base: string;
  status: { running: boolean; bind?: string | null; port?: number | null; error?: string | null; requests: number };
  token?: string | null;
  examples: Record<"health" | "search" | "append" | "wiki", string>;
  endpoints: string[];
}
export interface CliStatus {
  path: string;
  installed: boolean;
  target?: string | null;
  binary?: string | null;
  upToDate: boolean;
  onPath: boolean;
  examples: string[];
}

export const brainApi = {
  // 每日笔记
  calendar: (since: string, until: string) => memoryCall<NotesCalendar>("calendar", { since, until }),
  day: (date: string) => memoryCall<DayNote>("day", { date }),
  /** 某天智忆在后台对记忆做过的事（新的在前） */
  background: (date: string) => memoryCall<BackgroundEvent[]>("background", { date }),
  feed: (date: string) => memoryCall<FeedItem[]>("feed", { date }),
  saveDay: (date: string, content: string, baseHash?: string) => memoryCall<{ hash: string; message: string }>("saveDay", { date, content, baseHash }),
  fillDay: (date: string) => memoryCall<{ segments: number; message?: string }>("fillDay", { date }),
  resolveSource: (source: string) => memoryCall<{ sessionId: string; sessionKey?: string | null; messageIndex?: number | null } | null>("resolveSource", { source }),
  recentRuns: (limit = 20) => memoryCall<DailyRun[]>("recentRuns", { limit }),
  pending: () => memoryCall<{ date: string; segments: number }[]>("pending"),
  // 向量检索模型
  setVectorModel: (ref: ModelRef | null, consent = false) => memoryCall<unknown>("setVectorModel", { providerId: ref?.providerId ?? null, modelId: ref?.modelId ?? null, consent }),
  // 空间
  spaces: () => memoryCall<SpaceOverview[]>("spaces"),
  saveSpace: (id: string | null, name: string, description: string | null, projectDirs: string[]) => memoryCall<Space>("saveSpace", { id, name, description, projectDirs }),
  mergeSpace: (from: string, into: string) => memoryCall<Space>("mergeSpace", { from, into }),
  deleteSpace: (id: string) => memoryCall<boolean>("deleteSpace", { id }),
  // Vault
  vault: () => memoryCall<VaultInfo>("vault"),
  relocateVault: (dir: string | null) => memoryCall<{ root: string; copied: number; previous: string }>("relocateVault", { dir }),
  rescanVault: () => memoryCall<{ root: string; changed: string[] }>("rescanVault"),
  // 身份与规则
  /** 从现有 Agent 生成：会读哪些材料 */
  profileBootstrapPreview: () => memoryCall<ProfileBootstrapPreview>("profileBootstrapPreview"),
  /** 后台生成四张卡片的修改提议（人确认后才写） */
  profileBootstrap: () => memoryCall<ProfileBootstrapStatus>("profileBootstrap"),
  profileBootstrapStatus: () => memoryCall<ProfileBootstrapStatus>("profileBootstrapStatus"),
  profileAvatar: () => memoryCall<ProfileAvatar>("profileAvatar"),
  profileAvatarSet: (dataUrl: string) => memoryCall<ProfileAvatar>("profileAvatarSet", { dataUrl }),
  profileAvatarClear: () => memoryCall<ProfileAvatar>("profileAvatarClear"),
  profileCards: () => memoryCall<{ cards: ProfileCard[]; spaces: ProfileCard[]; pendingProposals: number }>("profileCards"),
  saveProfileCard: (key: string, content: string, baseHash?: string) => memoryCall<{ hash: string; resynced: number }>("saveProfileCard", { key, content, baseHash }),
  profileTargets: () => memoryCall<ProfileTarget[]>("profileTargets"),
  configureProfileTarget: (agent: string, patch: { enabled?: boolean; mode?: SyncMode; path?: string | null; projectRules?: boolean }) => memoryCall<ProfileTarget["state"]>("configureProfileTarget", { agent, ...patch }),
  previewProfileTarget: (agent: string, mode?: SyncMode, enable = true) => memoryCall<ProfilePreview>("previewProfileTarget", { agent, mode, enable }),
  // Wiki
  wikiPages: (spaceId?: string) => memoryCall<WikiPage[]>("wikiPages", { spaceId }),
  wikiPage: (id: string) => memoryCall<WikiPageView>("wikiPage", { id }),
  saveWikiPage: (id: string, content: string, baseHash?: string) => memoryCall<WikiPageView>("saveWikiPage", { id, content, baseHash }),
  /** 08：新建问题页（名字、问题、文件夹；正文等 Dreaming 生成） */
  createWikiPage: (spaceId: string, title: string, opts?: { question?: string; folder?: string; body?: string }) => memoryCall<WikiPage>("createWikiPage", { spaceId, title, ...opts }),
  setWikiQuestion: (id: string, question: string) => memoryCall<WikiPageView>("setWikiQuestion", { id, question }),
  moveWikiPage: (id: string, folder: string | null) => memoryCall<WikiPage>("moveWikiPage", { id, folder }),
  wikiVersions: (id: string) => memoryCall<WikiVersion[]>("wikiVersions", { id }),
  wikiVersion: (id: string, version: number) => memoryCall<{ version: number; createdAt: number; by: string; content: string; diff: DiffLine[] }>("wikiVersion", { id, version }),
  restoreWikiVersion: (id: string, version: number) => memoryCall<WikiPageView>("restoreWikiVersion", { id, version }),
  searchWikiPages: (query: string, spaceId?: string) => memoryCall<WikiSearchHit[]>("searchWikiPages", { query, spaceId }),
  wikiFolders: () => memoryCall<string[]>("wikiFolders"),
  /** 立即生成：单独跑一次只针对这一页的 Dreaming */
  generateWikiPage: (id: string) => memoryCall<{ dreamId: string }>("generateWikiPage", { id }),
  deleteWikiPage: (id: string) => memoryCall<boolean>("deleteWikiPage", { id }),
  wikiGraph: (spaceId?: string) => memoryCall<WikiGraph>("wikiGraph", { spaceId }),
  // Dreaming
  dreamStatus: () => memoryCall<DreamStatus>("dreamStatus"),
  dreamBrief: () => memoryCall<DreamBrief>("dreamBrief"),
  dreamStart: (spaceId?: string | null) => memoryCall<{ dreamId: string }>("dreamStart", { spaceId }),
  dreamInvite: (spaceId?: string | null) => memoryCall<{ dreamId: string; invite: string }>("dreamInvite", { spaceId }),
  dreamPause: () => memoryCall<unknown>("dreamPause"),
  dreamResume: (id?: string) => memoryCall<unknown>("dreamResume", { id }),
  dreamCancel: () => memoryCall<unknown>("dreamCancel"),
  dreamRuns: (limit = 50) => memoryCall<DreamRun[]>("dreamRuns", { limit }),
  dreamRun: (id: string, after = 0) => memoryCall<DreamDetail>("dreamRun", { id, after }),
  dreamRollback: (id: string) => memoryCall<{ message: string; memories: number; files: number; skipped: string[] }>("dreamRollback", { id }),
  dreamProposals: (status?: string, dreamId?: string) => memoryCall<DreamProposal[]>("dreamProposals", { status, dreamId }),
  resolveProposal: (id: string, approve: boolean, opts?: { content?: string; choice?: number; note?: string }) => memoryCall<{ message: string }>("resolveProposal", { id, approve, ...opts }),
  /** 05：Wiki 检查（规则），page_id → 问题 */
  wikiCheck: (spaceId?: string) => memoryCall<Record<string, WikiIssue[]>>("wikiCheck", { spaceId }),
  // 连接器
  restInfo: (reveal = false) => memoryCall<RestInfo>("restInfo", { reveal }),
  regenerateRestToken: () => memoryCall<RestInfo>("regenerateRestToken"),
  cliStatus: () => memoryCall<CliStatus>("cliStatus"),
  installCli: () => memoryCall<CliStatus>("installCli"),
  uninstallCli: () => memoryCall<CliStatus>("uninstallCli"),
  setVerify: (id: string, verifyStatus: "unverified" | "verified" | "fact_mismatch", note?: string) => memoryCall<MemoryItem>("setVerify", { id, verifyStatus, note }),
};
