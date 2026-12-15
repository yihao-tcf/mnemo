// Dreaming 运行的对话视图（默认）：按时间往下排，每个阶段一条分隔。
// 大字只写结论：每批开始（第几批、几条记忆）、每条记忆核验完成（已核验 / 与事实不符 / 合并 / 冲突）、Wiki 和提议这类改动；
// 模型的思考和读代码的工具调用折叠成一块「过程」，运行中最后一块显示「核验中…」和正在核验的那几条记忆，点开再看思考和每一次调用。
// 右侧是流程图：五个阶段的进度、模型轮数和工具次数，点一下跳到那一段；滚动时高亮当前所在阶段。
// 运行中新步骤到来时，如果本来就停在底部，自动跟到底部。另一种视图是轨迹（TrajectoryView）。
import { AlertTriangle, Brain, Check, CheckCircle2, ChevronRight, CircleSlash, Flag, GitMerge, Layers, Loader2, PenLine, Scale, Wrench, XCircle } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import type { DreamRun, DreamStep } from "@/lib/api/brain";
import { cn } from "@/lib/utils";

/** 四个阶段（同 DreamPage） */
export const DREAM_PHASES = ["scan", "fact_check", "consolidate", "wiki", "promote"] as const;

const fmtClock = (ms: number) => new Date(ms).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
const asText = (v: unknown) => (typeof v === "string" ? v : JSON.stringify(v ?? null, null, 2));
const isTool = (s: DreamStep) => s.kind === "tool_call" || s.kind === "tool_result";
/** 工具结果是不是报错：后端写的摘要是「出错：…」、内容是 `{ "error": … }` */
export const isToolError = (summary: string, payload: unknown) =>
  /^(出错|错误|error)/i.test(summary.trim()) || (!!payload && typeof payload === "object" && !Array.isArray(payload) && "error" in payload);
const isError = (s: DreamStep) => s.kind === "tool_result" && isToolError(s.summary, s.payload);

function Disclosure({ summary, children, tone, className }: { summary: React.ReactNode; children: React.ReactNode; tone?: "danger"; className?: string }) {
  return (
    <details className={cn("group/d rounded-control border border-border bg-surface", className)}>
      <summary
        className={cn(
          "flex cursor-pointer select-none list-none items-center gap-2 px-2.5 py-1.5 text-caption [&::-webkit-details-marker]:hidden",
          tone === "danger" ? "text-danger-text" : "text-fg-2",
        )}
      >
        <ChevronRight className="h-3.5 w-3.5 shrink-0 transition-transform group-open/d:rotate-90" />
        {summary}
      </summary>
      <div className="border-t border-border px-2.5 py-2">{children}</div>
    </details>
  );
}

const Pre = ({ text }: { text: string }) => (
  <pre className="m-0 max-h-[320px] overflow-auto whitespace-pre-wrap break-all font-mono text-[12px] leading-[18px] text-fg-2">{text}</pre>
);

function Thought({ s }: { s: DreamStep }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const payload = (s.payload ?? {}) as Record<string, unknown>;
  const text = typeof payload.text === "string" && payload.text.trim() ? payload.text : s.summary;
  const reasoning = typeof payload.reasoning === "string" ? payload.reasoning.trim() : "";
  const tokens = Number(payload.tokensIn) || Number(payload.tokensOut) ? `${Number(payload.tokensIn) || 0} / ${Number(payload.tokensOut) || 0}` : "";
  return (
    <div className="flex gap-3">
      <span aria-hidden="true" className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-action-soft text-action-text">
        <Brain className="h-4 w-4" strokeWidth={1.6} />
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-1.5">
        <div className="flex items-baseline gap-2 text-caption text-fg-3">
          <span className="font-medium text-fg-2">{t(`${k}.dreaming`)}</span>
          <span className="tabular-nums">{fmtClock(s.at)}</span>
          {tokens && <span className="tabular-nums">{t(`${k}.tokens`, { tokens })}</span>}
        </div>
        {reasoning && (
          <Disclosure summary={t(`${k}.reasoning`)}>
            <div className="whitespace-pre-wrap text-caption text-fg-2">{reasoning}</div>
          </Disclosure>
        )}
        {text.trim() && (
          <div className="min-w-0 text-body text-fg-1">
            <SessionMarkdown content={text} />
          </div>
        )}
      </div>
    </div>
  );
}

/** 一次工具调用或返回（在工具组里，点开看参数 / 返回） */
function ToolRow({ s }: { s: DreamStep }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const err = isError(s);
  const Icon = s.kind === "tool_call" ? Wrench : err ? AlertTriangle : CheckCircle2;
  const body = s.kind === "tool_call" ? asText(s.payload ?? {}) : asText(s.payload ?? s.summary);
  return (
    <Disclosure
      tone={err ? "danger" : undefined}
      summary={
        <>
          <Icon className={cn("h-3.5 w-3.5 shrink-0", err ? "text-danger-text" : s.kind === "tool_result" ? "text-success-text" : "text-fg-3")} />
          <span className="shrink-0 font-mono text-fg-1">{s.tool ?? "tool"}</span>
          <span className="min-w-0 flex-1 truncate">{s.summary === s.tool ? "" : s.summary}</span>
          <span className="shrink-0 tabular-nums text-fg-3">{fmtClock(s.at)}</span>
        </>
      }
    >
      <div className="mb-1 text-badge text-fg-3">{t(s.kind === "tool_call" ? `${k}.args` : `${k}.result`)}</div>
      <Pre text={body} />
    </Disclosure>
  );
}

/** 一串连续的工具调用：默认收起，只显示次数、用到的工具和出错数 */
function ToolGroup({ steps }: { steps: DreamStep[] }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const calls = steps.filter((s) => s.kind === "tool_call");
  const errors = steps.filter(isError).length;
  const names = [...new Set(steps.map((s) => s.tool).filter(Boolean))] as string[];
  const shown = names.slice(0, 3).join("、") + (names.length > 3 ? t(`${k}.toolsMore`, { count: names.length - 3 }) : "");
  return (
    <div className="ps-10">
      <Disclosure
        tone={errors ? "danger" : undefined}
        className="bg-subtle/60"
        summary={
          <>
            <Wrench className="h-3.5 w-3.5 shrink-0 text-fg-3" />
            <span className="shrink-0 text-fg-1">{t(`${k}.toolGroup`, { count: calls.length || steps.length })}</span>
            <span className="min-w-0 flex-1 truncate font-mono text-fg-3">{shown}</span>
            {errors > 0 && <span className="shrink-0">{t(`${k}.toolErrors`, { count: errors })}</span>}
          </>
        }
      >
        <div className="flex flex-col gap-1.5">
          {steps.map((s) => (
            <ToolRow key={s.seq} s={s} />
          ))}
        </div>
      </Disclosure>
    </div>
  );
}

function Note({ s }: { s: DreamStep }) {
  return (
    <div className="flex items-start gap-2 ps-10 text-caption text-fg-2">
      <Flag className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3" />
      <span className="min-w-0 flex-1">{s.summary}</span>
      <span className="shrink-0 tabular-nums text-fg-3">{fmtClock(s.at)}</span>
    </div>
  );
}


// ─── 分组 ────────────────────────────────────────────────────────────────────

/** 只读 / 收尾工具：算进「过程」折叠起来；其余工具都是改动，单独一行大字显示 */
const PROCESS_TOOLS = new Set([
  "project_file_exists",
  "project_rg_search",
  "project_read_snippet",
  "project_git_log",
  "read_session_transcript",
  "memory_get",
  "memory_search",
  "wiki_list",
  "wiki_read_page",
  "finish_phase",
]);
const MEMORY_ID = /\bm_[0-9a-f]{8,}\b/g;

/** 一个阶段里的一行 */
type Item =
  | { kind: "process"; steps: DreamStep[] }
  | { kind: "action"; call: DreamStep; result?: DreamStep; batch: number }
  | { kind: "batch"; step: DreamStep; index: number }
  | { kind: "note"; step: DreamStep };
type Group = { phase: string; steps: DreamStep[]; items: Item[]; rounds: number; tools: number };
/** 一批核验：要核验哪些记忆、已经有结论的有哪些 */
type Batch = { ids: string[]; done: Set<string> };

/** 一次模型请求写的思考（带 Token 数）；扫描、检索回放、重试这类智忆自己写的说明不算一轮，单独一行显示 */
const isRound = (s: DreamStep) => s.kind === "thought" && !!s.payload && typeof s.payload === "object" && "tokensIn" in s.payload;
const argsOf = (s: DreamStep) => ((s.payload ?? {}) as Record<string, unknown>);
const strs = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : typeof v === "string" ? v.split(/[,，\s]+/).filter(Boolean) : []);

/** 一条改动涉及的记忆 ID */
function actionIds(call: DreamStep): string[] {
  const a = argsOf(call);
  switch (call.tool) {
    case "mark_verified":
    case "mark_fact_mismatch":
      return strs(a.memory_id);
    case "merge_duplicates":
      return [...strs(a.keep_id), ...strs(a.duplicate_ids)];
    case "raise_conflict":
      return strs(a.memory_ids);
    default:
      return strs(a.memory_id);
  }
}

function group(steps: DreamStep[]): { groups: Group[]; batches: Batch[] } {
  const groups: Group[] = [];
  const batches: Batch[] = [];
  let open: Extract<Item, { kind: "action" }> | null = null;
  for (const s of steps) {
    let g = groups[groups.length - 1];
    if (!g || g.phase !== s.phase) {
      g = { phase: s.phase, steps: [], items: [], rounds: 0, tools: 0 };
      groups.push(g);
      open = null;
    }
    g.steps.push(s);
    if (isRound(s)) g.rounds += 1;
    if (s.kind === "tool_call") g.tools += 1;
    const last = g.items[g.items.length - 1];
    if (s.kind === "batch_start") {
      const items = (argsOf(s).items as { id: string }[] | undefined) ?? [];
      batches.push({ ids: items.map((x) => x.id), done: new Set() });
      g.items.push({ kind: "batch", step: s, index: batches.length - 1 });
      open = null;
    } else if (s.kind === "tool_call" && s.tool && !PROCESS_TOOLS.has(s.tool)) {
      open = { kind: "action", call: s, batch: batches.length - 1 };
      g.items.push(open);
      const b = batches[batches.length - 1];
      if (b) for (const id of actionIds(s)) b.done.add(id);
    } else if (s.kind === "tool_result" && open && !open.result && open.call.tool === s.tool) {
      open.result = s;
      open = null;
    } else if (isRound(s) || s.kind === "tool_call" || s.kind === "tool_result") {
      if (last?.kind === "process") last.steps.push(s);
      else g.items.push({ kind: "process", steps: [s] });
    } else {
      g.items.push({ kind: "note", step: s });
      open = null;
    }
  }
  return { groups, batches };
}

/** 这一批开始以来提到过、还没有结论的记忆（最近提到的在前）：运行中显示「正在核验」 */
function mentioned(steps: DreamStep[], pending: (id: string) => boolean): string[] {
  const out: string[] = [];
  for (let i = steps.length - 1; i >= 0 && out.length < 3; i--) {
    const s = steps[i];
    if (s.kind === "batch_start") break;
    const text = `${s.summary} ${typeof s.payload === "string" ? s.payload : JSON.stringify(s.payload ?? "")}`;
    for (const id of text.match(MEMORY_ID) ?? []) {
      if (!out.includes(id) && pending(id)) out.push(id);
      if (out.length >= 3) break;
    }
  }
  return out;
}

// ─── 行 ──────────────────────────────────────────────────────────────────────

type Titles = Map<string, string>;
const titleOf = (titles: Titles, id: string) => titles.get(id) ?? id;

/** 第几批、几条记忆、处理了几条 */
function BatchRow({ step, batch }: { step: DreamStep; batch?: Batch }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const a = argsOf(step);
  const count = batch?.ids.length ?? 0;
  const done = batch ? batch.ids.filter((id) => batch.done.has(id)).length : 0;
  return (
    <div className="flex items-center gap-2 pt-1 text-body font-semibold text-fg-1">
      <Layers className="h-4 w-4 shrink-0 text-action-text" />
      <span className="min-w-0 flex-1 truncate">{t(`${k}.batch`, { batch: a.batch ?? "?", of: a.of ?? "?", count })}</span>
      {count > 0 && <span className="shrink-0 text-caption font-normal tabular-nums text-fg-3">{t(`${k}.batchProgress`, { done, count })}</span>}
      <span className="shrink-0 text-caption font-normal tabular-nums text-fg-3">{fmtClock(step.at)}</span>
    </div>
  );
}

/** 一条改动：核验结论用大字写记忆标题，其它改动写动作和对象 */
function ActionRow({ item, titles }: { item: Extract<Item, { kind: "action" }>; titles: Titles }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const { call, result } = item;
  const a = argsOf(call);
  const res = (result?.payload ?? {}) as Record<string, unknown>;
  const failed = !!result && isError(result);
  const ids = actionIds(call);
  const resTitle = typeof res.title === "string" ? res.title : "";
  let Icon = PenLine;
  let tone = "text-fg-2";
  let label = t(`${k}.actions.${call.tool}`, { defaultValue: call.tool ?? "" });
  let note = typeof a.note === "string" ? a.note : typeof a.reason === "string" ? a.reason : "";
  if (call.tool === "mark_verified") {
    Icon = CheckCircle2;
    tone = "text-success-text";
    label = t(`${k}.verdict.${a.corroborated ? "corroborated" : "verified"}`);
  } else if (call.tool === "mark_fact_mismatch") {
    const review = !!res.proposal;
    Icon = review ? Scale : XCircle;
    tone = review ? "text-warning-text" : "text-danger-text";
    label = t(`${k}.verdict.${review ? "review" : "mismatch"}`);
  } else if (call.tool === "merge_duplicates") {
    Icon = GitMerge;
    label = t(`${k}.verdict.merged`);
  } else if (call.tool === "raise_conflict") {
    Icon = Scale;
    tone = "text-warning-text";
    label = t(`${k}.verdict.conflict`);
    note = typeof a.reason === "string" ? a.reason : "";
  }
  if (failed) {
    Icon = CircleSlash;
    tone = "text-danger-text";
    note = result!.summary;
  }
  // 标题：核验类写记忆标题（几条就列几条），其它写摘要里括号中的对象
  const target =
    ids.length > 0
      ? ids.map((id, i) => (i === 0 && resTitle ? resTitle : titleOf(titles, id))).join("、")
      : typeof a.title === "string"
        ? a.title
        : (call.summary.match(/（(.*)）$/)?.[1] ?? "");
  return (
    <div className="flex gap-3">
      <span aria-hidden="true" className={cn("mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center", tone)}>
        <Icon className="h-[18px] w-[18px]" strokeWidth={1.8} />
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <div className="flex items-baseline gap-2">
          <span className={cn("shrink-0 text-caption font-medium", tone)}>{failed ? t(`${k}.verdict.failed`) : label}</span>
          {ids.length > 0 && <span className="min-w-0 truncate font-mono text-[11px] text-fg-3">{ids.join(" ")}</span>}
          <span className="ms-auto shrink-0 text-caption tabular-nums text-fg-3">{fmtClock(call.at)}</span>
        </div>
        {target && <div className="text-body font-medium text-fg-1">{target}</div>}
        {note && <div className="line-clamp-2 text-caption text-fg-3">{note}</div>}
      </div>
    </div>
  );
}

/** 正在核验的记忆：大字写标题 */
function NowChecking({ now, titles }: { now: string[]; titles: Titles }) {
  const { t } = useTranslation();
  return (
    <div className="flex gap-3">
      <span aria-hidden="true" className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center text-action-text">
        <Loader2 className="h-[18px] w-[18px] animate-spin" strokeWidth={1.8} />
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="text-caption font-medium text-action-text">{t("brain.dream.chat.nowChecking")}</span>
        {now.map((id) => (
          <div key={id} className="text-body font-medium text-fg-1">
            {titleOf(titles, id)}
            <span className="ms-2 font-mono text-[11px] font-normal text-fg-3">{id}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

/** 过程：思考和读代码的工具调用，默认收起；运行中的最后一块显示「核验中…」和正在核验的记忆 */
function ProcessBlock({ steps, live, phase, now, titles }: { steps: DreamStep[]; live: boolean; phase: string; now: string[]; titles: Titles }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const rounds = steps.filter(isRound).length;
  const tools = steps.filter((s) => s.kind === "tool_call").length;
  // 展开后：思考一条条，连续的工具调用合成一组
  const sub: ({ kind: "step"; step: DreamStep } | { kind: "tools"; steps: DreamStep[] })[] = [];
  for (const s of steps) {
    const last = sub[sub.length - 1];
    if (isTool(s)) {
      if (last?.kind === "tools") last.steps.push(s);
      else sub.push({ kind: "tools", steps: [s] });
    } else sub.push({ kind: "step", step: s });
  }
  const errors = steps.filter(isError).length;
  return (
    <div className="flex flex-col gap-1.5">
      {live && now.length > 0 && <NowChecking now={now} titles={titles} />}
      <div className="ps-10">
        <Disclosure
          tone={errors ? "danger" : undefined}
          className="bg-subtle/60"
          summary={
            <>
              {live ? <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-action-text" /> : <Brain className="h-3.5 w-3.5 shrink-0 text-fg-3" />}
              <span className={cn("shrink-0", live ? "text-action-text" : "text-fg-1")}>{live ? t(`${k}.${phase === "fact_check" ? "checking" : "busy"}`) : t(`${k}.process`, { rounds, tools })}</span>
              {live && <span className="min-w-0 flex-1 truncate text-fg-3">{t(`${k}.process`, { rounds, tools })}</span>}
              {errors > 0 && <span className="ms-auto shrink-0">{t(`${k}.toolErrors`, { count: errors })}</span>}
            </>
          }
        >
          <div className="flex flex-col gap-3 py-1">
            {sub.map((it) => (it.kind === "tools" ? <ToolGroup key={`t${it.steps[0].seq}`} steps={it.steps} /> : <Thought key={it.step.seq} s={it.step} />))}
          </div>
        </Disclosure>
      </div>
    </div>
  );
}

type NodeState = "done" | "active" | "paused" | "pending";

/** 右侧流程图的节点：五个阶段 + 运行里出现过的其它阶段（如 done） */
function useFlow(groups: Group[], run?: DreamRun) {
  return useMemo(() => {
    const seen = new Map<string, { rounds: number; tools: number; first: number }>();
    groups.forEach((g, i) => {
      const x = seen.get(g.phase) ?? { rounds: 0, tools: 0, first: i };
      x.rounds += g.rounds;
      x.tools += g.tools;
      seen.set(g.phase, x);
    });
    const order = [...DREAM_PHASES, ...[...seen.keys()].filter((p) => !(DREAM_PHASES as readonly string[]).includes(p))];
    const cur = run ? (run.phase === "done" ? DREAM_PHASES.length : DREAM_PHASES.indexOf(run.phase as (typeof DREAM_PHASES)[number])) : -1;
    return order.map((phase) => {
      const i = DREAM_PHASES.indexOf(phase as (typeof DREAM_PHASES)[number]);
      let state: NodeState = seen.has(phase) ? "done" : "pending";
      if (run && i >= 0) {
        if (run.status === "completed" || i < cur) state = "done";
        else if (i === cur) state = run.status === "running" ? "active" : "paused";
        else state = "pending";
      }
      if (phase === "done") state = seen.has(phase) ? "done" : "pending";
      return { phase, state, ...(seen.get(phase) ?? { rounds: 0, tools: 0, first: -1 }) };
    });
  }, [groups, run]);
}

/** 整次的模型轮数和工具次数（顶部那一行用） */
export function countRounds(steps: DreamStep[]) {
  return { rounds: steps.filter(isRound).length, tools: steps.filter((s) => s.kind === "tool_call").length };
}

/** 记忆 ID → 标题：批次开头列出的、改动结果里带回来的，再加上调用方给的（本次改过的记忆） */
function useTitles(steps: DreamStep[], extra?: Record<string, string>) {
  return useMemo(() => {
    const m: Titles = new Map(Object.entries(extra ?? {}));
    for (const s of steps) {
      if (s.kind === "batch_start") for (const x of (argsOf(s).items as { id: string; title: string }[] | undefined) ?? []) if (x.title) m.set(x.id, x.title);
    }
    return m;
  }, [steps, extra]);
}

export function DreamChat({ steps, live, phaseLabel, run, titles: extraTitles }: { steps: DreamStep[]; live: boolean; phaseLabel: (p: string) => string; run?: DreamRun; titles?: Record<string, string> }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const scrollRef = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const { groups, batches } = useMemo(() => group(steps), [steps]);
  const titles = useTitles(steps, extraTitles);
  const flow = useFlow(groups, run);
  const [current, setCurrent] = useState(0);
  // 运行中：停在底部时跟随新步骤
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el && live && stick.current) el.scrollTop = el.scrollHeight;
  }, [steps.length, live]);
  useEffect(() => {
    const el = scrollRef.current;
    if (el && live) el.scrollTop = el.scrollHeight;
  }, [live]);
  const spy = () => {
    const el = scrollRef.current;
    if (!el) return;
    const top = el.scrollTop + 48;
    let idx = 0;
    el.querySelectorAll<HTMLElement>("[data-group]").forEach((sec) => {
      if (sec.offsetTop <= top) idx = Number(sec.dataset.group);
    });
    setCurrent(idx);
  };
  useEffect(spy, [groups.length]);
  const jump = (groupIndex: number) => {
    const el = scrollRef.current;
    const sec = el?.querySelector<HTMLElement>(`[data-group="${groupIndex}"]`);
    if (!el || !sec) return;
    stick.current = false;
    el.scrollTo({ top: sec.offsetTop - 8, behavior: "smooth" });
  };
  const currentPhase = groups[current]?.phase;
  const lastGroup = groups[groups.length - 1];
  const lastItem = lastGroup?.items[lastGroup.items.length - 1];
  const liveProcess = live && lastItem?.kind === "process";
  // 正在核验的记忆：当前这批还没有结论、过程里最近提到的；没有批次信息的旧运行，就看提到的记忆里哪些还没结论
  const now = useMemo(() => {
    if (!live || lastGroup?.phase !== "fact_check") return [];
    const b = batches[batches.length - 1];
    // 没有批次信息的旧运行：提到的记忆里还没有结论的
    const doneAll = new Set(lastGroup.items.flatMap((it) => (it.kind === "action" ? actionIds(it.call) : [])));
    const pending = b ? (id: string) => b.ids.includes(id) && !b.done.has(id) : (id: string) => !doneAll.has(id);
    return mentioned(lastGroup.steps, pending);
  }, [live, lastGroup, batches]);
  return (
    <div className="flex h-full min-h-0">
      <div
        ref={scrollRef}
        className="relative min-w-0 flex-1 overflow-y-auto"
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
          spy();
        }}
      >
        <div className="mx-auto flex w-full max-w-[860px] flex-col gap-3 px-5 py-4" role="log" aria-live={live ? "polite" : "off"} aria-label={t(`${k}.aria`)}>
          {groups.map((g, i) => (
            <section key={`${g.phase}-${i}`} data-group={i} className="flex flex-col gap-3">
              <div className="flex items-center gap-3 pt-1 text-caption text-fg-3">
                <span className="h-px flex-1 bg-border" />
                <span className="font-medium text-fg-2">{phaseLabel(g.phase)}</span>
                <span className="h-px flex-1 bg-border" />
              </div>
              {g.items.map((it, j) => {
                const isLast = i === groups.length - 1 && j === g.items.length - 1;
                if (it.kind === "process") return <ProcessBlock key={`p${it.steps[0].seq}`} steps={it.steps} live={live && isLast} phase={g.phase} now={isLast ? now : []} titles={titles} />;
                if (it.kind === "action") return <ActionRow key={`a${it.call.seq}`} item={it} titles={titles} />;
                if (it.kind === "batch") return <BatchRow key={`b${it.step.seq}`} step={it.step} batch={batches[it.index]} />;
                return <Note key={it.step.seq} s={it.step} />;
              })}
            </section>
          ))}
          {live && !liveProcess && now.length > 0 && <NowChecking now={now} titles={titles} />}
          {live && !liveProcess && (
            <div className="flex items-center gap-2 ps-10 text-caption text-fg-3">
              <span className="inline-flex h-2 w-2 animate-pulse rounded-full bg-action" />
              {t(`${k}.${lastGroup?.phase === "fact_check" ? "checking" : "working"}`)}
            </div>
          )}
        </div>
      </div>
      <nav aria-label={t(`${k}.flow`)} className="hidden w-[200px] shrink-0 overflow-y-auto border-s border-border px-3 py-4 md:block">
        <div className="mb-3 text-caption font-semibold text-fg-3">{t(`${k}.flow`)}</div>
        <ol className="m-0 flex list-none flex-col p-0">
          {flow.map((n, i) => {
            const here = n.phase === currentPhase;
            const reachable = n.first >= 0;
            return (
              <li key={n.phase} className="relative flex gap-2.5 pb-4 last:pb-0">
                {i < flow.length - 1 && (
                  <span aria-hidden="true" className={cn("absolute start-[11px] top-6 h-[calc(100%-20px)] w-px", n.state === "done" ? "bg-success/50" : "bg-border")} />
                )}
                <span
                  aria-hidden="true"
                  className={cn(
                    "relative z-[1] flex h-6 w-6 shrink-0 items-center justify-center rounded-full border text-[11px] font-semibold tabular-nums",
                    n.state === "done" && "border-success bg-success text-white",
                    n.state === "active" && "border-action bg-action-soft text-action-text",
                    n.state === "paused" && "border-warning bg-warning-soft text-warning-text",
                    n.state === "pending" && "border-border bg-surface text-fg-3",
                  )}
                >
                  {n.state === "done" ? <Check className="h-3.5 w-3.5" strokeWidth={2.4} /> : n.state === "active" ? <span className="h-2 w-2 animate-pulse rounded-full bg-action" /> : i + 1}
                </span>
                <button
                  type="button"
                  disabled={!reachable}
                  aria-current={here ? "step" : undefined}
                  onClick={() => jump(n.first)}
                  className={cn(
                    "flex min-w-0 flex-1 flex-col rounded-control px-1.5 py-0.5 text-start transition-colors enabled:hover:bg-subtle disabled:cursor-default",
                    here && "bg-selected",
                  )}
                >
                  <span className={cn("text-caption", reachable ? "font-medium text-fg-1" : "text-fg-3")}>{phaseLabel(n.phase)}</span>
                  <span className="text-[11px] text-fg-3">
                    {reachable ? t(`${k}.flowMeta`, { rounds: n.rounds, tools: n.tools }) : n.state === "done" ? t(`${k}.flowSkipped`) : t(`${k}.flowPending`)}
                  </span>
                </button>
              </li>
            );
          })}
        </ol>
        {run && <div className="mt-4 text-[11px] tabular-nums text-fg-3">{t("brain.dream.progress", { pct: run.progressPct })}</div>}
      </nav>
    </div>
  );
}
