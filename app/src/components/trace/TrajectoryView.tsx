// 轨迹视图（界面取自 @deepseek-ai/dsh-client-ui-trajectory，MIT）。
// 样式模块在 dsh/*.module.css，组件按它的 DOM 结构与类名编写，数据来自会话记录。
//   工具栏：时长（等宽 / 实际时长）、收起轮次、收起调用、收起子调用、搜索
//   时间概览：输入 / 模型 / 工具三条泳道；拖选区间聚焦记录，双击清除
//   事件记录表：轮次标签、请求编号、类型标签、内容与「→ 结果」
//   事件详情：可拖宽；记录与请求各有自己的页签
import { ChevronRight, Search, Settings, Sparkle, User } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { useBlockContent } from "@/lib/query/sessions";
import type { ContentRef, MessageMeta, SessionMeta, SessionMessage, TurnIndex } from "@/types";
import table from "./dsh/TrajectoryTable.module.css";
import timelineCss from "./dsh/TrajectoryTimeline.module.css";
import toolbarCss from "./dsh/TrajectoryToolbar.module.css";
import views from "./dsh/views.module.css";
import "./dsh/tokens.css";
import { makeTrajectoryT, type TrajectoryKey, type TrajectoryT } from "./dsh/locale";
import { buildTrajectory, stateOf, type Cell, type CellKind, type RecordState, type TrajectoryModel } from "./trajectoryModel";

// ── 文案与格式（同 dsh） ──────────────────────────────────────────────────────

const KIND_LABEL_KEY: Record<CellKind, TrajectoryKey> = {
  user: "kind.user",
  context: "kind.context",
  compacted: "kind.compacted",
  message: "kind.assistant",
  tool: "kind.tool",
  subtool: "kind.subtool",
};

const KIND_CLASS: Record<CellKind, string> = {
  user: table.user,
  context: table.contextGreen,
  compacted: table.compacted,
  message: table.assistantVioletBright,
  tool: table.toolAmber,
  subtool: table.subtoolAmber,
};

function ToolWrenchIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M14 3.3a3.8 3.8 0 0 1-4.8 4.8l-5.1 5.1a1.6 1.6 0 1 1-2.3-2.3l5.1-5.1A3.8 3.8 0 0 1 11.7 1l-2.3 2.3 2.3 2.3L14 3.3Z" />
    </svg>
  );
}
function InformationIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
      <circle cx="8" cy="8" r="6.7" />
      <circle cx="8" cy="5.5" r=".85" fill="currentColor" stroke="none" />
      <path d="M8 7.75v3.4" strokeWidth="1.8" />
    </svg>
  );
}
function CompactedIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m2.5 2.5 3.75 3.75M3 6.25h3.25V3" />
      <path d="m13.5 2.5-3.75 3.75M13 6.25H9.75V3" />
      <path d="m2.5 13.5 3.75-3.75M3 9.75h3.25V13" />
      <path d="m13.5 13.5-3.75-3.75M13 9.75H9.75V13" />
    </svg>
  );
}
const KIND_ICON: Record<CellKind, ReactNode> = {
  user: <User size={13} strokeWidth={1.6} />,
  context: <InformationIcon />,
  compacted: <CompactedIcon />,
  message: <Sparkle size={13} strokeWidth={1.6} />,
  tool: <ToolWrenchIcon />,
  subtool: <ToolWrenchIcon />,
};

function formatDurationMs(ms: number | null, t: TrajectoryT): string {
  if (ms === null || !Number.isFinite(ms)) return t("timing.notAvailable");
  if (ms < 1_000) return t("unit.milliseconds", { value: Math.round(ms) });
  return t("unit.seconds", { value: (ms / 1_000).toFixed(ms < 10_000 ? 2 : 1) });
}
const formatElapsed = (seconds: number | null, t: TrajectoryT) => formatDurationMs(seconds === null ? null : seconds * 1000, t);

function formatStartedAt(ts: number | null, t: TrajectoryT): string {
  if (ts === null || !Number.isFinite(ts)) return t("timing.notAvailable");
  const d = new Date(ts);
  const two = (v: number) => String(v).padStart(2, "0");
  const three = (v: number) => String(v).padStart(3, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}.${three(d.getMilliseconds())}`;
}

const statusLabel = (state: RecordState, t: TrajectoryT) =>
  t(state === "error" ? "status.failed" : state === "running" ? "status.pending" : "status.completed");

const stepLabel = (step: number, t: TrajectoryT) => (step === 0 ? t("group.message") : t("group.step", { step }));
const turnLabel = (turn: number, t: TrajectoryT) => t("turn.label", { turn });
const tokens = (value: number, t: TrajectoryT) => t("unit.tokens", { value: value.toLocaleString() });

// ── 记录表的行 ───────────────────────────────────────────────────────────────

interface Row {
  cell: Cell;
  turnStart: boolean;
  groupStart: boolean;
  turnEnd: boolean;
  collapsedSummary?: string;
  collapsedSummaryKind?: "turn" | "assistant";
}

function summarizeTurn(cells: Cell[], t: TrajectoryT): string {
  const steps = new Set(cells.filter((c) => c.step > 0).map((c) => c.step)).size;
  const calls = cells.filter((c) => c.kind === "tool" || c.kind === "subtool").length;
  return [t(steps === 1 ? "summary.steps.one" : "summary.steps.other", { count: steps }), t(calls === 1 ? "summary.toolCalls.one" : "summary.toolCalls.other", { count: calls })].join(" · ");
}

function summarizeCalls(cells: Cell[], t: TrajectoryT): string {
  const names = [...new Set(cells.map((c) => c.toolName ?? c.text.split(" · ")[0]).filter(Boolean))];
  const summary = t(cells.length === 1 ? "summary.toolCalls.one" : "summary.toolCalls.other", { count: cells.length });
  return names.length ? `${summary} · ${names.join(", ")}` : summary;
}

function buildRows(model: TrajectoryModel, visible: (c: Cell) => boolean, collapsedTurns: Set<number>, collapsedAssistants: Set<number>, t: TrajectoryT): Row[] {
  const rows: Row[] = [];
  for (const turn of model.turns) {
    const cells = turn.cells.filter(visible);
    if (!cells.length) continue;
    if (collapsedTurns.has(turn.turn) && cells.length > 1) {
      rows.push({ cell: cells[0], turnStart: true, groupStart: true, turnEnd: false });
      rows.push({ cell: cells[0], turnStart: false, groupStart: false, turnEnd: true, collapsedSummary: summarizeTurn(cells.slice(1), t), collapsedSummaryKind: "turn" });
      continue;
    }
    for (let i = 0; i < cells.length; i++) {
      const cell = cells[i];
      const prev = cells[i - 1];
      rows.push({ cell, turnStart: i === 0, groupStart: !prev || prev.step !== cell.step, turnEnd: i === cells.length - 1 });
      if (cell.kind === "message" && collapsedAssistants.has(cell.index)) {
        const calls: Cell[] = [];
        for (let j = i + 1; j < cells.length && (cells[j].kind === "tool" || cells[j].kind === "subtool"); j++) calls.push(cells[j]);
        if (calls.length) {
          rows[rows.length - 1] = { ...rows[rows.length - 1], turnEnd: false };
          rows.push({ cell, turnStart: false, groupStart: false, turnEnd: i + calls.length === cells.length - 1, collapsedSummary: summarizeCalls(calls, t), collapsedSummaryKind: "assistant" });
          i += calls.length;
        }
      }
    }
  }
  return rows;
}

// ── 主视图 ───────────────────────────────────────────────────────────────────

interface Props {
  session: SessionMeta;
  messages: SessionMessage[];
  turnIndex: TurnIndex[];
  loading: boolean;
  listQuery: string;
}

export function TrajectoryView({ session, messages, turnIndex, loading, listQuery }: Props) {
  const { i18n } = useTranslation();
  const t = useMemo(() => makeTrajectoryT(i18n.language), [i18n.language]);
  const model = useMemo(() => buildTrajectory(messages, turnIndex), [messages, turnIndex]);
  const [actualDuration, setActualDuration] = useState(false);
  const [collapsedTurns, setCollapsedTurns] = useState<Set<number>>(new Set());
  const [collapsedAssistants, setCollapsedAssistants] = useState<Set<number>>(new Set());
  const [subCallsCollapsed, setSubCallsCollapsed] = useState(false);
  const [query, setQuery] = useState("");
  const [range, setRange] = useState<{ start: number; end: number } | null>(null);
  const [selected, setSelected] = useState<{ type: "record"; index: number } | { type: "request"; number: number } | null>(null);

  useEffect(() => {
    setSelected(null);
    setRange(null);
    setQuery("");
    setCollapsedTurns(new Set());
    setCollapsedAssistants(new Set());
  }, [session.sourcePath]);

  const phrase = (query || listQuery).trim().toLowerCase();
  const matches = useMemo(() => {
    if (!phrase) return null;
    return new Set(
      model.cells
        .filter((c) => [c.text, c.inputDetail, c.outputDetail, c.resultText, c.thinkingDetail].some((v) => v?.toLowerCase().includes(phrase)))
        .map((c) => c.index),
    );
  }, [model, phrase]);

  const timeline = useMemo(() => deriveTimeline(model, actualDuration), [model, actualDuration]);
  const focus = useMemo(() => {
    if (!range || !timeline) return null;
    return new Set(timeline.spans.filter((s) => s.start <= range.end && s.end >= range.start).map((s) => s.index));
  }, [range, timeline]);

  const collapsibleTurns = model.turns.filter((turn) => turn.cells.length > 1).map((turn) => turn.turn);
  const assistantsWithCalls = model.cells.filter((c) => c.kind === "message" && (c.toolCalls?.length ?? 0) > 0).map((c) => c.index);
  const allTurnsCollapsed = collapsibleTurns.length > 0 && collapsibleTurns.every((n) => collapsedTurns.has(n));
  const allAssistantsCollapsed = assistantsWithCalls.length > 0 && assistantsWithCalls.every((n) => collapsedAssistants.has(n));

  const selectRecord = (index: number) => {
    const cell = model.cells[index];
    if (!cell) return;
    setSelected({ type: "record", index });
    if (collapsedTurns.has(cell.turn)) setCollapsedTurns((s) => { const n = new Set(s); n.delete(cell.turn); return n; });
    if (cell.parentMessage !== undefined && collapsedAssistants.has(cell.parentMessage))
      setCollapsedAssistants((s) => { const n = new Set(s); n.delete(cell.parentMessage!); return n; });
  };

  if (!model.cells.length) {
    return (
      <div className={`dsh-trajectory ${views.root}`}>
        <div className={table.historyLoading} role="status">
          <span className={table.historyLoadingBar}>{loading ? t("history.loadingTrajectory") : t("record.noContent")}</span>
        </div>
      </div>
    );
  }

  return (
    <div className={`dsh-trajectory ${views.root}`}>
      <div className={toolbarCss.root} role="toolbar" aria-label={t("toolbar.aria")}>
        <div className={toolbarCss.inner}>
          <div className={toolbarCss.actions}>
            <button
              type="button"
              className={toolbarCss.toggle}
              aria-label={t("toolbar.useActualDuration")}
              aria-pressed={actualDuration}
              title={actualDuration ? t("toolbar.useEqualWidth") : t("toolbar.useActualDuration")}
              onClick={() => {
                setActualDuration((v) => !v);
                setRange(null);
              }}
            >
              <svg className={toolbarCss.toggleIcon} viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <circle cx="8" cy="8" r="5.25" />
                <path d="M8 4.75V8l2.25 1.5" />
              </svg>
              {t("toolbar.duration")}
            </button>
            <button
              type="button"
              className={toolbarCss.action}
              aria-pressed={allTurnsCollapsed}
              title={allTurnsCollapsed ? t("toolbar.expandTurns") : t("toolbar.collapseTurns")}
              onClick={() => setCollapsedTurns(allTurnsCollapsed ? new Set() : new Set(collapsibleTurns))}
            >
              <span className={toolbarCss.actionIcon} aria-hidden="true">{allTurnsCollapsed ? "⊞" : "⊟"}</span>
              {t("toolbar.turns")}
            </button>
            <button
              type="button"
              className={toolbarCss.action}
              aria-pressed={allAssistantsCollapsed}
              title={allAssistantsCollapsed ? t("toolbar.expandCalls") : t("toolbar.collapseCalls")}
              onClick={() => setCollapsedAssistants(allAssistantsCollapsed ? new Set() : new Set(assistantsWithCalls))}
            >
              <span className={toolbarCss.actionIcon} aria-hidden="true">{allAssistantsCollapsed ? "⊞" : "⊟"}</span>
              {t("toolbar.calls")}
            </button>
            <button
              type="button"
              className={toolbarCss.action}
              aria-pressed={subCallsCollapsed}
              title={subCallsCollapsed ? t("toolbar.expandSubCalls") : t("toolbar.collapseSubCalls")}
              onClick={() => setSubCallsCollapsed((v) => !v)}
            >
              <span className={toolbarCss.actionIcon} aria-hidden="true">{subCallsCollapsed ? "⊞" : "⊟"}</span>
              {t("toolbar.subCalls")}
            </button>
          </div>
          <div className={toolbarCss.search}>
            <Search size={11} className={toolbarCss.searchIcon} />
            <input
              type="search"
              className={toolbarCss.searchInput}
              aria-label={t("toolbar.search")}
              placeholder={t("toolbar.searchPlaceholder")}
              value={query}
              onChange={(e) => setQuery(e.currentTarget.value)}
            />
          </div>
        </div>
      </div>

      <Timeline
        t={t}
        timeline={timeline}
        selectedIndex={selected?.type === "record" ? selected.index : selected ? model.requests[selected.number - 1]?.messageIndex : undefined}
        matches={matches}
        range={range}
        onRangeChange={setRange}
        onSelect={selectRecord}
      />

      <div className={views.ledger}>
        <Ledger
          t={t}
          session={session}
          model={model}
          rows={buildRows(model, (c) => matches === null || matches.has(c.index), collapsedTurns, collapsedAssistants, t)}
          focus={focus}
          matches={matches}
          selected={selected}
          onSelectRecord={selectRecord}
          onSelectRequest={(number) => setSelected({ type: "request", number })}
          onClear={() => {
            setSelected(null);
            setRange(null);
          }}
          onToggleTurn={(turn) => setCollapsedTurns((s) => { const n = new Set(s); if (n.has(turn)) n.delete(turn); else n.add(turn); return n; })}
          onToggleAssistant={(index) => setCollapsedAssistants((s) => { const n = new Set(s); if (n.has(index)) n.delete(index); else n.add(index); return n; })}
        />
      </div>
    </div>
  );
}

// ── 时间概览（同 dsh：等宽「操作序列」或实际时长；实际时长下压缩空闲） ───────────────────

interface Span {
  index: number;
  kind: CellKind;
  lane: number;
  start: number;
  end: number;
  isError: boolean;
  label: string;
  durationMs: number | null;
  startedAt: number | null;
}

interface TimelineModel {
  start: number;
  end: number;
  spans: Span[];
  turnBoundaries: { turn: number; time: number }[];
}

const laneFor = (kind: CellKind) => (kind === "tool" || kind === "subtool" ? 2 : kind === "message" || kind === "compacted" ? 1 : 0);

function deriveTimeline(model: TrajectoryModel, actualDuration: boolean): TimelineModel | null {
  const spans: Span[] = [];
  const turnBoundaries: { turn: number; time: number }[] = [];
  if (!actualDuration) {
    // 操作序列：每条记录等宽
    for (const turn of model.turns) {
      turnBoundaries.push({ turn: turn.turn, time: spans.length });
      for (const c of turn.cells) {
        const at = spans.length;
        spans.push({ index: c.index, kind: c.kind, lane: laneFor(c.kind), start: at, end: at + 1, isError: !!c.isError, label: c.text, durationMs: c.timeSeconds === null ? null : c.timeSeconds * 1000, startedAt: c.startedAt });
      }
    }
    return spans.length ? { start: 0, end: spans.length, spans, turnBoundaries } : null;
  }
  // 实际时长：按记录的开始时间与时长排布，去掉记录之间的空闲
  const raw = model.cells
    .filter((c) => c.startedAt !== null)
    .map((c) => ({ c, start: c.startedAt!, end: c.startedAt! + Math.max(0, (c.timeSeconds ?? 0) * 1000) }))
    .sort((a, b) => a.start - b.start || a.end - b.end);
  if (!raw.length) return null;
  let removed = 0;
  let covered: number | null = null;
  const offset = new Map<number, number>();
  for (const r of raw) {
    if (covered !== null && r.start > covered) removed += r.start - covered;
    offset.set(r.c.index, removed);
    covered = covered === null ? r.end : Math.max(covered, r.end);
  }
  for (const r of raw) {
    const o = offset.get(r.c.index) ?? 0;
    spans.push({ index: r.c.index, kind: r.c.kind, lane: laneFor(r.c.kind), start: r.start - o, end: r.end - o, isError: !!r.c.isError, label: r.c.text, durationMs: r.c.timeSeconds === null ? null : r.c.timeSeconds * 1000, startedAt: r.c.startedAt });
  }
  for (const turn of model.turns) {
    const s = spans.filter((sp) => model.cells[sp.index].turn === turn.turn);
    if (s.length) turnBoundaries.push({ turn: turn.turn, time: Math.min(...s.map((x) => x.start)) });
  }
  return { start: Math.min(...spans.map((s) => s.start)), end: Math.max(...spans.map((s) => s.end)), spans, turnBoundaries };
}

function Timeline({
  t,
  timeline,
  selectedIndex,
  matches,
  range,
  onRangeChange,
  onSelect,
}: {
  t: TrajectoryT;
  timeline: TimelineModel | null;
  selectedIndex?: number;
  matches: Set<number> | null;
  range: { start: number; end: number } | null;
  onRangeChange: (range: { start: number; end: number } | null) => void;
  onSelect: (index: number) => void;
}) {
  const trackRef = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; fraction: number; moved: boolean } | null>(null);
  const [draft, setDraft] = useState<{ start: number; end: number } | null>(null);
  const [hover, setHover] = useState<number | null>(null);

  const labels = (
    <div className={timelineCss.labels} aria-hidden="true">
      <span>{t("column.input")}</span>
      <span>{t("column.model")}</span>
      <span>{t("column.tools")}</span>
    </div>
  );
  if (!timeline) {
    return (
      <section className={timelineCss.root} aria-label={t("timeline.aria")}>
        <div className={timelineCss.plot}>
          {labels}
          <div className={timelineCss.track}>
            <span className={timelineCss.empty}>{t("timeline.noTimingData")}</span>
          </div>
        </div>
      </section>
    );
  }
  const full = Math.max(1, timeline.end - timeline.start);
  const fractionAt = (clientX: number) => {
    const box = trackRef.current!.getBoundingClientRect();
    return Math.min(1, Math.max(0, (clientX - box.left) / box.width));
  };
  const toTime = (f: number) => timeline.start + f * full;
  const visibleRange = draft ?? (range ? { start: (range.start - timeline.start) / full, end: (range.end - timeline.start) / full } : null);

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const f = fractionAt(e.clientX);
    drag.current = { x: e.clientX, fraction: f, moved: false };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const f = fractionAt(e.clientX);
    setHover(f);
    const d = drag.current;
    if (!d) return;
    if (Math.abs(e.clientX - d.x) >= 3) d.moved = true;
    if (d.moved) setDraft({ start: Math.min(d.fraction, f), end: Math.max(d.fraction, f) });
  };
  const onPointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    drag.current = null;
    if (!d) return;
    if (d.moved && draft) {
      onRangeChange({ start: toTime(draft.start), end: toTime(draft.end) });
    } else {
      // 点击：选中最近的色条
      const target = (e.target as HTMLElement).closest<HTMLElement>("[data-timeline-record-index]");
      if (target) onSelect(Number(target.dataset.timelineRecordIndex));
    }
    setDraft(null);
  };

  return (
    <section className={timelineCss.root} aria-label={t("timeline.aria")}>
      <div className={timelineCss.plot}>
        {labels}
        <div
          ref={trackRef}
          className={timelineCss.track}
          aria-label={t("timeline.overviewAria")}
          tabIndex={0}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={() => {
            drag.current = null;
            setDraft(null);
          }}
          onPointerLeave={() => !drag.current && setHover(null)}
          onDoubleClick={(e) => {
            e.preventDefault();
            onRangeChange(null);
          }}
        >
          {hover !== null && !draft && (
            <div className={timelineCss.hoverLine} aria-hidden="true" style={{ "--trajectory-hover-left": `${hover * 100}%` } as CSSProperties} />
          )}
          {visibleRange && (
            <>
              <div
                className={timelineCss.selection}
                data-dragging={draft ? "true" : undefined}
                aria-hidden="true"
                style={{ "--trajectory-selection-left": `${visibleRange.start * 100}%`, "--trajectory-selection-width": `${(visibleRange.end - visibleRange.start) * 100}%` } as CSSProperties}
              />
              <div
                className={timelineCss.selectionEdges}
                data-dragging={draft ? "true" : undefined}
                aria-hidden="true"
                style={{ "--trajectory-selection-left": `${visibleRange.start * 100}%`, "--trajectory-selection-width": `${(visibleRange.end - visibleRange.start) * 100}%` } as CSSProperties}
              />
            </>
          )}
          <div className={timelineCss.turnBoundaries} aria-hidden="true" style={{ "--trajectory-domain-left": "0%", "--trajectory-domain-width": "100%" } as CSSProperties}>
            {timeline.turnBoundaries
              .filter((b) => b.time > timeline.start)
              .map((b) => (
                <span key={b.turn} className={timelineCss.turnBoundary} data-turn={b.turn} style={{ "--trajectory-turn-left": `${((b.time - timeline.start) / full) * 100}%` } as CSSProperties} />
              ))}
          </div>
          <div className={timelineCss.lanes} data-timeline-domain style={{ "--trajectory-domain-left": "0%", "--trajectory-domain-width": "100%" } as CSSProperties}>
            {timeline.spans.map((span) => {
              const left = (span.start - timeline.start) / full;
              const widthPercent = ((span.end - span.start) / full) * 100;
              const tip = [
                t(KIND_LABEL_KEY[span.kind]),
                span.label,
                span.durationMs !== null ? t("timeline.total", { duration: formatDurationMs(span.durationMs, t) }) : "",
                span.startedAt !== null ? t("timeline.started", { time: formatStartedAt(span.startedAt, t) }) : "",
              ]
                .filter(Boolean)
                .join("\n");
              return (
                <span
                  key={span.index}
                  className={timelineCss.span}
                  title={tip}
                  data-timeline-span={span.kind}
                  data-timeline-record-index={span.index}
                  data-error={span.isError || undefined}
                  data-current={span.index === selectedIndex || undefined}
                  data-search-match={matches === null ? undefined : matches.has(span.index) ? "true" : "false"}
                  data-selected={range === null ? undefined : span.start <= range.end && span.end >= range.start ? "true" : "false"}
                  style={
                    {
                      "--trajectory-span-left": `${left * 100}%`,
                      "--trajectory-span-width": `${widthPercent}%`,
                      "--trajectory-span-gap": `min(${widthPercent * 0.08}%, 1px)`,
                      "--trajectory-span-lane": span.lane,
                    } as CSSProperties
                  }
                />
              );
            })}
          </div>
        </div>
      </div>
    </section>
  );
}

// ── 事件记录表 + 事件详情 ─────────────────────────────────────────────────────

type Selection = { type: "record"; index: number } | { type: "request"; number: number } | null;

function Ledger({
  t,
  session,
  model,
  rows,
  focus,
  matches,
  selected,
  onSelectRecord,
  onSelectRequest,
  onClear,
  onToggleTurn,
  onToggleAssistant,
}: {
  t: TrajectoryT;
  session: SessionMeta;
  model: TrajectoryModel;
  rows: Row[];
  focus: Set<number> | null;
  matches: Set<number> | null;
  selected: Selection;
  onSelectRecord: (index: number) => void;
  onSelectRequest: (number: number) => void;
  onClear: () => void;
  onToggleTurn: (turn: number) => void;
  onToggleAssistant: (index: number) => void;
}) {
  const paneRef = useRef<HTMLDivElement>(null);
  const [detailsWidth, setDetailsWidth] = useState<number | null>(null);
  const resize = useRef<{ x: number; width: number } | null>(null);
  const selectedIndex = selected?.type === "record" ? selected.index : undefined;
  const selectedRequest = selected?.type === "request" ? model.requests[selected.number - 1] : undefined;
  const selectedCell = selectedIndex !== undefined ? model.cells[selectedIndex] : undefined;
  const activeTurn = selectedCell?.turn ?? (selectedRequest ? selectedRequest.turn : undefined);

  // 选中后把这一行滚进视野
  useEffect(() => {
    if (selectedIndex === undefined) return;
    paneRef.current?.querySelector(`[data-record-index="${selectedIndex}"]`)?.scrollIntoView({ block: "nearest" });
  }, [selectedIndex]);

  return (
    <div className={table.split}>
      <div
        ref={paneRef}
        className={table.tablePane}
        data-trajectory-scroll=""
        onClick={(e) => {
          if (e.target === e.currentTarget) onClear();
        }}
      >
        <table className={table.table} data-scroll-ready="true" aria-rowcount={rows.length}>
          <colgroup>
            <col className={table.eventColumn} />
            <col className={table.contentColumn} />
          </colgroup>
          <tbody>
            {rows.map((row, position) => {
              const { cell } = row;
              const summary = row.collapsedSummary !== undefined;
              const request = !summary && cell.kind === "message" ? cell.request : undefined;
              const requestInfo = request !== undefined ? model.requests[request - 1] : undefined;
              const requestLabel = request !== undefined ? t("request.label", { request }) : undefined;
              const requestSelected = requestInfo !== undefined && selectedRequest?.number === requestInfo.number;
              const isSelected = !summary && selectedIndex === cell.index;
              const toolCallOnly = cell.kind === "message" && !cell.outputDetail && (cell.toolCalls?.length ?? 0) > 0;
              const [name, args] = cell.kind === "tool" || cell.kind === "subtool" ? splitToolText(cell.text) : [undefined, undefined];
              return (
                <tr
                  key={`${cell.index}${summary ? `:${row.collapsedSummaryKind}` : ""}`}
                  tabIndex={0}
                  aria-rowindex={position + 1}
                  aria-selected={isSelected}
                  data-kind={cell.kind}
                  data-record-index={summary ? undefined : cell.index}
                  data-group-start={row.groupStart || undefined}
                  data-turn-start={row.turnStart || undefined}
                  data-turn-end={row.turnEnd || undefined}
                  data-error={cell.isError || undefined}
                  data-running={stateOf(cell) === "running" || undefined}
                  data-collapsed-summary={row.collapsedSummaryKind}
                  data-selected={isSelected || undefined}
                  data-timeline-focus={summary || focus === null ? undefined : focus.has(cell.index) ? "inside" : "outside"}
                  onClick={() => {
                    if (summary) {
                      if (row.collapsedSummaryKind === "turn") onToggleTurn(cell.turn);
                      else onToggleAssistant(cell.index);
                    } else onSelectRecord(cell.index);
                  }}
                  onDoubleClick={(e) => {
                    if (summary) return;
                    if (cell.kind === "message" && (cell.toolCalls?.length ?? 0) > 0) {
                      e.preventDefault();
                      onToggleAssistant(cell.index);
                    } else if (row.turnStart) {
                      e.preventDefault();
                      onToggleTurn(cell.turn);
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key !== "Enter" && e.key !== " ") return;
                    e.preventDefault();
                    if (summary) {
                      if (row.collapsedSummaryKind === "turn") onToggleTurn(cell.turn);
                      else onToggleAssistant(cell.index);
                    } else onSelectRecord(cell.index);
                  }}
                >
                  <td className={table.event}>
                    {requestInfo !== undefined && (
                      <button
                        type="button"
                        className={requestSelected ? `${table.requestBoundaryControl} ${table.requestBoundaryControlActive}` : table.requestBoundaryControl}
                        aria-label={requestLabel}
                        aria-pressed={requestSelected}
                        data-label={requestLabel}
                        data-request-run-index={0}
                        data-request-status={requestInfo.status === "error" ? "error" : undefined}
                        style={{ "--request-boundary-offset": "0px" } as CSSProperties}
                        onClick={(e) => {
                          e.stopPropagation();
                          onSelectRequest(requestInfo.number);
                        }}
                        onDoubleClick={(e) => e.stopPropagation()}
                      />
                    )}
                    {activeTurn === cell.turn && <span className={table.turnRail} aria-hidden="true" />}
                    {isSelected && <span className={table.selectionRail} aria-hidden="true" />}
                    {!summary && row.turnStart && (
                      <span className={activeTurn === cell.turn ? `${table.turnLabel} ${table.turnLabelActive}` : table.turnLabel} aria-label={turnLabel(cell.turn, t)}>
                        <span className={table.turnLabelFull} aria-hidden="true">{turnLabel(cell.turn, t)}</span>
                        <span className={table.turnLabelCompact} aria-hidden="true">#{cell.turn}</span>
                      </span>
                    )}
                    <div className={table.eventInner}>
                      {!summary && (
                        <span className={table.kindSlot}>
                          <span className={`${table.kindTag} ${KIND_CLASS[cell.kind]}`} data-role-kind={cell.kind}>
                            <span className={table.kindTagIcon} aria-hidden="true" title={t(KIND_LABEL_KEY[cell.kind])}>
                              {KIND_ICON[cell.kind]}
                            </span>
                            <span className={table.kindTagLabel}>{t(KIND_LABEL_KEY[cell.kind])}</span>
                          </span>
                        </span>
                      )}
                    </div>
                  </td>
                  <td className={table.content}>
                    {summary ? (
                      <span className={table.collapsedTurnContent} title={row.collapsedSummary}>
                        <span className={table.collapsedTurnEllipsis}>…</span>
                        <span className={table.collapsedTurnText}>{row.collapsedSummary}</span>
                      </span>
                    ) : (
                      <span
                        className={cell.resultText === undefined ? table.contentText : table.resultPreview}
                        title={cell.resultText === undefined ? cell.text : `${cell.text} → ${cell.resultText}`}
                      >
                        <span className={cell.resultText === undefined ? undefined : table.resultRequest}>
                          {toolCallOnly ? (
                            <span className={table.toolCallOnly}>{t("record.toolCallOnly")}</span>
                          ) : name !== undefined ? (
                            <>
                              <span className={table.toolCallNameTypeface}>{name || "—"}</span>
                              {args !== undefined && <span className={table.toolCallPayload}>{args}</span>}
                            </>
                          ) : (
                            cell.text || (cell.thinkingRedacted ? t("record.thinking") : "—")
                          )}
                        </span>
                        {cell.resultText !== undefined && (
                          <span className={cell.isError ? `${table.inlineResult} ${table.error}` : table.inlineResult}>
                            <span className={table.arrow}>→</span>
                            <span className={cell.resultText ? table.inlineResultText : `${table.inlineResultText} ${table.noOutputText}`}>
                              {cell.resultText || t("record.noOutput")}
                            </span>
                          </span>
                        )}
                      </span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {matches !== null && rows.length === 0 && <p className={table.noPayload}>{t("record.noContent")}</p>}
      </div>

      {(selectedCell || selectedRequest) && (
        <div className={table.details} style={detailsWidth === null ? undefined : { width: detailsWidth }}>
          <div
            className={table.detailsResizeHandle}
            role="separator"
            aria-orientation="vertical"
            aria-label={t("details.resize")}
            title={t("details.resizeTitle")}
            tabIndex={0}
            onDoubleClick={() => setDetailsWidth(null)}
            onPointerDown={(e) => {
              const details = e.currentTarget.parentElement!;
              resize.current = { x: e.clientX, width: details.getBoundingClientRect().width };
              e.currentTarget.setPointerCapture(e.pointerId);
            }}
            onPointerMove={(e) => {
              if (!resize.current) return;
              const split = e.currentTarget.parentElement!.parentElement!.getBoundingClientRect().width;
              const next = resize.current.width + (resize.current.x - e.clientX);
              setDetailsWidth(Math.min(Math.max(320, next), split - 280));
            }}
            onPointerUp={() => (resize.current = null)}
          />
          {selectedRequest ? (
            <RequestDetails t={t} model={model} request={selectedRequest} onClose={onClear} onOpenRecord={onSelectRecord} />
          ) : (
            <RecordDetails t={t} session={session} model={model} cell={selectedCell!} onClose={onClear} onOpenRecord={onSelectRecord} onOpenRequest={onSelectRequest} />
          )}
        </div>
      )}
    </div>
  );
}

const splitToolText = (text: string): [string, string | undefined] => {
  const at = text.indexOf(" · ");
  return at === -1 ? [text, undefined] : [text.slice(0, at), text.slice(at + 3)];
};

function DetailsHeader({ t, children, onClose }: { t: TrajectoryT; children: ReactNode; onClose: () => void }) {
  return (
    <div className={table.detailsHeader}>
      <div className={table.detailsTitle}>{children}</div>
      <button type="button" className={table.close} aria-label={t("details.close")} onClick={onClose}>
        <span aria-hidden="true">×</span>
      </button>
    </div>
  );
}

function Tabs<T extends string>({ t, tabs, active, onChange }: { t: TrajectoryT; tabs: { id: T; labelKey: TrajectoryKey }[]; active: T; onChange: (id: T) => void }) {
  return (
    <div className={table.detailTabs} role="tablist" aria-label={t("details.event")}>
      {tabs.map((tab) => (
        <button
          key={tab.id}
          type="button"
          role="tab"
          aria-selected={active === tab.id}
          className={active === tab.id ? `${table.detailTab} ${table.detailTabActive}` : table.detailTab}
          onClick={() => onChange(tab.id)}
        >
          {t(tab.labelKey)}
        </button>
      ))}
    </div>
  );
}

function OverviewSection({ label, onOpen, children }: { label: string; onOpen: () => void; children: ReactNode }) {
  return (
    <section className={table.overviewSection}>
      <h3 className={table.overviewHeading}>
        <button type="button" className={table.overviewTitle} onClick={onOpen}>
          <span>{label}</span>
          <ChevronRight className={table.overviewTitleIcon} size={12} />
        </button>
      </h3>
      <div className={`${table.overviewPreview} ${table.summaryScrollRegion}`} data-summary-scroll-region="">
        {children}
      </div>
    </section>
  );
}

function NavLink({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button type="button" className={table.overviewHierarchyNavLink} onClick={onClick}>
      <span>{label}</span>
      <ChevronRight className={table.overviewHierarchyJumpIconTight} size={11} />
    </button>
  );
}

/** 文本内容：有完整内容引用时按需加载全文 */
function useFullText(session: SessionMeta, text: string | undefined, ref: ContentRef | undefined) {
  const [want, setWant] = useState(false);
  const full = useBlockContent(session.providerId, session.sourcePath, ref, { enabled: want });
  useEffect(() => setWant(false), [ref, text]);
  return { text: want && full.text ? full.text : (text ?? ""), canLoad: Boolean(ref) && !want, load: () => setWant(true), loading: want && full.isLoading };
}

function Payload({ session, text, fullRef, json, empty }: { session: SessionMeta; text?: string; fullRef?: ContentRef; json?: boolean; empty: string }) {
  const { i18n } = useTranslation();
  const content = useFullText(session, text, fullRef);
  let body = content.text;
  if (json) {
    try {
      body = JSON.stringify(JSON.parse(body), null, 2);
    } catch {
      /* 被截断时原样显示 */
    }
  }
  if (!body.trim()) return <p className={table.noPayload}>{empty}</p>;
  return (
    <>
      <pre className={json ? `${table.payload} ${table.jsonPayload}` : table.payload}>{body}</pre>
      {content.canLoad && <NavLink label={i18n.language.startsWith("zh") ? "加载全文" : "Load full text"} onClick={content.load} />}
    </>
  );
}

function Markdown({ session, text, fullRef, rendered, empty }: { session: SessionMeta; text?: string; fullRef?: ContentRef; rendered: boolean; empty: string }) {
  const { i18n } = useTranslation();
  const content = useFullText(session, text, fullRef);
  if (!content.text.trim()) return <p className={table.noPayload}>{empty}</p>;
  return (
    <>
      {rendered ? (
        <div className={table.markdownPayload}>
          <SessionMarkdown content={content.text} projectDir={session.projectDir ?? undefined} />
        </div>
      ) : (
        <pre className={table.payload}>{content.text}</pre>
      )}
      {content.canLoad && <NavLink label={i18n.language.startsWith("zh") ? "加载全文" : "Load full text"} onClick={content.load} />}
    </>
  );
}

function AssistantContent({ t, session, cell, rendered, onOpenRecord }: { t: TrajectoryT; session: SessionMeta; cell: Cell; rendered: boolean; onOpenRecord: (index: number) => void }) {
  const [thinkingOpen, setThinkingOpen] = useState(false);
  if (!rendered) {
    const source = [cell.thinkingDetail, cell.outputDetail].filter(Boolean).join("\n\n");
    return source ? <pre className={table.payload}>{source}</pre> : <p className={table.noPayload}>{cell.toolCalls?.length ? t("record.toolCallOnly") : t("record.noContent")}</p>;
  }
  return (
    <div className={`${table.assistantContent} ${table.assistantContentRendered}`}>
      {(cell.thinkingDetail || cell.thinkingRedacted) && (
        <div className={table.thinkingQuote}>
          <button type="button" className={table.thinkingToggle} aria-expanded={thinkingOpen} onClick={() => setThinkingOpen((v) => !v)}>
            {t("record.thinking")}
            <ChevronRight className={table.thinkingChevron} size={12} />
          </button>
          {thinkingOpen && (cell.thinkingDetail ? <Markdown session={session} text={cell.thinkingDetail} fullRef={cell.thinkingFull} rendered empty="" /> : <p className={table.noPayload}>—</p>)}
        </div>
      )}
      {cell.outputDetail && (
        <div className={table.assistantOutput}>
          <Markdown session={session} text={cell.outputDetail} fullRef={cell.outputFull} rendered empty="" />
        </div>
      )}
      {!!cell.toolCalls?.length && (
        <div className={table.assistantToolCalls}>
          {cell.toolCalls.map((call) => (
            <button key={call.index} type="button" className={table.assistantToolCallButton} onClick={() => onOpenRecord(call.index)}>
              <span className={table.assistantToolCallIcon} aria-hidden="true">
                <ToolWrenchIcon />
              </span>
              <span className={table.assistantToolCallText}>
                <span className={table.assistantToolCallName}>{call.name}</span>
                {call.args && <span className={table.assistantToolCallArgs}>{call.args}</span>}
              </span>
            </button>
          ))}
        </div>
      )}
      {!cell.outputDetail && !cell.thinkingDetail && !cell.toolCalls?.length && <p className={table.noPayload}>{t("record.noContent")}</p>}
    </div>
  );
}

function UsageRows({ t, usage }: { t: TrajectoryT; usage?: MessageMeta }) {
  if (!usage || (usage.inputTokens === undefined && usage.outputTokens === undefined)) return <p className={table.noPayload}>{t("usage.notReported")}</p>;
  const totalInput = (usage.inputTokens ?? 0) + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0);
  const content = usage.outputTokens !== undefined && usage.reasoningTokens !== undefined ? usage.outputTokens - usage.reasoningTokens : undefined;
  return (
    <dl className={table.overview}>
      <div><dt>{t("usage.input")}</dt><dd>{tokens(totalInput, t)}</dd></div>
      {usage.cacheReadTokens !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.cached")}</dt><dd>{tokens(usage.cacheReadTokens, t)}</dd></div>}
      {usage.cacheWriteTokens !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.cacheCreated")}</dt><dd>{tokens(usage.cacheWriteTokens, t)}</dd></div>}
      {usage.inputTokens !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.other")}</dt><dd>{tokens(usage.inputTokens, t)}</dd></div>}
      {usage.outputTokens !== undefined && <div><dt>{t("usage.output")}</dt><dd>{tokens(usage.outputTokens, t)}</dd></div>}
      {usage.reasoningTokens !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.reasoning")}</dt><dd>{tokens(usage.reasoningTokens, t)}</dd></div>}
      {content !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.content")}</dt><dd>{tokens(content, t)}</dd></div>}
    </dl>
  );
}

/** 点在已选中的文字上时保留选区，不切换（同 dsh `clickSelectsText`） */
function clickSelectsText(target: Node): boolean {
  const selection = window.getSelection();
  return selection !== null && !selection.isCollapsed && selection.rangeCount > 0 && selection.getRangeAt(0).intersectsNode(target);
}

/** 开始时间：点击在本地时间与 Unix 时间戳之间切换（同 dsh `StartedAtValue`） */
function StartedAtValue({ timestamp, t }: { timestamp: number | null; t: TrajectoryT }) {
  const [showUnix, setShowUnix] = useState(false);
  if (timestamp === null || !Number.isFinite(timestamp)) return <dd>{t("timing.notAvailable")}</dd>;
  return (
    <dd>
      <button
        type="button"
        className={table.timestampToggle}
        title={showUnix ? t("timing.showLocalTime") : t("timing.showUnixTimestamp")}
        onClick={(event) => {
          if (clickSelectsText(event.currentTarget)) return;
          setShowUnix((current) => !current);
        }}
      >
        {showUnix ? (timestamp / 1_000).toFixed(3) : formatStartedAt(timestamp, t)}
      </button>
    </dd>
  );
}

function Timing({ t, startedAt, seconds, preview }: { t: TrajectoryT; startedAt: number | null; seconds: number | null; preview?: boolean }) {
  return (
    <dl className={table.overview}>
      <div><dt>{t("timing.started")}</dt><StartedAtValue timestamp={startedAt} t={t} /></div>
      <div><dt>{t("timing.duration")}</dt><dd>{formatElapsed(seconds, t)}</dd></div>
      {!preview && <div><dt>{t("timing.source")}</dt><dd>{seconds === null ? t("timing.notAvailable") : t("timing.sessionTimestamps")}</dd></div>}
    </dl>
  );
}

type RecordTab = "overview" | "rendered" | "raw" | "input" | "output" | "schema" | "timing";

function RecordDetails({
  t,
  session,
  model,
  cell,
  onClose,
  onOpenRecord,
  onOpenRequest,
}: {
  t: TrajectoryT;
  session: SessionMeta;
  model: TrajectoryModel;
  cell: Cell;
  onClose: () => void;
  onOpenRecord: (index: number) => void;
  onOpenRequest: (number: number) => void;
}) {
  const isTool = cell.kind === "tool" || cell.kind === "subtool";
  const tabs: { id: RecordTab; labelKey: TrajectoryKey }[] =
    cell.kind === "compacted"
      ? [{ id: "overview", labelKey: "tab.summary" }, { id: "raw", labelKey: "tab.rawOutput" }]
      : isTool
        ? [
            { id: "overview", labelKey: "tab.summary" },
            ...(cell.inputDetail ? [{ id: "input" as const, labelKey: "tab.payload" as const }] : []),
            ...(cell.outputDetail !== undefined ? [{ id: "output" as const, labelKey: "tab.result" as const }] : []),
            { id: "schema", labelKey: "tab.schema" },
            { id: "timing", labelKey: "tab.timing" },
          ]
        : [{ id: "overview", labelKey: "tab.summary" }, { id: "rendered", labelKey: "tab.preview" }, { id: "raw", labelKey: "tab.raw" }];
  const [tab, setTab] = useState<RecordTab>("overview");
  useEffect(() => setTab("overview"), [cell.index]);
  const { i18n } = useTranslation();
  const exitLabel = i18n.language.startsWith("zh") ? "退出码" : "Exit code";
  const state = stateOf(cell);
  const request = cell.kind === "message" ? cell.request : undefined;
  const parent = cell.parentMessage !== undefined ? model.cells[cell.parentMessage] : undefined;
  const body =
    tab === "overview" ? (
      <>
        <dl className={`${table.overview} ${table.summaryScrollRegion}`} data-summary-scroll-region="">
          {(request !== undefined || parent) && (
            <div>
              <dt>{request !== undefined ? t("details.source") : t("details.hierarchy")}</dt>
              <dd className={table.overviewParentLinks}>
                {request !== undefined && <NavLink label={t("request.label", { request })} onClick={() => onOpenRequest(request)} />}
                {parent && <NavLink label={t("details.assistantMessage")} onClick={() => onOpenRecord(parent.index)} />}
              </dd>
            </div>
          )}
          <div>
            <dt>{t("details.status")}</dt>
            <dd className={state === "error" ? table.error : undefined}>{statusLabel(state, t)}</dd>
          </div>
          {cell.kind === "message" && (
            <>
              <div><dt>{t("usage.tokens")}</dt><dd>{cell.usage?.outputTokens === undefined ? "—" : tokens(cell.usage.outputTokens, t)}</dd></div>
              {cell.usage?.reasoningTokens !== undefined && <div className={table.requestTokenDetail}><dt>{t("usage.reasoning")}</dt><dd>{tokens(cell.usage.reasoningTokens, t)}</dd></div>}
            </>
          )}
          {isTool && cell.exitCode !== undefined && (
            <div><dt>{exitLabel}</dt><dd className={state === "error" ? table.error : undefined}>{cell.exitCode}</dd></div>
          )}
          {(cell.kind === "user" || cell.kind === "context") && (
            <div><dt>{t("timing.duration")}</dt><dd>{formatElapsed(cell.timeSeconds, t)}</dd></div>
          )}
        </dl>
        <div className={table.overviewSections}>
          {isTool ? (
            <>
              {cell.inputDetail && (
                <OverviewSection label={t("tab.payload")} onOpen={() => setTab("input")}>
                  <Payload session={session} text={cell.inputDetail} fullRef={cell.inputFull} json empty={t("record.noPayload")} />
                </OverviewSection>
              )}
              {cell.outputDetail !== undefined && (
                <OverviewSection label={t("tab.result")} onOpen={() => setTab("output")}>
                  <Payload session={session} text={cell.outputDetail} fullRef={cell.outputFull} empty={t("record.noOutput")} />
                </OverviewSection>
              )}
              <OverviewSection label={t("tab.schema")} onOpen={() => setTab("schema")}>
                <p className={table.noPayload}>{t("record.schemaUnavailable")}</p>
              </OverviewSection>
              <OverviewSection label={t("tab.timing")} onOpen={() => setTab("timing")}>
                <Timing t={t} startedAt={cell.startedAt} seconds={cell.timeSeconds} preview />
              </OverviewSection>
            </>
          ) : cell.kind === "compacted" ? (
            <div className={`${table.compactedSummary} ${table.summaryScrollRegion}`}>
              <Markdown session={session} text={cell.outputDetail} fullRef={cell.outputFull} rendered empty={t("record.noContent")} />
            </div>
          ) : (
            <>
              <OverviewSection label={t("tab.preview")} onOpen={() => setTab("rendered")}>
                {cell.kind === "message" ? (
                  <AssistantContent t={t} session={session} cell={cell} rendered onOpenRecord={onOpenRecord} />
                ) : (
                  <Markdown session={session} text={cell.inputDetail} fullRef={cell.inputFull} rendered empty={t("record.noContent")} />
                )}
              </OverviewSection>
              {cell.kind === "message" && request !== undefined && (
                <OverviewSection label={t("timing.request")} onOpen={() => onOpenRequest(request)}>
                  <Timing t={t} startedAt={cell.startedAt} seconds={cell.timeSeconds} preview />
                </OverviewSection>
              )}
            </>
          )}
        </div>
      </>
    ) : tab === "rendered" || tab === "raw" ? (
      cell.kind === "message" ? (
        <AssistantContent t={t} session={session} cell={cell} rendered={tab === "rendered"} onOpenRecord={onOpenRecord} />
      ) : (
        <Markdown
          session={session}
          text={cell.kind === "compacted" ? cell.outputDetail : cell.inputDetail}
          fullRef={cell.kind === "compacted" ? cell.outputFull : cell.inputFull}
          rendered={tab === "rendered"}
          empty={t("record.noContent")}
        />
      )
    ) : tab === "input" ? (
      <Payload session={session} text={cell.inputDetail} fullRef={cell.inputFull} json empty={t("record.noPayload")} />
    ) : tab === "output" ? (
      <Payload session={session} text={cell.outputDetail} fullRef={cell.outputFull} empty={t("record.noOutput")} />
    ) : tab === "schema" ? (
      <p className={table.noPayload}>{t("record.schemaUnavailable")}</p>
    ) : (
      <Timing t={t} startedAt={cell.startedAt} seconds={cell.timeSeconds} />
    );

  return (
    <>
      <DetailsHeader t={t} onClose={onClose}>
        <span className={`${table.kindTag} ${KIND_CLASS[cell.kind]}`}>{t(KIND_LABEL_KEY[cell.kind])}</span>
        <span className={table.detailsLocation}>
          {cell.kind === "compacted" ? turnLabel(cell.turn, t) : `${turnLabel(cell.turn, t)} · ${stepLabel(cell.step, t)}`}
        </span>
      </DetailsHeader>
      <Tabs t={t} tabs={tabs} active={tab} onChange={setTab} />
      <div className={tab === "overview" ? `${table.detailBody} ${table.detailBodySummary}` : table.detailBody} role="tabpanel">
        {body}
      </div>
    </>
  );
}

type RequestTab = "overview" | "usage" | "timing";

function RequestDetails({
  t,
  model,
  request,
  onClose,
  onOpenRecord,
}: {
  t: TrajectoryT;
  model: TrajectoryModel;
  request: TrajectoryModel["requests"][number];
  onClose: () => void;
  onOpenRecord: (index: number) => void;
}) {
  const [tab, setTab] = useState<RequestTab>("overview");
  useEffect(() => setTab("overview"), [request.number]);
  const seconds = request.startedAt !== null && request.completedAt !== null ? Math.max(0, (request.completedAt - request.startedAt) / 1000) : null;
  // 会话累计用量：到这一次请求为止
  const cumulative = model.requests.slice(0, request.number).reduce<MessageMeta>(
    (acc, r) => ({
      inputTokens: (acc.inputTokens ?? 0) + (r.usage?.inputTokens ?? 0),
      outputTokens: (acc.outputTokens ?? 0) + (r.usage?.outputTokens ?? 0),
      cacheReadTokens: (acc.cacheReadTokens ?? 0) + (r.usage?.cacheReadTokens ?? 0),
      cacheWriteTokens: (acc.cacheWriteTokens ?? 0) + (r.usage?.cacheWriteTokens ?? 0),
    }),
    {},
  );
  return (
    <>
      <DetailsHeader t={t} onClose={onClose}>
        <span className={table.requestDetailsDot} aria-hidden="true" />
        <span className={table.requestDetailsName}>{t("request.label", { request: request.number })}</span>
        <span className={table.detailsLocation}>{turnLabel(request.turn, t)}</span>
      </DetailsHeader>
      <Tabs<RequestTab>
        t={t}
        tabs={[
          { id: "overview", labelKey: "tab.summary" },
          { id: "usage", labelKey: "tab.usage" },
          { id: "timing", labelKey: "tab.timing" },
        ]}
        active={tab}
        onChange={setTab}
      />
      <div className={tab === "overview" ? `${table.detailBody} ${table.detailBodySummary}` : table.detailBody} role="tabpanel">
        {tab === "overview" ? (
          <>
            <dl className={`${table.overview} ${table.summaryScrollRegion}`} data-summary-scroll-region="">
              <div>
                <dt>{t("details.status")}</dt>
                <dd className={request.status === "error" ? table.error : undefined}>{statusLabel(request.status, t)}</dd>
              </div>
              {request.model && (
                <div>
                  <dt>{t("details.model")}</dt>
                  <dd>{request.model}</dd>
                </div>
              )}
              <div>
                <dt>{t("details.toolCalls")}</dt>
                <dd>{request.toolCalls}</dd>
              </div>
              <div>
                <dt>{t("details.result")}</dt>
                <dd className={table.overviewParentLinks}>
                  <NavLink label={t("details.assistantMessage")} onClick={() => onOpenRecord(request.messageIndex)} />
                </dd>
              </div>
            </dl>
            <div className={table.overviewSections}>
              <OverviewSection label={t("tab.usage")} onOpen={() => setTab("usage")}>
                <UsageRows t={t} usage={request.usage} />
              </OverviewSection>
              <OverviewSection label={t("tab.timing")} onOpen={() => setTab("timing")}>
                <Timing t={t} startedAt={request.startedAt} seconds={seconds} preview />
              </OverviewSection>
            </div>
          </>
        ) : tab === "usage" ? (
          <div className={table.usagePanel}>
            <section className={table.usageGroup}>
              <h3 className={table.usageHeading}>{t("usage.thisRequest")}</h3>
              <UsageRows t={t} usage={request.usage} />
            </section>
            <section className={table.usageGroup}>
              <h3 className={table.usageHeading}>{t("usage.sessionCumulative")}</h3>
              <UsageRows t={t} usage={cumulative} />
            </section>
          </div>
        ) : (
          <Timing t={t} startedAt={request.startedAt} seconds={seconds} />
        )}
      </div>
    </>
  );
}

// 系统记录在智忆的数据里没有（会话记录不含系统提示词），保留图标定义以便将来接入
export const SYSTEM_ICON = <Settings size={13} strokeWidth={1.6} />;
