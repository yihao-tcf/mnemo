// 记忆体系（后端 src-tauri/src/memory/，入口 memory_call）
import { invoke } from "@tauri-apps/api/core";
import type { AiModelConfig, AiProviderType, ModelProbeResult, ThinkingStyle } from "@/lib/ai/ai";

export const memoryCall = <T>(action: string, args?: unknown) => invoke<T>("memory_call", { action, args: args ?? null });

// ── 模型服务 ──
export interface LlmProvider {
  id: string;
  name: string;
  type: AiProviderType;
  baseUrl: string;
  hasKey: boolean;
  models: AiModelConfig[];
  enabled: boolean;
  vendor: string | null;
  thinkingStyle: ThinkingStyle;
  echoReasoning: boolean;
  updatedAt: number;
}

/** apiKey：undefined = 不修改，null / 空串 = 清除 */
export interface LlmProviderInput {
  name: string;
  type: AiProviderType;
  baseUrl: string;
  apiKey?: string | null;
  models: AiModelConfig[];
  enabled: boolean;
  vendor?: string | null;
  thinkingStyle?: ThinkingStyle;
  echoReasoning?: boolean;
}

export interface ModelRef {
  providerId: string;
  modelId: string;
}

export interface RecallSettings {
  topK: number;
  minCoverage: number;
  maxChars: number;
  minPromptChars: number;
  projectOnly: boolean;
  useVectors: boolean;
}

export interface MemorySettings {
  dailyEnabled: boolean;
  lookbackDays: number;
  backfillApprovedAt?: number | null;
  agents: string[];
  minSegments: number;
  summaryModel?: ModelRef | null;
  reportModel?: ModelRef | null;
  maxInputChars: number;
  maxOutputTokens: number;
  thinking: boolean;
  priceInput?: number | null;
  priceCacheRead?: number | null;
  priceOutput?: number | null;
  providerOrder: string[];
  recall: RecallSettings;
  /** 04：模型分工里的向量检索模型（只能选标成「向量」的模型），设置走 brainApi.setVectorModel */
  vectorModel?: ModelRef | null;
  /** 04：闲时 Dreaming 用的模型（不选时用日汇总模型） */
  dreamModel?: ModelRef | null;
  /** 04：Vault 目录（空 = 默认 ~/.mnemo/vault），改它走 brainApi.relocateVault */
  vaultDir?: string | null;
  /** 04：会话静置多少分钟后增量提取进每日笔记 */
  extractIdleMinutes: number;
  dream: import("@/lib/api/brain").DreamSettings;
  /** 工作报告：留存天数（0 = 一直保留）、默认风格、自定义模板 */
  report: { retentionDays: number; defaultStyle: string; customTemplate: string };
  /** 「对话」助手用的模型（不选时用日汇总模型） */
  assistantModel?: ModelRef | null;
  /** 「对话」助手的思考：off / on / 思考强度（对话输入框里切换） */
  assistantThinking?: string;
  rest: { enabled: boolean; port: number };
  /** 05：自动清理（Dreaming 计划配置和设置「记忆」两处改的都是它） */
  autoHygiene: boolean;
  /** 08：遗忘曲线（和自动清理放在一起，两处入口改同一份） */
  forgetting: ForgettingSettings;
  /** 08：一键接入（MCP 服务名、目录范围、注入策略、受控推送） */
  connect: ConnectSettings;
  /** 在记忆中包含敏感话题（健康、宗教信仰、政治立场……），默认关：Agent / 模型写的这类记忆被拦下 */
  sensitiveTopics?: boolean;
  /** 新会话首轮注入四张身份卡片的精简版（默认开；文件同步过的 Agent 不重复） */
  injectProfile?: boolean;
}

/** 08 第八节：遗忘曲线 */
export interface ForgettingSettings {
  enabled: boolean;
  /** 衰减速度 d：慢 0.3 / 标准 0.5 / 快 0.7 */
  decay: number;
  /** 归档门槛 −3.0～−1.5 */
  archiveThreshold: number;
  /** 最短保留天数 7～180 */
  minAgeDays: number;
  /** 召回计入使用：每种问法 0～0.5 */
  recallWeight: number;
  spaceCapEnabled: boolean;
  spaceCap: number;
  /** 按使用习惯排序 */
  rankByActivation: boolean;
}

export interface InjectStrategy {
  /** off / directory / recall */
  start: string;
  prompt: boolean;
}
export interface ConnectSettings {
  mcpName: string;
  /** all / only / exclude */
  scope: string;
  dirs: string[];
  inject: Record<string, InjectStrategy>;
  push: Record<string, boolean>;
}

// ── 记忆条目 ──
export type MemoryLayer = "fact" | "experience" | "observation";
export const MEMORY_LAYERS: MemoryLayer[] = ["fact", "experience", "observation"];
export type MemoryKind = "user" | "feedback" | "project" | "reference" | "solution" | "pitfall";
export const MEMORY_KINDS: MemoryKind[] = ["user", "feedback", "project", "reference", "solution", "pitfall"];
/** mnemo = 智忆记录（每日汇总 / Agent 通过 MCP 写入）；agent_native = Agent 自带记忆文件；human = 人工 */
export type MemoryOwner = "mnemo" | "agent_native" | "human";

export interface Evidence {
  sessionId?: string | null;
  segmentId?: string | null;
  messageIndex?: number | null;
  excerpt?: string | null;
}

export interface MemoryItem {
  memoryId: string;
  owner: MemoryOwner;
  writer: string;
  kind: MemoryKind;
  title: string;
  description: string;
  body: string;
  agent?: string | null;
  projectDir?: string | null;
  occurredOn: string;
  createdAt: number;
  updatedAt: number;
  lastConfirmedAt?: number | null;
  validTo?: number | null;
  status: "active" | "superseded" | "rejected" | "invalid";
  supersededBy?: string | null;
  trust: number;
  review?: "pending" | "confirmed" | null;
  evidence: Evidence[];
  links: string[];
  nativePath?: string | null;
  dayId?: string | null;
  /** 04：所属空间 */
  spaceId?: string | null;
  /** 04：重要度 high / medium / low */
  salience?: string;
  /** 04：日期是按文件时间推断的（原生记忆没写日期） */
  dateInferred?: boolean;
  /** 04：离线核验状态 */
  verifyStatus?: "unverified" | "verified" | "fact_mismatch" | "stale";
  verifyNote?: string | null;
  verifyEvidence?: unknown[];
  verifiedAt?: number | null;
  verifiedByDreamId?: string | null;
  /** 05：软归档时间与原因（unused_180d / retired_365d / consolidated / manual） */
  archivedAt?: number | null;
  archiveReason?: string | null;
  /** 08：四层 fact / experience / observation */
  layer?: MemoryLayer;
  /** 08：到期日 YYYY-MM-DD */
  validUntil?: string | null;
  /** 08：观察最近一次整合刷新 */
  refreshedAt?: number | null;
  /** 08：连续冷的日检次数 */
  coldStrikes?: number;
  /** 后端附加 */
  source?: string;
  ageDays?: number;
  stale?: string | null;
}

/** 05：使用信号（被召回 / 问法 / 取用 / 采用 / 判错），时间是本地时间文字 */
export interface MemoryUsage {
  recalled: number;
  distinct_queries: number;
  recall_days: number;
  used: number;
  adopted: number;
  /** 08：被别的记忆佐证 */
  corroborated?: number;
  refuted: number;
  last_recalled?: string | null;
  last_used?: string | null;
  last_adopted?: string | null;
}

/** 08：激活值（遗忘曲线） */
export interface Activation {
  a: number;
  n: number;
  ageDays: number;
  idleDays?: number | null;
  p: number;
  i: number;
  tier: "active" | "cooling" | "cold";
  tierLabel: string;
}

/** 08：观察详情 */
export interface ObservationDetail {
  conclusion: string;
  evolution: string;
  proofs: number;
  pending: number;
  refreshedAt?: number | null;
  evidence: { id: string; stance: "support" | "weaken" | "history"; echo: boolean; addedAt: number; dreamId?: string | null; quote?: string | null; title?: string | null; kind?: string | null; occurredOn?: string | null; source?: string | null; status?: string | null }[];
  rewrites: { at: number; op: string; actor: string; note?: string | null; conclusion?: string | null; body?: string | null }[];
}

export interface ForgettingBrief {
  id: string;
  title: string;
  kind: string;
  space?: string | null;
  a?: number | null;
  validUntil?: string | null;
}
export interface ForgettingPreview {
  active: number;
  cooling: number;
  cold: number;
  archiveCount: number;
  archive: ForgettingBrief[];
  capCount: number;
  cap: ForgettingBrief[];
  expireCount: number;
  expire: ForgettingBrief[];
  expiredKept: ForgettingBrief[];
  restoreCount: number;
  restore: ForgettingBrief[];
  note: string;
}
export interface ForgettingStatus {
  config: ForgettingSettings;
  tiers: { active: number; cooling: number; cold: number };
  archived: { cold: number; expired: number; unused180d: number };
  last?: unknown;
  rules: { idleGraceDays: number; recentUseDays: number; strikes: number; coolingBand: number; restoreMargin: number };
}

/** 08 第七节：检索优化逐项对比 */
export interface FeatureScore {
  hit: number;
  total: number;
  meanRank: number;
}
export interface FeatureRun {
  name: string;
  score: FeatureScore;
  time: FeatureScore;
  entity: FeatureScore;
  lost: number;
  gained: number;
  tokens: number;
}
export interface FeatureEval {
  skipped?: string;
  total: number;
  timeQuestions: number;
  entityQuestions: number;
  runs: FeatureRun[];
  recommend?: Record<string, boolean> | null;
  harmful: string[];
}

/** 08 第九节：一键接入 */
export interface ConnectPart {
  supported: boolean;
  installed?: boolean;
  upToDate?: boolean;
  path?: string | null;
  configPath?: string | null;
  capture?: boolean;
  /** 回写也能记下回复（Cline 没有一轮结束的钩子，只记提问） */
  captureReplies?: boolean;
}
export interface ConnectMcp extends ConnectPart {
  pending?: boolean;
  name?: string;
  detected?: boolean;
  conflict?: boolean;
  command?: string | null;
  managed?: boolean;
  error?: string | null;
  /** 待实测的：可复制的通用配置 */
  manual?: unknown;
}
export interface ConnectStats {
  starts: number;
  recalls: number;
  injectedChars: number;
  mcpCalls: number;
  connections: number;
  failedCalls: number;
  writes: number;
  annotations: number;
  lastAt?: number | null;
}
export interface ConnectAgentRow {
  agent: string;
  name: string;
  detected: boolean;
  hook: ConnectPart;
  mcp: ConnectMcp;
  guide: ConnectPart;
  skill: ConnectPart;
  readable: boolean;
  /** A～E */
  level: string;
  stats: ConnectStats;
  active: boolean;
  hint?: string | null;
  inject: InjectStrategy;
  push: boolean;
  pushSupported: boolean;
}
export interface ConnectOverview {
  agents: ConnectAgentRow[];
  mcpName: string;
  scope: { mode: string; dirs: string[] };
  binary?: string | null;
  manifest: string;
  statsDays: number;
}
export type ConnectParts = { hook: boolean; mcp: boolean; skill: boolean; guide: boolean };
export interface ConnectResult {
  agent: string;
  name: string;
  results: Record<string, { ok: boolean; path?: string | null; error?: string }>;
}

/** 08 第十节：声明式会话来源 */
export interface CustomSourceSpec {
  id: string;
  name: string;
  enabled: boolean;
  paths: string[];
  format: "jsonl" | "json" | "md" | string;
  messages: string;
  fields: { role: string[]; content: string[]; time: string[]; session: string[]; cwd: string[] };
  roles: Record<string, string[]>;
  match?: unknown;
  builtin?: boolean;
}
export interface CustomSourcePreview {
  files: number;
  sample: string[];
  messages: { file: string; role: string; ts?: number | null; content: string }[];
  errors: string[];
}

/** 05：自动清理 */
export interface HygieneReport {
  archivedUnused: number;
  archivedRetired: number;
  /** 08：遗忘曲线开着时的日检结果 */
  forgetting?: { archivedCold: number; archivedExpired: number; expiredKept: number; restored: number; capped: number; active: number; cooling: number; cold: number } | null;
  versionsPruned: number;
  backupsPurged: number;
  at: number;
  trigger: string;
  error?: string;
}
export interface HygieneStatus {
  enabled: boolean;
  last?: HygieneReport | null;
  archived: number;
  running: boolean;
  rules: { unusedDays: number; retiredDays: number; maxVersions: number; backupDays: number };
  /** 08：遗忘曲线开着（关着退回 180 天规则） */
  forgetting?: boolean;
}

export interface MemoryVersion {
  versionId: string;
  op: string;
  actor: string;
  note?: string | null;
  snapshot?: unknown;
  createdAt: number;
}

export interface MemoryDay {
  dayId: string;
  date: string;
  agent: string;
  summary?: string | null;
  sessionCount: number;
  segmentCount: number;
  model?: string | null;
  tokensIn: number;
  tokensOut: number;
  status: string;
  error?: string | null;
  provisional: boolean;
  updatedAt: number;
}

export interface DayView {
  date: string;
  days: MemoryDay[];
  items: MemoryItem[];
  agents: { agent: string; segments: number; sessions: number; stale: boolean }[];
}

export type CalendarMap = Record<string, { segments: Record<string, number>; days: Record<string, string>; memories: number }>;

export interface MergeStats {
  added: number;
  updated: number;
  superseded: number;
  skipped: number;
  conflicts: number;
}

export interface JobStatus {
  running: boolean;
  current?: string | null;
  /** hourly / manual / import */
  trigger?: string | null;
  done: number;
  total: number;
  lastError?: string | null;
  lastRunAt?: number | null;
  lastStats?: MergeStats | null;
}

/** 导入历史会话任务（最近一次），进度按片段数，落库，重启后接着跑 */
export interface ImportJob {
  since: string;
  until: string;
  total: number;
  done: number;
  state: "running" | "paused" | "done";
  error?: string | null;
  startedAt: number;
  updatedAt: number;
  finishedAt?: number | null;
}

export interface MemoryStats {
  active: number;
  pending: number;
  byOwner: Record<MemoryOwner, number>;
  days: number;
  reports: number;
  mismatches?: number;
  verified?: number;
  /** 近 7 天新增的有效记忆 */
  added7?: number;
  wikiPages?: number;
  /** 每日笔记天数 */
  notes?: number;
}

export interface HookStatus {
  agent: string;
  detected: boolean;
  configPath?: string | null;
  installed: boolean;
  command?: string | null;
  expectedCommand?: string | null;
  upToDate: boolean;
  /** 最近一次真实触发（召回记录） */
  lastTriggered?: RecallLog | null;
  /** 这个 Agent 用的事件名：会话启动（不支持时为空）/ 每次提问 */
  events?: { start?: string | null; prompt?: string | null };
  /** 会话启动钩子装了没有 */
  startInstalled?: boolean;
}

/** 智忆使用说明：写进某个 Agent 全局规则文件的状态 */
export interface GuideTarget {
  agent: string;
  name: string;
  path: string;
  /** 独立文件（Cursor / Qoder），否则是在已有文件里维护一段 */
  standalone: boolean;
  detected: boolean;
  installed: boolean;
  upToDate: boolean;
}
export interface GuideStatus {
  text: string;
  /** 内置的说明（恢复默认用） */
  defaultText?: string;
  /** 用户改过说明 */
  custom?: boolean;
  /** 保存说明后刷新了几个已写入的 Agent */
  refreshed?: number;
  targets: GuideTarget[];
  changed?: number;
  errors?: string[];
}

/** 智忆内置 Skill：安装到各 Agent skills 目录的状态 */
export interface SkillTarget {
  agent: string;
  name: string;
  path: string;
  detected: boolean;
  installed: boolean;
  /** 由智忆安装并管理（带标记）；false 表示用户自己建的同名 Skill，智忆不覆盖也不删 */
  managed: boolean;
  upToDate: boolean;
}
export interface SkillStatus {
  text: string;
  defaultText?: string;
  custom?: boolean;
  refreshed?: number;
  targets: SkillTarget[];
  changed?: number;
  errors?: string[];
}

export type CheckLevel = "ok" | "warn" | "error" | "info";
export interface HookCheck {
  agent: string;
  level: CheckLevel;
  steps: { key: string; level: CheckLevel; title: string; detail: string }[];
  status: HookStatus;
}

export interface RecallLog {
  logId: string;
  agent: string;
  sessionId?: string | null;
  cwd?: string | null;
  prompt?: string | null;
  hits: { id: string; title?: string; score?: number }[] | string[];
  injectedChars?: number | null;
  latencyMs?: number | null;
  status: string;
  note?: string | null;
  createdAt: number;
}

export type ReportKind = "daily" | "weekly" | "monthly" | "custom";
export interface ReportTemplate {
  id: string;
  name: string;
  description: string;
  /** Markdown 骨架，占位 {{title}} {{period}} {{next}} */
  template: string;
}
export interface ReportRequest {
  kind: ReportKind;
  style: string;
  start: string;
  end: string;
  agents: string[];
  /** 只汇总这些项目（项目名 = 目录最后一级）；空 = 全部 */
  projects?: string[];
  /** 用户补充说明，汇总时交给模型 */
  note?: string;
  fillDays: boolean;
}

/** 这段时间有过对话的项目 */
export interface ReportProject {
  name: string;
  dir?: string | null;
  segments: number;
  sessions: number;
  lastAt: number;
}

export interface ExplainBrief {
  id: string;
  title: string;
  date: string;
  status: string;
  source: string;
  replaced_on?: string | null;
}
/** memory_explain 的结果（字段是蛇形，和 MCP 返回一致） */
/** 每日笔记 / Wiki 的一段（检索「笔记」区） */
export interface NoteHit {
  /** `daily/2026-12-03.md#L12` */
  ref: string;
  rel: string;
  line: number;
  kind: "daily" | "wiki";
  heading: string;
  text: string;
  date?: string | null;
  space?: string | null;
  score: number;
}

export interface MemoryExplain {
  found: boolean;
  id?: string;
  reference?: string | null;
  line?: string | null;
  explanation?: string;
  kind?: string;
  salience?: string;
  status?: string;
  source?: string;
  writer?: string;
  first_learned?: string;
  last_reinforced?: string | null;
  confidence?: { now: number; started: number; confirmations: number; disputes: number };
  pending_review?: boolean;
  basis?: string;
  evidence?: { session_id?: string | null; segment_id?: string | null; message_index?: number | null; quote?: string | null; time?: string; session_title?: string | null }[];
  replaced?: ExplainBrief[];
  replaced_by?: ExplainBrief[];
  verification?: { status: string; note?: string | null; at?: string | null; dream_id?: string | null };
  /** 05：使用情况；已归档时的说明 */
  usage?: MemoryUsage;
  /** 08：激活值、层、观察详情、被并进的观察 */
  activation?: Activation;
  layer?: MemoryLayer;
  observation?: ObservationDetail | null;
  in_observations?: string[];
  archived?: string | null;
  recorded_in?: string[];
  history?: { time?: string; op: string; by: string; note?: string | null }[];
  conclusion?: string;
  /** 笔记 / Wiki 引用：这一行所在的那一段，以及段里引用的记忆 */
  passage?: { ref: string; title: string; date?: string | null; text: string };
  cited?: ExplainBrief[];
}

/** 后台生成报告的任务（只在内存里，重启就没了） */
export interface ReportJob {
  id: string;
  title: string;
  kind: ReportKind;
  style: string;
  start: string;
  end: string;
  projects?: string[];
  status: "running" | "done" | "failed";
  startedAt: number;
  finishedAt?: number;
  reportId?: string;
  error?: string;
  fillErrors?: string[];
}

export interface MemoryReport {
  reportId: string;
  kind: ReportKind;
  style: string;
  title: string;
  periodStart: string;
  periodEnd: string;
  agents: string[];
  projects?: string[];
  note?: string | null;
  content: string;
  model?: string | null;
  tokensIn?: number | null;
  tokensOut?: number | null;
  createdAt: number;
}

export interface Estimate {
  days: number;
  calls: number;
  segments: number;
  chars: number;
  inputTokens: number;
  outputTokens: number;
  cost?: number | null;
}

export interface MemoryHit {
  item: MemoryItem;
  score: number;
  coverage: number;
  via: string[];
  replaces?: string | null;
}

export interface ListFilter {
  since?: string;
  until?: string;
  owners?: MemoryOwner[];
  kinds?: MemoryKind[];
  agent?: string;
  project?: string;
  status?: "active" | "all" | "superseded" | "rejected" | "invalid" | "pending";
  query?: string;
  /** 04：unverified / verified / fact_mismatch */
  verify?: string;
  /** 04：空间 */
  space?: string;
  /** 05：exclude（默认）/ only / include */
  archived?: "exclude" | "only" | "include";
  /** 05：never_used / recalled_unused */
  usage?: "never_used" | "recalled_unused";
  /** 只列从其他 AI 导入的（writer = import:来源） */
  imported?: boolean;
  /** 08：按层筛选 */
  layers?: MemoryLayer[];
  limit?: number;
  offset?: number;
}

export type MemoryDraft = Pick<MemoryItem, "kind" | "title" | "description" | "body" | "occurredOn"> & {
  projectDir?: string | null;
  agent?: string | null;
};

export type VikingMode = "local" | "openviking" | "hybrid";
export type VikingProfile = { name: string; url: string; managed: boolean; account: string; user: string };
export const memoriesApi = {
  // 模型服务
  providers: () => memoryCall<LlmProvider[]>("providers"),
  saveProvider: (id: string | null, input: LlmProviderInput) => memoryCall<LlmProvider>("saveProvider", { id, input }),
  deleteProvider: (id: string) => memoryCall<boolean>("deleteProvider", { id }),
  testProvider: (id: string | null, input: LlmProviderInput, modelId?: string) => memoryCall<{ latencyMs: number; reply: string }>("testProvider", { id, input, modelId }),
  fetchModels: (id: string | null, input: LlmProviderInput) => memoryCall<{ id: string; ownedBy?: string; contextWindow?: number }[]>("fetchModels", { id, input }),
  probeModel: (id: string | null, input: LlmProviderInput, modelId: string) => memoryCall<ModelProbeResult>("probeModel", { id, input, modelId }),
  // 记忆
  status: () => memoryCall<{ stats: MemoryStats; job: JobStatus; import?: ImportJob | null; hooks: HookStatus[] }>("status"),
  list: (filter: ListFilter) => memoryCall<{ items: MemoryItem[]; total: number }>("list", filter),
  get: (id: string) =>
    memoryCall<{ item: MemoryItem; versions: MemoryVersion[]; links: MemoryItem[]; successor?: MemoryItem | null; usage?: MemoryUsage; activation?: Activation; observation?: ObservationDetail | null; inObservations?: MemoryItem[] }>("get", { id }),
  /** 08：人工合成观察（≥ 2 条同一空间的事实 / 经历） */
  synthesizeObservation: (memoryIds: string[], title: string, text: string) => memoryCall<MemoryItem>("synthesizeObservation", { memoryIds, title, text }),
  /** 08：遗忘曲线 */
  forgettingStatus: () => memoryCall<ForgettingStatus>("forgettingStatus"),
  forgettingPreview: (config?: ForgettingSettings) => memoryCall<ForgettingPreview>("forgettingPreview", { config }),
  memoryActivation: (id: string) => memoryCall<Activation>("memoryActivation", { id }),
  /** 08：检索优化逐项开关的回放对比 */
  retrievalEval: () => memoryCall<FeatureEval>("retrievalEval"),
  glossaryInfo: () => memoryCall<{ builtin: number }>("glossaryInfo"),
  // 一键接入
  connectOverview: () => memoryCall<ConnectOverview>("connectOverview"),
  connectAll: (agents: string[], parts: ConnectParts) => memoryCall<{ results: ConnectResult[]; failed: number; overview: ConnectOverview }>("connectAll", { agents, parts }),
  connectAgent: (agent: string, parts: Partial<ConnectParts>, enabled: boolean) =>
    memoryCall<{ result: ConnectResult; overview: ConnectOverview }>("connectAgent", { agent, parts: { hook: false, mcp: false, skill: false, guide: false, ...parts }, enabled }),
  connectSetAgent: (agent: string, patch: { start?: string; prompt?: boolean; push?: boolean }) => memoryCall<ConnectOverview>("connectSetAgent", { agent, ...patch }),
  connectRenameMcp: (name: string) => memoryCall<{ renamed: number; failed: { agent: string; name: string; error: string }[]; overview: ConnectOverview }>("connectRenameMcp", { name }),
  hostObserverText: (bot: string) => memoryCall<string>("hostObserverText", { bot }),
  pushPreview: () => memoryCall<string[]>("pushPreview"),
  // 自定义会话来源
  customSources: () => memoryCall<{ sources: CustomSourceSpec[]; presets: CustomSourceSpec[]; dir: string; capturedDir: string; /** 自定义来源 / 钩子回写的 provider id → 显示名 */ names: Record<string, string> }>("customSources"),
  customSourcePreview: (spec: CustomSourceSpec) => memoryCall<CustomSourcePreview>("customSourcePreview", { spec }),
  saveCustomSource: (spec: CustomSourceSpec) => memoryCall<{ path: string }>("saveCustomSource", { spec }),
  deleteCustomSource: (id: string) => memoryCall<boolean>("deleteCustomSource", { id }),
  /** 溯源：依据、可信度变化、取代链、核验、记在哪、修改历史（同 MCP memory_explain） */
  explain: (id: string) => memoryCall<MemoryExplain>("explain", { id }),
  /** 记忆条目、笔记 / Wiki 两套索引的规模（设置 → 索引） */
  saveViking: (input: VikingProfile & { api_key: string }) => memoryCall("vikingSave", { input }),
  switchViking: (id: string) => memoryCall("vikingSwitch", { id }),
  vikingMode: (id: string, mode: VikingMode) => memoryCall("vikingMode", { id, mode }),
  vikingHook: (id: string, allow: boolean) => memoryCall("vikingHook", { id, allow }),
  vikingStatus: () => memoryCall<{ mode?: VikingMode; hook?: boolean; profiles?: { id: string; info: Partial<VikingProfile> }[]; current?: string; enabled: boolean; root?: string | null; error?: string | null; pending: number; synced: number }>("vikingStatus"),
  configureViking: (enabled: boolean) => memoryCall("vikingConfigure", { enabled }),
  indexStats: () => memoryCall<{ memories: number; activeMemories: number; noteDays: number; wikiPages: number; noteChunks: number }>("indexStats"),
  /** 重建记忆条目 / 笔记 Wiki 的全文索引 */
  rebuildIndex: (which: "memories" | "notes" | "usage") => memoryCall<{ count: number }>("rebuildIndex", { which }),
  /** 每日笔记 / Wiki 段落关键词检索（同 MCP memory_search 的 notes 区） */
  searchNotes: (req: { query: string; since?: string; until?: string; topK?: number }) => memoryCall<NoteHit[]>("searchNotes", req),
  /** allowSecrets：内容里有密钥 / 密码时后端返回 SECRET_CONFIRM:类型，用户确认后带上它重发 */
  create: (item: MemoryDraft, supersedes?: string, allowSecrets?: boolean) => memoryCall<MemoryItem>("create", { item, supersedes, allowSecrets }),
  /** 从其他 AI 导入（writer 记为 import:来源）；内容完全相同的跳过，返回跳过数 */
  importMemories: (provider: string, items: (MemoryDraft & { dateInferred?: boolean })[], allowSecrets?: boolean) =>
    memoryCall<{ imported: MemoryItem[]; skipped: number }>("importMemories", { provider, items, allowSecrets }),
  update: (id: string, patch: Partial<MemoryDraft>, note?: string, allowSecrets?: boolean) => memoryCall<MemoryItem>("update", { id, patch, note, allowSecrets }),
  /** 05：软归档 / 恢复 */
  archive: (id: string) => memoryCall<MemoryItem>("archive", { id }),
  unarchive: (id: string) => memoryCall<MemoryItem>("unarchive", { id }),
  hygieneStatus: () => memoryCall<HygieneStatus>("hygieneStatus"),
  hygieneRun: () => memoryCall<HygieneReport>("hygieneRun"),
  annotate: (id: string, verdict: "accurate" | "inaccurate" | "outdated", reason?: string) => memoryCall<MemoryItem>("annotate", { id, verdict, reason }),
  restore: (id: string) => memoryCall<MemoryItem>("restore", { id }),
  search: (req: { query: string; since?: string; until?: string; agent?: string; kinds?: string[]; owners?: string[]; topK?: number; includeInactive?: boolean; vectors?: "none" | "local" | "all" }) =>
    memoryCall<{ hits: MemoryHit[]; terms: string[]; vectorModels: string[] }>("search", {
      query: req.query,
      since: req.since,
      until: req.until,
      agent: req.agent,
      kinds: req.kinds ?? [],
      owners: req.owners ?? [],
      topK: req.topK,
      includeInactive: req.includeInactive ?? false,
      vectors: req.vectors,
    }),
  importNative: () => memoryCall<{ added: number; updated: number; invalid: number }>("importNative"),
  // 按天、工作报告
  runPending: () => memoryCall<JobStatus>("runPending"),
  pending: () => memoryCall<{ date: string; segments: number }[]>("pending"),
  estimate: (days: number) => memoryCall<Estimate>("estimate", { days }),
  /** 导入历史会话：把 days 天前到昨天还没整理的会话整理一次（后台跑） */
  importHistory: (days: number) => memoryCall<{ since: string; until: string; segments: number }>("importHistory", { days }),
  pauseImport: () => memoryCall<{ ok: boolean }>("pauseImport"),
  resumeImport: () => memoryCall<{ segments: number }>("resumeImport"),
  reports: () => memoryCall<MemoryReport[]>("reports"),
  lastWeek: () => memoryCall<{ start: string; end: string }>("lastWeek"),
  reportTemplates: () => memoryCall<ReportTemplate[]>("reportTemplates"),
  reportProjects: (start: string, end: string, agents: string[]) => memoryCall<ReportProject[]>("reportProjects", { start, end, agents }),
  generateReport: (req: ReportRequest) => memoryCall<{ report: MemoryReport; fillErrors: string[] }>("generateReport", { ...req }),
  /** 在后台生成，立刻返回任务；完成后出现在报告列表 */
  startReport: (req: ReportRequest) => memoryCall<ReportJob>("startReport", { ...req }),
  reportJobs: () => memoryCall<ReportJob[]>("reportJobs"),
  dismissReportJob: (id: string) => memoryCall<boolean>("dismissReportJob", { id }),
  deleteReport: (id: string) => memoryCall<boolean>("deleteReport", { id }),
  // 自动召回
  hooks: () => memoryCall<HookStatus[]>("hooks"),
  installHook: (agent: string) => memoryCall<unknown>("installHook", { agent }),
  uninstallHook: (agent: string) => memoryCall<unknown>("uninstallHook", { agent }),
  checkHook: (agent: string) => memoryCall<HookCheck>("checkHook", { agent }),
  recallLogs: (agent?: string, limit = 50) => memoryCall<RecallLog[]>("recallLogs", { agent, limit }),
  // 智忆使用说明
  guideStatus: () => memoryCall<GuideStatus>("guideStatus"),
  setGuide: (agent: string, enabled: boolean) => memoryCall<GuideStatus>("setGuide", { agent, enabled }),
  setGuideAll: (enabled: boolean) => memoryCall<GuideStatus>("setGuideAll", { enabled }),
  /** 改说明内容（空串 = 恢复默认）；已写入的 Agent 跟着刷新 */
  setGuideText: (text: string) => memoryCall<GuideStatus>("setGuideText", { text }),
  // 智忆内置 Skill
  skillStatus: () => memoryCall<SkillStatus>("skillStatus"),
  setSkill: (agent: string, enabled: boolean) => memoryCall<SkillStatus>("setSkill", { agent, enabled }),
  setSkillAll: (enabled: boolean) => memoryCall<SkillStatus>("setSkillAll", { enabled }),
  /** 改 Skill 内容（空串 = 恢复默认）；已安装的目录跟着刷新 */
  setSkillText: (text: string) => memoryCall<SkillStatus>("setSkillText", { text }),
};
