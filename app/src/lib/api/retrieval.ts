// 历史会话检索（后端 src-tauri/src/retrieval/，入口 retrieval_call），只走关键字。
import { invoke } from "@tauri-apps/api/core";

export const retrievalCall = <T>(action: string, args?: unknown) => invoke<T>("retrieval_call", { action, args: args ?? null });

export interface SyncStatus {
  running: boolean;
  total: number;
  done: number;
  sessions: number;
  segments: number;
  lastSyncAt?: number | null;
  lastSyncMs?: number | null;
  lastError?: string | null;
}

export interface EmbeddingModel {
  modelId: string;
  name: string;
  provider: "ollama" | "openai_compat";
  endpoint: string;
  requestModel: string;
  requestDims?: number | null;
  dims?: number | null;
  maxChars: number;
  queryPrefix: string;
  docPrefix: string;
  weight: number;
  minCosine: number;
  batchSize: number;
  rpmLimit?: number | null;
  redact: boolean;
  consentAt?: number | null;
  pricePerMtok?: number | null;
  usedTokens: number;
  hasKey: boolean;
  enabled: boolean;
  status: "idle" | "ready" | "error" | "changed";
  lastError?: string | null;
  createdAt: number;
  /** 以下由后端附加 */
  local?: boolean;
  host?: string;
}

export interface McpHttpStatus {
  running: boolean;
  /** 实际监听的地址，如 127.0.0.1:7821 */
  bind?: string | null;
  port?: number | null;
  error?: string | null;
  sessions: number;
}

/** 设置页「MCP」：服务状态、地址、各 Agent 的接入方式（reveal 为 false 时 Token 是占位符） */
export interface McpInfo {
  settings: import("./settings").McpSettings;
  status: McpHttpStatus;
  url: string;
  authRequired: boolean;
  tokenPreview: string;
  token?: string | null;
  http: { claude: string; codex: string; json: unknown };
  stdio?: { binary: string; claude: string; codex: string; json: unknown } | null;
}

export interface RetrievalStatus {
  index: SyncStatus;
  traceCount: number;
  models: EmbeddingModel[];
  mcpHttp: McpHttpStatus;
}

export interface ScoreDetail {
  bm25: number;
  /** 只在提问（含续段的原问题）上算的 BM25 */
  ask: number;
  trigram: number;
  exact: boolean;
  rLex: number;
  /** 词法一路的名次（从 1 起） */
  rankLex: number | null;
  /** 提问词法一路的名次 */
  rankAsk: number | null;
  /** 名次融合（RRF）后的相关度 0~1 */
  r: number;
  t: number;
  n: number;
  s: number;
  mode: string;
}

export interface SearchHit {
  targetType: "segment";
  targetId: string;
  sessionId: string;
  sessionKey: string;
  agent: string;
  projectDir?: string | null;
  projectName?: string | null;
  title: string;
  summary: string;
  /** 提问本身没信息量（「继续」「再试一次」）时的原提问；summary 是它接的那一问 */
  followUp?: string;
  /** 长任务切出来的续段 */
  continued?: boolean;
  snippet: string;
  files: string[];
  time?: number | null;
  firstMsgIndex: number;
  supersededBy?: string | null;
  newerCount: number;
  injectionWarning: boolean;
  score: number;
  why: string;
  detail: ScoreDetail;
}

export interface SearchOutput {
  hits: SearchHit[];
  mode: "lexical";
  candidates: number;
  tookMs: number;
}

export interface SearchRequest {
  query: string;
  project?: string | null;
  cwd?: string | null;
  agent?: string | null;
  timeFrom?: number | null;
  timeTo?: number | null;
  topK?: number;
}

export interface Action {
  tool: string;
  kind: string;
  title: string;
  status: string;
}

export interface SegmentDetail {
  /** 续段 / 没信息量的提问接着的那一问 */
  context?: string | null;
  segmentId: string;
  sessionId: string;
  seq: number;
  agent: string;
  projectDir?: string | null;
  ask?: string | null;
  reply?: string | null;
  actions?: Action[] | null;
  files?: string[] | null;
  injectionWarning: boolean;
  firstMsgIndex: number;
  lastMsgIndex: number;
  startedAt?: number | null;
  endedAt?: number | null;
  title?: string | null;
  sessionKey?: string | null;
  sourcePath?: string | null;
  segmentCount?: number | null;
  prevSegmentId?: string | null;
  nextSegmentId?: string | null;
}

export interface TraceSummary {
  traceId: string;
  clientName?: string | null;
  cwd?: string | null;
  callerSessionId?: string | null;
  firstQuery?: string | null;
  finalQuery?: string | null;
  searchCount: number;
  inspectCount: number;
  annotateCount: number;
  hitCount: number;
  startedAt: number;
  lastActiveAt: number;
  status: "open" | "closed";
  outcome: "resolved" | "corrected" | "inspected_only" | "abandoned" | "no_result" | "open";
}

export interface ResultRow {
  targetType: string;
  targetId: string;
  sessionId?: string | null;
  score: number;
  detail: Partial<ScoreDetail> | null;
}

export interface TraceCall {
  callId: string;
  parentCallId?: string | null;
  seq: number;
  assign?: string | null;
  /** memory_* 记忆工具、history_session_* 历史会话工具（旧记录里的 memory_search / memory_inspect 是历史会话工具） */
  tool: string;
  params: Record<string, unknown> | null;
  status: "ok" | "error" | "rejected";
  error?: string | null;
  latencyMs?: number | null;
  createdAt: number;
  searchId?: string | null;
  query?: string | null;
  results: ResultRow[];
}

export interface TargetPreview {
  ask?: string | null;
  /** 续段 / 没信息量的提问接着的那一问 */
  context?: string | null;
  reply?: string | null;
  agent: string;
  projectDir?: string | null;
  time?: number | null;
  firstMsgIndex?: number | null;
  files?: string[] | null;
  title?: string | null;
  sessionKey?: string | null;
  sessionId: string;
}

export interface TraceDetail {
  trace: TraceSummary;
  calls: TraceCall[];
  previews: Record<string, TargetPreview>;
}

export const retrievalApi = {
  status: () => retrievalCall<RetrievalStatus>("status"),
  sync: () => retrievalCall<RetrievalStatus>("sync"),
  search: (req: SearchRequest) => retrievalCall<SearchOutput>("search", req),
  /** 忘掉「已索引」记录，全部重新解析分段（分段参数改了以后用） */
  rebuild: () => retrievalCall<RetrievalStatus>("rebuild"),
  mcpInfo: (reveal = false) => retrievalCall<McpInfo>("mcpInfo", { reveal }),
  regenerateToken: () => retrievalCall<McpInfo>("regenerateToken"),
  inspect: (targetId: string, includeRaw = false) => retrievalCall<SegmentDetail>("inspect", { targetId, includeRaw }),
  traces: (limit = 200, offset = 0) => retrievalCall<TraceSummary[]>("traces", { limit, offset }),
  trace: (traceId: string) => retrievalCall<TraceDetail>("trace", { traceId }),
  presets: () => retrievalCall<EmbeddingModel[]>("presets"),
  addModel: (model: Partial<EmbeddingModel>, apiKey?: string) => retrievalCall<EmbeddingModel>("addModel", { model, apiKey }),
  updateModel: (modelId: string, patch: Record<string, unknown>) => retrievalCall<EmbeddingModel>("updateModel", { modelId, patch }),
  removeModel: (modelId: string) => retrievalCall<boolean>("removeModel", { modelId }),
  checkModel: (modelId: string) => retrievalCall<{ similarity: number }>("checkModel", { modelId }),
};
