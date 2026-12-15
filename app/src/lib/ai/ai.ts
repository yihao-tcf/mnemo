// 模型配置的类型和默认值。

/** OPENAI / OPENAI_COMPAT / OLLAMA 都走 OpenAI Chat Completions 协议；ANTHROPIC 走 Messages API */
export type AiProviderType = 'ANTHROPIC' | 'OPENAI' | 'OPENAI_COMPAT' | 'OLLAMA';
/** 思考强度：极低 / 低 / 中 / 高 / 超高 / 最高（minimal 只有部分模型支持） */
export type Effort = 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';

/**
 * 深度思考参数的发送方式：
 * - anthropic：adaptive thinking + output_config.effort；
 * - openai-effort：reasoning_effort，可开关的模型关闭时发 none（OpenAI、Gemini、Ollama）；
 * - qwen：enable_thinking + reasoning_effort（模型支持时）或 thinking_budget（通义千问）；
 * - thinking-type：thinking.type = enabled / disabled + reasoning_effort（DeepSeek、智谱 GLM、Kimi、豆包）；
 * - minimax：thinking.type = adaptive / disabled + reasoning_split + reasoning_effort（MiniMax）；
 * - openrouter：reasoning.effort，关闭时发 none；
 * - tags / none：不发参数（思考内容从 <think> 标签或 reasoning 字段解析）。
 * reasoning_effort 只在模型设置了 efforts（支持的思考强度）时发送；openai-effort / openrouter 本身就靠强度控制，总是发送。
 */
export type ThinkingStyle = 'anthropic' | 'openai-effort' | 'qwen' | 'thinking-type' | 'minimax' | 'openrouter' | 'tags' | 'none';
export const THINKING_STYLES: readonly ThinkingStyle[] = ['anthropic', 'openai-effort', 'qwen', 'thinking-type', 'minimax', 'openrouter', 'tags', 'none'];
export const EFFORTS: readonly Effort[] = ['minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
export const EFFORT_LABEL: Record<Effort, string> = { minimal: '极低', low: '低', medium: '中', high: '高', xhigh: '超高', max: '最高' };

/**
 * 思考强度怎么控制：
 * - effort：自适应档位，按选择的档位发 reasoning_effort / output_config.effort 等；
 * - budget：Token 预算，按档位换算成思考 token 数（THINKING_BUDGETS）发 thinking_budget / budget_tokens；
 * - toggle：仅开关，只能开启或关闭思考，不发强度。
 */
export type ThinkingControl = 'effort' | 'budget' | 'toggle';
export const THINKING_CONTROLS: readonly ThinkingControl[] = ['effort', 'budget', 'toggle'];
/** Token 预算方式下各档位对应的思考 token 数（不超过模型最大输出的一半） */
export const THINKING_BUDGETS: Record<Effort, number> = { minimal: 1024, low: 2048, medium: 8192, high: 16_384, xhigh: 32_768, max: 65_536 };

/** 模型实际的思考控制方式：模型设置了就用它；没设置时按发送方式推断（列了强度、或者本身靠强度控制的方式 → 自适应档位） */
export function thinkingControlOf(model: Pick<AiModelConfig, 'thinkingControl' | 'efforts'>, style: ThinkingStyle | null | undefined): ThinkingControl {
  if (model.thinkingControl && THINKING_CONTROLS.includes(model.thinkingControl)) return model.thinkingControl;
  if (model.efforts?.length) return 'effort';
  return style === 'openai-effort' || style === 'openrouter' || style === 'anthropic' ? 'effort' : 'toggle';
}

/** Token 预算方式下这一档的思考 token 数：不超过最大输出的一半，至少 1024 */
export function thinkingBudgetFor(effort: Effort | null, model: Pick<AiModelConfig, 'thinkingBudget' | 'maxOutput'>): number {
  const want = effort ? THINKING_BUDGETS[effort] : (model.thinkingBudget ?? THINKING_BUDGETS.medium);
  return Math.max(1024, Math.min(want, Math.floor(model.maxOutput / 2)));
}

/** 把想要的思考强度换成模型支持的最接近的一档（同样接近时取低的一档）；没有限制时原样返回 */
export function nearestEffort(want: Effort, supported: readonly Effort[] | null | undefined): Effort {
  if (!supported?.length || supported.includes(want)) return want;
  const rank = (e: Effort): number => EFFORTS.indexOf(e);
  return [...supported].sort((a, b) => Math.abs(rank(a) - rank(want)) - Math.abs(rank(b) - rank(want)) || rank(a) - rank(b))[0];
}

/**
 * 厂商官方的思考强度换算（按模型 ID 匹配，个人模型和团队模型都适用）：官方写明了怎么换算时按官方的来，
 * 否则用 nearestEffort。DeepSeek（2026-10 接口文档）：minimal → low，medium / xhigh → high。
 */
const EFFORT_ALIASES: { pattern: RegExp; map: Partial<Record<Effort, Effort>> }[] = [{ pattern: /^deepseek-/i, map: { minimal: 'low', medium: 'high', xhigh: 'high' } }];

/** 实际发给模型的思考强度：厂商的换算规则 > 最接近的一档 */
export function effortFor(want: Effort, model: { id: string; efforts?: readonly Effort[] | null }): Effort {
  const mapped = EFFORT_ALIASES.find((a) => a.pattern.test(model.id))?.map[want];
  if (mapped && (!model.efforts?.length || model.efforts.includes(mapped))) return mapped;
  return nearestEffort(want, model.efforts);
}
/** 模型是否支持深度思考：不支持 / 可以开关 / 始终思考 */
export type ReasoningSupport = 'none' | 'optional' | 'always';

export interface AiModelConfig {
  /** 请求里使用的模型 ID */
  id: string;
  displayName?: string;
  /** 上下文窗口（token），用于占用统计和自动压缩 */
  contextWindow: number;
  /** 单次最大输出（token） */
  maxOutput: number;
  /** 思考强度；不设置则使用全局默认或模型默认值 */
  effort?: Effort | null;
  /** 是否支持深度思考（不设置时按模型 ID 推断，例如 Claude Opus / Sonnet） */
  reasoning?: ReasoningSupport;
  /** 默认开启思考；null = 跟随全局默认 */
  thinkingDefault?: boolean | null;
  /** 模型支持的思考强度（发 reasoning_effort 时换成最接近的一档）；不设置时 thinking-type / qwen / minimax 方式不发强度 */
  efforts?: Effort[] | null;
  /** 思考预算 token（千问不支持 reasoning_effort 的模型） */
  thinkingBudget?: number | null;
  /** 温度 / Top-P；null = 使用全局默认或模型默认值 */
  temperature?: number | null;
  topP?: number | null;
  /** 支持图片输入 */
  supportsImages?: boolean;
  /** 思考强度的控制方式；不设置时按 thinkingControlOf 推断 */
  thinkingControl?: ThinkingControl | null;
  /** 能不能调用工具（智能体模式要用）；null / 不设置 = 没检测过，按能调用处理 */
  supportsTools?: boolean | null;
  /**
   * 图片怎么发（OpenAI 兼容接口）：data-url = image_url 里放 data:image/…;base64,…（绝大多数厂商）；
   * base64 = image_url 里只放 base64（部分接口只认这种）。Anthropic 协议固定用 base64 图片块。不设置 = data-url
   */
  imageFormat?: ImageFormat | null;
  /** 模型类型（智忆）：chat 对话（默认）/ embedding 向量。向量模型只能在「模型分工 → 向量检索模型」里选 */
  modelType?: 'chat' | 'embedding' | null;
  /** 最近一次「检测模型能力」的结果（「恢复检测结果」用）；手动修改不影响它 */
  probe?: ModelProbe | null;
}

export type ImageFormat = 'data-url' | 'base64';

/** 一项能力的检测结论：true 支持、false 不支持、null 没能判断（说明见 notes） */
export interface ModelProbe {
  at: number;
  /** 从模型列表接口读到的上下文窗口（没有时为空） */
  contextWindow?: number | null;
  images: boolean | null;
  imageFormat?: ImageFormat | null;
  tools: boolean | null;
  /** 思考：none 不支持 / optional 能开关 / always 关不掉 */
  reasoning: ReasoningSupport | null;
  thinkingControl?: ThinkingControl | null;
  /** 接口接受的思考强度 */
  efforts?: Effort[] | null;
  /** 每项能力的说明（为什么判断为不支持 / 没能判断） */
  notes?: Partial<Record<ProbeCapability, string>>;
}
export type ProbeCapability = 'connect' | 'context' | 'images' | 'tools' | 'thinking';

/** 「检测模型能力」的结果（ai.providers.probe） */
export interface ModelProbeResult extends ModelProbe {
  ok: boolean;
  latencyMs: number;
  /** 第一条测试请求的回复 */
  reply: string;
  /** 一共发了几次请求（费用以厂商计费为准） */
  requests: number;
}

/** 一次请求的思考与采样参数（由会话设置、模型设置、全局默认合并而来） */
export interface CallParams {
  thinking: boolean;
  effort: Effort | null;
  temperature: number | null;
  topP: number | null;
  /** 请求超时（毫秒） */
  timeoutMs: number;
}

/** 会话里的深度思考开关（输入框底部，按会话记住） */
export interface ThinkingChoice {
  enabled: boolean;
  effort?: Effort | null;
}

export interface AiProvider {
  id: string;
  name: string;
  type: AiProviderType;
  baseUrl: string;
  /** 是否保存了 API Key（不返回 Key 本身） */
  hasKey: boolean;
  models: AiModelConfig[];
  enabled: boolean;
  /** 厂商预设（AI_VENDOR_PRESETS 的 key）；自定义为 null */
  vendor: string | null;
  thinkingStyle: ThinkingStyle;
  /** 历史回答回传 reasoning_content（DeepSeek、千问、GLM、Kimi、MiniMax 等带工具调用时要求） */
  echoReasoning: boolean;
  updatedAt: number;
  /** team：管理员在服务端配置的团队模型（只读，经服务端代理调用，Key 不下发）；不设置为个人模型 */
  source?: 'team';
  /** 不能使用的原因（例如管理员只允许团队模型） */
  blocked?: string | null;
}

/** apiKey：undefined = 不修改，null / 空串 = 清除 */
export interface AiProviderInput {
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

/**
 * 上下文窗口 / 最大输出的输入（模型设置弹窗）：纯数字按 k 处理，也支持 k、M（例如 128、128k、1M、1.5m），最大 10M。
 * 空串返回 null（留空），格式不对返回 NaN。
 */
export const MAX_TOKENS_INPUT = 10_000_000;

export function parseTokens(input: string): number | null {
  const t = input.trim().replace(/,/g, '').toLowerCase();
  if (!t) return null;
  const m = /^(\d+(?:\.\d+)?)\s*([km]?)$/.exec(t);
  if (!m) return NaN;
  const n = Number(m[1]) * (m[2] === 'm' ? 1_000_000 : 1000);
  if (!Number.isFinite(n) || n < 1000 || n > MAX_TOKENS_INPUT) return NaN;
  return Math.round(n);
}

/** 显示成 128K、1M、256K（262144）、1.05M；整千 / 整百万、2 的整数次幂（1024 进制）都不带小数 */
export function formatTokens(n: number | null | undefined): string {
  if (!n || !Number.isFinite(n)) return '';
  if (n % 1_000_000 === 0) return `${n / 1_000_000}M`;
  if (n % 1_048_576 === 0) return `${n / 1_048_576}M`;
  if (n < 1_000_000 && n % 1000 === 0) return `${n / 1000}K`;
  if (n < 1_048_576 && n % 1024 === 0) return `${n / 1024}K`;
  if (n >= 1_000_000) return `${+(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1000) return `${+(n / 1000).toFixed(1)}K`;
  return String(n);
}
