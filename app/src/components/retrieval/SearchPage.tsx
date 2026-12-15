// 检索测试和调用记录（设置 → 索引 → 检索测试、设置 → 连接器中心 → 调用记录）
//   检索测试 —— 范围切换「记忆 / 历史会话」+ 查询框 + 筛选（Agent、时间）+ 结果列表（被取代、注入提示、打分原因）+ 详情；
//               历史会话只走关键字
//   调用记录 —— Agent 通过 MCP 的调用（含「对话」助手，客户端名 mnemo-chat），按链路列出；点开是时间线（检索 → 查看 → 记忆标注）
// 界面里的检索不写调用记录。
import { ArrowLeft, ArrowRight, BookOpen, CalendarDays, Eye, FileText, Loader2, MessagesSquare, PenLine, RefreshCw, Search, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { MemoryDetail } from "@/components/memories/MemoryPage";
import { memoriesApi, type MemoryHit, type NoteHit } from "@/lib/api/memories";
import type { ChatTarget } from "@/lib/api/chat";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { formatRelativeTime, shortenHomePath } from "@/components/sessions/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { retrievalApi, type SearchHit, type SearchRequest, type TraceCall, type TraceSummary, type TargetPreview } from "@/lib/api/retrieval";
import { retrievalKeys, useInspect, useRetrievalStatus, useSearch, useTrace, useTraces } from "@/lib/query/retrieval";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { SESSION_APP_IDS } from "@/components/sessions/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { AgentName, FollowUpTag, formatDateTime, OutcomeBadge, pct } from "./shared";

/** 从别处带过来的查询；nonce 变了就重新搜一次 */
export interface SearchIntent {
  query: string;
  nonce: number;
}

export interface RetrievalViewProps {
  intent?: SearchIntent;
  /** 会话还在本机时才能打开 */
  hasSession: (sessionKey: string) => boolean;
  /** `agent:sessionId` → 会话键（调用方会话用） */
  sessionKeyOf: (identity: string) => string | undefined;
  onOpenSession: (sessionKey: string, messageIndex?: number, query?: string) => void;
  /** 跳到应用里的其他页面（笔记日历、Wiki） */
  onNavigate?: (target: ChatTarget) => void;
}
type Props = RetrievalViewProps;

const DAY = 86_400_000;
type TimeRange = "all" | "d7" | "d30" | "d90";
const RANGE_DAYS: Record<TimeRange, number | null> = { all: null, d7: 7, d30: 30, d90: 90 };

// ─── 检索 ──────────────────────────────────────────────────────────────────

type Scope = "memory" | "history";

export function SearchView({ intent, hasSession, sessionKeyOf, onOpenSession, onNavigate }: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useRetrievalStatus();
  const [scope, setScopeState] = useState<Scope>(() => (localStorage.getItem("mnemo.searchScope") === "history" ? "history" : "memory"));
  const setScope = (v: Scope) => {
    localStorage.setItem("mnemo.searchScope", v);
    setScopeState(v);
  };
  const [memSelected, setMemSelectedState] = useState<string | null>(null);
  const [noteSelected, setNoteSelected] = useState<string | null>(null);
  const setMemSelected = (id: string | null) => {
    setMemSelectedState(id);
    if (id) setNoteSelected(null);
  };
  const pickNote = (ref: string) => {
    setNoteSelected(ref);
    setMemSelectedState(null);
  };
  const [input, setInput] = useState(intent?.query ?? "");
  const [agent, setAgent] = useState("all");
  const [range, setRange] = useState<TimeRange>("all");
  const [submitted, setSubmitted] = useState(intent?.query.trim() ?? "");
  const [selected, setSelected] = useState<string>();
  // 页面已经开着时又从工作台搜了一次
  useEffect(() => {
    if (!intent) return;
    setInput(intent.query);
    setSubmitted(intent.query.trim());
  }, [intent?.nonce]); // eslint-disable-line react-hooks/exhaustive-deps

  const req = useMemo<SearchRequest | null>(() => {
    if (!submitted.trim() || scope !== "history") return null;
    const days = RANGE_DAYS[range];
    return {
      query: submitted,
      agent: agent === "all" ? null : agent,
      timeFrom: days ? Date.now() - days * DAY : null,
      topK: 20,
    };
    // 时间范围按提交那一刻算，换筛选时重算
  }, [submitted, agent, range, scope]);
  const memResult = useQuery({
    queryKey: ["memory", "search", submitted, agent, range],
    enabled: scope === "memory" && !!submitted.trim(),
    queryFn: () => {
      const days = RANGE_DAYS[range];
      const since = days ? new Date(Date.now() - days * DAY).toISOString().slice(0, 10) : undefined;
      return memoriesApi.search({ query: submitted, agent: agent === "all" ? undefined : agent, since, topK: 20 });
    },
  });
  // 每日笔记 / Wiki 原文段落（和 MCP memory_search 的 notes 区一样）
  const noteResult = useQuery({
    queryKey: ["memory", "search", "notes", submitted, range],
    enabled: scope === "memory" && !!submitted.trim(),
    queryFn: () => {
      const days = RANGE_DAYS[range];
      const since = days ? new Date(Date.now() - days * DAY).toISOString().slice(0, 10) : undefined;
      return memoriesApi.searchNotes({ query: submitted, since, topK: 8 });
    },
  });
  const memHits: MemoryHit[] = memResult.data?.hits ?? [];
  const noteHits: NoteHit[] = noteResult.data ?? [];
  useEffect(() => {
    if (noteSelected && noteHits.some((n) => n.ref === noteSelected)) return;
    if (memHits.length && !memHits.some((h) => h.item.memoryId === memSelected)) setMemSelected(memHits[0].item.memoryId);
    else if (!memHits.length && noteHits.length) pickNote(noteHits[0].ref);
  }, [memResult.data, noteResult.data]); // eslint-disable-line react-hooks/exhaustive-deps
  const result = useSearch(req);
  const hits = result.data?.hits ?? [];
  useEffect(() => {
    if (hits.length && !hits.some((h) => h.targetId === selected)) setSelected(hits[0].targetId);
  }, [hits]); // eslint-disable-line react-hooks/exhaustive-deps
  const hit = hits.find((h) => h.targetId === selected);

  const index = status.data?.index;
  const sync = async () => {
    try {
      await retrievalApi.sync();
      toast.success(t("mnemo.retrieval.syncStarted"));
      void queryClient.invalidateQueries({ queryKey: retrievalKeys.status });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  // 同步结束后刷新结果
  useEffect(() => {
    if (index && !index.running) void queryClient.invalidateQueries({ queryKey: ["retrieval", "search"] });
  }, [index?.running]); // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <form
        className="flex shrink-0 flex-col gap-2.5 border-b border-border px-6 pb-3 pt-4"
        onSubmit={(e) => {
          e.preventDefault();
          setSubmitted(input.trim());
          void queryClient.invalidateQueries({ queryKey: ["retrieval", "search"] });
          void queryClient.invalidateQueries({ queryKey: ["memory", "search"] });
        }}
      >
        <div className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-fg-3" strokeWidth={1.6} />
            <Input
              autoFocus
              value={input}
              onChange={(e) => setInput(e.target.value)}
              placeholder={scope === "memory" ? t("mem.search.placeholder") : t("mnemo.retrieval.placeholder")}
              aria-label={t("mnemo.retrieval.search")}
              className="ps-8"
            />
          </div>
          <Button type="submit" variant="solid" size="regular" disabled={!input.trim()}>
            {result.isFetching && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t("mnemo.retrieval.search")}
          </Button>
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-caption text-fg-2">
          <SegmentedControl<Scope>
            size="sm"
            aria-label={t("mem.search.scope")}
            value={scope}
            onValueChange={setScope}
            items={[
              { value: "memory", label: t("mem.search.memory") },
              { value: "history", label: t("mem.search.history") },
            ]}
          />
          <Select value={agent} onValueChange={setAgent}>
            <SelectTrigger className="h-7 w-[140px] text-caption" aria-label={t("mnemo.retrieval.agentAll")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">{t("mnemo.retrieval.agentAll")}</SelectItem>
              {SESSION_APP_IDS.map((a) => (
                <SelectItem key={a} value={a}>
                  <AgentName agent={a} />
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Select value={range} onValueChange={(v) => setRange(v as TimeRange)}>
            <SelectTrigger className="h-7 w-[120px] text-caption" aria-label={t("mnemo.retrieval.time.all")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(Object.keys(RANGE_DAYS) as TimeRange[]).map((r) => (
                <SelectItem key={r} value={r}>
                  {t(`mnemo.retrieval.time.${r}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <div className="ms-auto flex items-center gap-2 text-fg-3">
            {index?.running ? (
              <span className="flex items-center gap-1.5">
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {t("mnemo.retrieval.syncing", { done: index.done, total: index.total })}
              </span>
            ) : index ? (
              <span>
                {t("mnemo.retrieval.indexStatus", { sessions: index.sessions, segments: index.segments })}
                {" · "}
                {index.lastSyncAt ? t("mnemo.retrieval.lastSync", { time: formatRelativeTime(index.lastSyncAt, t) }) : t("mnemo.retrieval.neverSynced")}
              </span>
            ) : null}
            <button
              type="button"
              onClick={() => void sync()}
              disabled={index?.running}
              aria-label={t("mnemo.retrieval.sync")}
              title={t("mnemo.retrieval.sync")}
              className="flex h-7 w-7 items-center justify-center rounded-control text-fg-2 hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3.5 w-3.5", index?.running && "animate-spin")} strokeWidth={1.6} />
            </button>
          </div>
        </div>
      </form>

      {scope === "memory" ? (
        <div className="flex min-h-0 flex-1">
          <section className="flex w-[44%] min-w-[320px] flex-col border-e border-border" aria-label={t("mem.search.memory")}>
            <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
              {!submitted.trim() ? (
                <Empty>{t("mnemo.retrieval.hint")}</Empty>
              ) : memResult.isError ? (
                <Empty tone="danger">{extractErrorMessage(memResult.error)}</Empty>
              ) : memResult.isLoading ? (
                <Empty>
                  <Loader2 className="mx-auto h-4 w-4 animate-spin" />
                </Empty>
              ) : !memHits.length && !noteHits.length ? (
                <Empty>
                  {t("mem.search.memoryEmpty")}{" "}
                  <button type="button" className="text-action-text hover:underline" onClick={() => setScope("history")}>
                    {t("mem.search.history")}
                  </button>
                </Empty>
              ) : (
                <div className="flex flex-col gap-2">
                  {memHits.map((h) => (
                    <MemoryHitCard key={h.item.memoryId} hit={h} active={h.item.memoryId === memSelected} onSelect={() => setMemSelected(h.item.memoryId)} />
                  ))}
                  {!memHits.length && <div className="px-1 text-caption text-fg-3">{t("mem.search.memoryNone")}</div>}
                  {noteHits.length > 0 && (
                    <>
                      <div className="mt-2 flex items-baseline gap-2 px-1">
                        <span className="text-caption font-medium text-fg-2">{t("mem.search.notes")}</span>
                        <span className="text-caption text-fg-3">{t("mem.search.notesHint")}</span>
                      </div>
                      {noteHits.map((n) => (
                        <NoteHitCard key={n.ref} hit={n} active={n.ref === noteSelected} onSelect={() => pickNote(n.ref)} />
                      ))}
                    </>
                  )}
                </div>
              )}
            </div>
          </section>
          <section className="min-w-0 flex-1 overflow-y-auto">
            {noteSelected ? (
              <NoteDetail key={noteSelected} reference={noteSelected} hit={noteHits.find((n) => n.ref === noteSelected)} onOpenMemory={setMemSelected} onNavigate={onNavigate} />
            ) : memSelected ? (
              <MemoryDetail
                key={memSelected}
                id={memSelected}
                opener={{ hasSession, sessionKeyOf, onOpenSession: (key, index) => onOpenSession(key, index) }}
                onClose={() => setMemSelected(null)}
                onOpen={setMemSelected}
                onEdit={() => toast.info(t("mem.search.editInMemory"))}
              />
            ) : (
              <Empty>{t("mnemo.retrieval.pick")}</Empty>
            )}
          </section>
        </div>
      ) : (
      <div className="flex min-h-0 flex-1">
        <section className="flex w-[44%] min-w-[320px] flex-col border-e border-border" aria-label={t("mnemo.retrieval.tabSearch")}>
          <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
            {index && index.segments === 0 && !index.running ? (
              <Empty>{t("mnemo.retrieval.emptyIndex")}</Empty>
            ) : !req ? (
              <Empty>{t("mnemo.retrieval.hint")}</Empty>
            ) : result.isError ? (
              <Empty tone="danger">{extractErrorMessage(result.error)}</Empty>
            ) : result.isLoading ? (
              <Empty>
                <Loader2 className="mx-auto h-4 w-4 animate-spin" />
              </Empty>
            ) : !hits.length ? (
              <Empty>{t("mnemo.retrieval.noResult")}</Empty>
            ) : (
              <div className="flex flex-col gap-2">
                <div className="flex items-center gap-2 px-1 text-caption text-fg-3">
                  {t("mnemo.retrieval.resultMeta", {
                    count: hits.length,
                    mode: t("mnemo.retrieval.modeLexical"),
                    ms: result.data?.tookMs ?? 0,
                  })}
                </div>
                {hits.map((h) => (
                  <HitCard key={h.targetId} hit={h} active={h.targetId === selected} onSelect={() => setSelected(h.targetId)} />
                ))}
              </div>
            )}
          </div>
        </section>
        <section className="min-w-0 flex-1 overflow-y-auto" aria-label={t("mnemo.retrieval.pick")}>
          {selected ? (
            <SegmentDetailView
              id={selected}
              hit={hit}
              query={submitted}
              onNavigate={setSelected}
              hasSession={hasSession}
              onOpenSession={onOpenSession}
            />
          ) : (
            <Empty>{t("mnemo.retrieval.pick")}</Empty>
          )}
        </section>
      </div>
      )}
    </div>
  );
}

/** 记忆检索结果卡：类型、标题、描述、日期、来源、命中方式 */
function MemoryHitCard({ hit, active, onSelect }: { hit: MemoryHit; active: boolean; onSelect: () => void }) {
  const { t } = useTranslation();
  const m = hit.item;
  return (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "true" : undefined}
      className={cn("flex w-full flex-col gap-1 rounded-panel border px-3.5 py-3 text-start transition-colors", active ? "border-border-strong bg-selected" : "border-border bg-surface hover:bg-subtle")}
    >
      <div className="flex min-w-0 items-center gap-2">
        <span className={cn("shrink-0 rounded-[4px] px-1.5 text-[11px] leading-[18px]", m.kind === "pitfall" ? "bg-warning-soft text-warning-text" : "bg-subtle text-fg-2")}>{t(`mem.kinds.${m.kind}`)}</span>
        <span className="min-w-0 flex-1 truncate text-body font-medium text-fg-1">{m.title}</span>
        <span className="shrink-0 text-caption tabular-nums text-fg-3">{hit.score.toFixed(3)}</span>
      </div>
      <div className="line-clamp-2 text-caption text-fg-2">{m.description}</div>
      <div className="flex min-w-0 items-center gap-2 text-caption text-fg-3">
        <span className="tabular-nums">{m.occurredOn}</span>
        <span className="truncate">{m.source}</span>
        {hit.via.length > 0 && <span className="ms-auto shrink-0">{hit.via.map((v) => t(`mem.search.via.${v}`, { defaultValue: v })).join(" · ")}</span>}
      </div>
      {hit.replaces && <div className="text-caption text-fg-3">{hit.replaces}</div>}
      {m.stale && <div className="text-caption text-warning-text">{m.stale}</div>}
    </button>
  );
}

/** 笔记 / Wiki 段落卡：主题、原文、位置 */
function NoteHitCard({ hit, active, onSelect }: { hit: NoteHit; active: boolean; onSelect: () => void }) {
  const { t } = useTranslation();
  const Icon = hit.kind === "wiki" ? BookOpen : CalendarDays;
  return (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "true" : undefined}
      className={cn("flex w-full flex-col gap-1 rounded-panel border border-dashed px-3.5 py-3 text-start transition-colors", active ? "border-border-strong bg-selected" : "border-border bg-surface hover:bg-subtle")}
    >
      <div className="flex min-w-0 items-center gap-2">
        <span className="flex shrink-0 items-center gap-1 rounded-[4px] bg-subtle px-1.5 text-[11px] leading-[18px] text-fg-2">
          <Icon className="h-3 w-3" strokeWidth={1.6} />
          {t(hit.kind === "wiki" ? "mem.search.noteWiki" : "mem.search.noteDaily")}
        </span>
        <span className="min-w-0 flex-1 truncate text-body font-medium text-fg-1">{hit.heading || hit.date}</span>
      </div>
      <div className="line-clamp-3 whitespace-pre-line text-caption text-fg-2">{hit.text}</div>
      <div className="flex min-w-0 items-center gap-2 text-caption text-fg-3">
        {hit.date && <span className="tabular-nums">{hit.date}</span>}
        <span className="truncate font-mono text-[11px]">{hit.ref}</span>
      </div>
    </button>
  );
}

/** 笔记段落详情：原文、位置、段里引用的记忆（同 memory_explain 传 ref） */
function NoteDetail({ reference, hit, onOpenMemory, onNavigate }: { reference: string; hit?: NoteHit; onOpenMemory: (id: string) => void; onNavigate?: (target: ChatTarget) => void }) {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: ["memory", "explain", reference], queryFn: () => memoriesApi.explain(reference) });
  const d = q.data;
  const text = d?.passage?.text ?? hit?.text ?? "";
  const wiki = (hit?.kind ?? (reference.startsWith("spaces/") ? "wiki" : "daily")) === "wiki";
  const date = hit?.date ?? d?.passage?.date ?? undefined;
  return (
    <div className="flex flex-col gap-4 px-6 py-5">
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2 text-caption text-fg-3">
          <span>{t(wiki ? "mem.search.noteWiki" : "mem.search.noteDaily")}</span>
          {date && <span className="tabular-nums">{date}</span>}
          {hit?.space && <span>{hit.space}</span>}
        </div>
        <h2 className="text-title font-semibold text-fg-1">{hit?.heading || d?.passage?.title || date}</h2>
        <div className="font-mono text-[11px] text-fg-3">{d?.passage?.ref ?? reference}</div>
      </div>
      <div className="rounded-panel border border-border bg-surface px-4 py-3 text-body">
        <SessionMarkdown content={text} />
      </div>
      <div className="rounded-control bg-subtle px-3 py-2 text-caption text-fg-2">
        {q.isLoading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : t(`mem.search.noteExplain.${wiki ? "wiki" : "daily"}${d?.cited?.length ? "Cited" : ""}`)}
      </div>
      {!!d?.cited?.length && (
        <Section title={t("mem.search.cited")}>
          <ul className="flex flex-col gap-1">
            {d.cited.map((c) => (
              <li key={c.id}>
                <button type="button" className="flex w-full items-center gap-2 rounded-control px-2 py-1.5 text-start hover:bg-subtle" onClick={() => onOpenMemory(c.id)}>
                  <span className="min-w-0 flex-1 truncate text-body text-action-text">{c.title}</span>
                  <span className="shrink-0 text-caption tabular-nums text-fg-3">{c.date}</span>
                </button>
              </li>
            ))}
          </ul>
        </Section>
      )}
      {onNavigate && (
        <div>
          <Button
            variant="secondary"
            size="compact"
            onClick={() => onNavigate(wiki ? { page: "memory", tab: "wiki" } : { page: "daily", date: date ?? undefined })}
          >
            {wiki ? <BookOpen className="h-3.5 w-3.5" strokeWidth={1.6} /> : <CalendarDays className="h-3.5 w-3.5" strokeWidth={1.6} />}
            {t(wiki ? "mem.search.openWiki" : "mem.search.openDaily")}
          </Button>
        </div>
      )}
    </div>
  );
}

function Empty({ children, tone }: { children: ReactNode; tone?: "danger" }) {
  return <div className={cn("px-6 py-10 text-center text-body", tone === "danger" ? "text-danger-text" : "text-fg-3")}>{children}</div>;
}

function HitCard({ hit, active, onSelect }: { hit: SearchHit; active: boolean; onSelect: () => void }) {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "true" : undefined}
      className={cn(
        "flex w-full flex-col gap-1.5 rounded-panel border px-3.5 py-3 text-start transition-colors",
        active ? "border-border-strong bg-selected" : "border-border bg-surface hover:bg-subtle",
      )}
    >
      <div className="line-clamp-2 text-body font-medium text-fg-1">
        <FollowUpTag hit={hit} />
        {hit.summary || hit.title}
      </div>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-caption text-fg-3">
        <AgentName agent={hit.agent} size={12} />
        {hit.projectName && <span className="truncate">{hit.projectName}</span>}
        {hit.time && <span>{formatRelativeTime(hit.time, t)}</span>}
        {hit.newerCount > 0 && (
          <span className="rounded-full border border-border px-2 text-badge leading-5 text-fg-2">{t("mnemo.retrieval.newer", { count: hit.newerCount })}</span>
        )}
        {hit.injectionWarning && <TriangleAlert className="h-3.5 w-3.5 text-warning-text" strokeWidth={2} aria-label={t("mnemo.retrieval.injection")} />}
      </div>
      {hit.snippet && <p className="line-clamp-3 whitespace-pre-line text-caption text-fg-2">{hit.snippet}</p>}
      <div className="flex items-center gap-2 text-badge text-fg-3">
        <span className="min-w-0 flex-1 truncate">{hit.why}</span>
        <span className="tabular-nums">{hit.score.toFixed(3)}</span>
      </div>
    </button>
  );
}

function SegmentDetailView({
  id,
  hit,
  query,
  onNavigate,
  hasSession,
  onOpenSession,
}: {
  id: string;
  hit?: SearchHit;
  query?: string;
  onNavigate: (id: string) => void;
  hasSession: (key: string) => boolean;
  onOpenSession: (key: string, messageIndex?: number, query?: string) => void;
}) {
  const { t } = useTranslation();
  const detail = useInspect(id);
  if (detail.isLoading) return <Empty><Loader2 className="mx-auto h-4 w-4 animate-spin" /></Empty>;
  if (detail.isError || !detail.data) return <Empty tone="danger">{extractErrorMessage(detail.error)}</Empty>;
  const d = detail.data;
  const canOpen = !!d.sessionKey && hasSession(d.sessionKey);
  return (
    <article className="flex flex-col gap-4 px-6 py-5">
      <header className="flex flex-col gap-2">
        <div className="flex items-start gap-3">
          <h2 className="min-w-0 flex-1 text-strong font-semibold text-fg-1 [overflow-wrap:anywhere]">{d.title || d.ask?.slice(0, 80)}</h2>
          <Button
            variant="neutral"
            size="compact"
            disabled={!canOpen}
            title={canOpen ? undefined : t("mnemo.retrieval.sessionGone")}
            onClick={() => d.sessionKey && onOpenSession(d.sessionKey, d.firstMsgIndex, query)}
          >
            <MessagesSquare className="h-3.5 w-3.5" strokeWidth={1.6} />
            {t("mnemo.retrieval.openSession")}
          </Button>
        </div>
        <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-caption text-fg-3">
          <AgentName agent={d.agent} size={12} />
          {d.projectDir && <span className="font-mono">{shortenHomePath(d.projectDir)}</span>}
          {d.endedAt && <span>{formatDateTime(d.endedAt)}</span>}
          <span>
            {d.seq + 1} / {d.segmentCount ?? "?"}
          </span>
        </div>
        {d.injectionWarning && (
          <p className="flex items-center gap-1.5 rounded-control bg-warning-soft px-3 py-1.5 text-caption text-warning-text">
            <TriangleAlert className="h-3.5 w-3.5" strokeWidth={2} />
            {t("mnemo.retrieval.injection")}
          </p>
        )}
        {hit && (
          <p className="text-caption text-fg-3">
            {t("mnemo.retrieval.score")} {hit.score.toFixed(3)} ={" "}
            {t("mnemo.retrieval.scoreParts", { r: pct(hit.detail.r), t: pct(hit.detail.t), n: pct(hit.detail.n), s: pct(hit.detail.s) })}
            {hit.supersededBy && <> · {t("mnemo.retrieval.superseded")}</>}
          </p>
        )}
      </header>
      {d.context && (
        <Section title={t(d.ask ? "mnemo.retrieval.followUpOf" : "mnemo.retrieval.continuedOf")}>
          <p className="line-clamp-4 whitespace-pre-wrap text-body text-fg-2">{d.context}</p>
        </Section>
      )}
      {d.ask && (
        <Section title={t("mnemo.retrieval.ask")}>
          <p className="whitespace-pre-wrap text-body text-fg-1">{d.ask}</p>
        </Section>
      )}
      {d.reply && (
        <Section title={t("mnemo.retrieval.reply")}>
          <SessionMarkdown content={d.reply} projectDir={d.projectDir ?? undefined} searchQuery={query} />
        </Section>
      )}
      {!!d.actions?.length && (
        <Section title={t("mnemo.retrieval.actions")}>
          <ul className="flex flex-col gap-1">
            {d.actions.map((a, i) => (
              <li key={i} className="flex min-w-0 items-center gap-2 text-caption">
                <span className={cn("h-1.5 w-1.5 shrink-0 rounded-full", a.status === "success" ? "bg-success" : a.status === "error" ? "bg-danger" : "bg-fg-3")} />
                <span className="shrink-0 font-mono text-fg-2">{a.tool}</span>
                <span className="min-w-0 truncate font-mono text-fg-3" title={a.title}>{a.title}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
      {!!d.files?.length && (
        <Section title={t("mnemo.retrieval.files")}>
          <div className="flex flex-wrap gap-1.5">
            {d.files.map((f) => (
              <span key={f} className="inline-flex items-center gap-1 rounded-control border border-border px-2 py-0.5 font-mono text-caption text-fg-2">
                <FileText className="h-3 w-3" strokeWidth={1.6} />
                {shortenHomePath(f)}
              </span>
            ))}
          </div>
        </Section>
      )}
      <div className="flex items-center gap-2 pt-1">
        <Button variant="quiet" size="compact" disabled={!d.prevSegmentId} onClick={() => d.prevSegmentId && onNavigate(d.prevSegmentId)}>
          <ArrowLeft className="h-3.5 w-3.5" />
          {t("mnemo.retrieval.prev")}
        </Button>
        <Button variant="quiet" size="compact" disabled={!d.nextSegmentId} onClick={() => d.nextSegmentId && onNavigate(d.nextSegmentId)}>
          {t("mnemo.retrieval.next")}
          <ArrowRight className="h-3.5 w-3.5" />
        </Button>
        <span className="ms-auto font-mono text-badge text-fg-3">{d.segmentId}</span>
      </div>
    </article>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="text-caption font-medium text-fg-3">{title}</h3>
      {children}
    </section>
  );
}

// ─── 调用记录 ──────────────────────────────────────────────────────────────

export function TracesView({ sessionKeyOf, hasSession, onOpenSession }: Props) {
  const { t } = useTranslation();
  const traces = useTraces();
  const [selected, setSelected] = useState<string>();
  const list = traces.data ?? [];
  useEffect(() => {
    if (list.length && !list.some((x) => x.traceId === selected)) setSelected(list[0].traceId);
  }, [list]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="flex min-h-0 flex-1">
      <section className="w-[36%] min-w-[280px] overflow-y-auto border-e border-border px-3 py-3" aria-label={t("mnemo.retrieval.tabTraces")}>
        {traces.isLoading ? (
          <Empty><Loader2 className="mx-auto h-4 w-4 animate-spin" /></Empty>
        ) : !list.length ? (
          <Empty>{t("mnemo.retrieval.traces.empty")}</Empty>
        ) : (
          <div className="flex flex-col gap-1.5">
            {list.map((tr) => (
              <TraceRow key={tr.traceId} trace={tr} active={tr.traceId === selected} onSelect={() => setSelected(tr.traceId)} />
            ))}
          </div>
        )}
      </section>
      <section className="min-w-0 flex-1 overflow-y-auto">
        {selected ? <TraceTimeline id={selected} sessionKeyOf={sessionKeyOf} hasSession={hasSession} onOpenSession={onOpenSession} /> : <Empty>{t("mnemo.retrieval.traces.pick")}</Empty>}
      </section>
    </div>
  );
}

function TraceRow({ trace, active, onSelect }: { trace: TraceSummary; active: boolean; onSelect: () => void }) {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "true" : undefined}
      className={cn("flex w-full flex-col gap-1 rounded-panel border px-3 py-2.5 text-start", active ? "border-border-strong bg-selected" : "border-border bg-surface hover:bg-subtle")}
    >
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate text-body font-medium text-fg-1">{trace.firstQuery || trace.traceId}</span>
        <OutcomeBadge outcome={trace.outcome} />
      </div>
      <div className="flex items-center gap-2 text-caption text-fg-3">
        <span className="truncate">{trace.clientName || t("mnemo.retrieval.traces.unknownClient")}</span>
        <span>·</span>
        <span>{t("mnemo.retrieval.traces.counts", { s: trace.searchCount, i: trace.inspectCount, a: trace.annotateCount })}</span>
        <span className="ms-auto shrink-0">{formatRelativeTime(trace.lastActiveAt, t)}</span>
      </div>
    </button>
  );
}

const TOOL_ICON: Record<string, typeof Search> = {
  memory_search: Search,
  memory_index: Search,
  memory_get: Eye,
  memory_write: PenLine,
  memory_inspect: Eye,
  memory_annotate: PenLine,
  history_session_search: Search,
  history_session_inspect: Eye,
  history_session_annotate: PenLine,
};
const isSearchTool = (tool: string) => tool === "memory_search" || tool === "history_session_search";

function TraceTimeline({
  id,
  sessionKeyOf,
  hasSession,
  onOpenSession,
}: {
  id: string;
  sessionKeyOf: (identity: string) => string | undefined;
  hasSession: (key: string) => boolean;
  onOpenSession: (key: string, messageIndex?: number, query?: string) => void;
}) {
  const { t } = useTranslation();
  const detail = useTrace(id);
  if (detail.isLoading) return <Empty><Loader2 className="mx-auto h-4 w-4 animate-spin" /></Empty>;
  if (!detail.data) return <Empty tone="danger">{extractErrorMessage(detail.error)}</Empty>;
  const { trace, calls, previews } = detail.data;
  const callerKey = trace.callerSessionId ? sessionKeyOf(trace.callerSessionId) : undefined;
  return (
    <div className="flex flex-col gap-4 px-6 py-5">
      <header className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <h2 className="min-w-0 flex-1 truncate text-strong font-semibold text-fg-1">{trace.firstQuery}</h2>
          <OutcomeBadge outcome={trace.outcome} />
        </div>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-caption text-fg-3">
          <span>{trace.clientName || t("mnemo.retrieval.traces.unknownClient")}</span>
          {trace.cwd && <span className="font-mono">{shortenHomePath(trace.cwd)}</span>}
          <span>{formatDateTime(trace.startedAt)}</span>
          <span className="font-mono">{trace.traceId}</span>
          {trace.callerSessionId && (
            <span className="flex items-center gap-1">
              {t("mnemo.retrieval.traces.caller")}
              {callerKey && hasSession(callerKey) ? (
                <button type="button" className="font-mono text-action-text underline-offset-2 hover:underline" onClick={() => onOpenSession(callerKey)}>
                  {trace.callerSessionId.split(":").pop()?.slice(0, 8)}
                </button>
              ) : (
                <span className="font-mono">{trace.callerSessionId.split(":").pop()?.slice(0, 8)}</span>
              )}
            </span>
          )}
        </div>
      </header>
      <ol className="relative flex flex-col gap-3 border-s border-border ps-5">
        {calls.map((c) => (
          <CallItem key={c.callId} call={c} start={trace.startedAt} previews={previews} hasSession={hasSession} onOpenSession={onOpenSession} />
        ))}
      </ol>
    </div>
  );
}

function CallItem({
  call,
  start,
  previews,
  hasSession,
  onOpenSession,
}: {
  call: TraceCall;
  start: number;
  previews: Record<string, TargetPreview>;
  hasSession: (key: string) => boolean;
  onOpenSession: (key: string, messageIndex?: number, query?: string) => void;
}) {
  const { t } = useTranslation();
  const Icon = TOOL_ICON[call.tool] ?? Search;
  const target = call.params?.target_id as string | undefined;
  const preview = target ? previews[target] : undefined;
  return (
    <li className="relative">
      <span
        className={cn(
          "absolute -start-[29px] top-0.5 flex h-[18px] w-[18px] items-center justify-center rounded-full border bg-app",
          call.status === "ok" ? "border-border-strong text-fg-2" : "border-danger text-danger-text",
        )}
      >
        <Icon className="h-2.5 w-2.5" strokeWidth={2.2} />
      </span>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-caption text-fg-3">
        <span className="font-medium text-fg-1">{t(`mnemo.retrieval.tool.${call.tool}`)}</span>
        <span className="tabular-nums">+{Math.max(0, Math.round((call.createdAt - start) / 1000))}s</span>
        {call.assign && <span>{t(`mnemo.retrieval.assign.${call.assign}`, { defaultValue: call.assign })}</span>}
        {call.latencyMs !== null && call.latencyMs !== undefined && <span>{t("mnemo.retrieval.traces.latency", { ms: call.latencyMs })}</span>}
        {call.status !== "ok" && <span className="text-danger-text">{call.status === "rejected" ? t("mnemo.retrieval.traces.rejected") : call.status}</span>}
      </div>
      {call.error && <p className="mt-1 text-caption text-danger-text">{call.error}</p>}
      {isSearchTool(call.tool) && (
        <div className="mt-1.5 flex flex-col gap-1.5">
          <p className="text-body text-fg-1">
            <span className="text-fg-3">{t("mnemo.retrieval.traces.query")}：</span>
            {call.query}
          </p>
          <ul className="flex flex-col gap-1">
            {call.results.map((r, i) => {
              const p = previews[r.targetId];
              const key = p?.sessionKey ?? undefined;
              return (
                <li key={r.targetId} className="flex min-w-0 items-center gap-2 text-caption">
                  <span className="w-4 shrink-0 text-end tabular-nums text-fg-3">{i + 1}</span>
                  <span className="w-11 shrink-0 tabular-nums text-fg-3">{r.score.toFixed(3)}</span>
                  <AgentName agent={p?.agent} size={12} />
                  {key && hasSession(key) ? (
                    <button type="button" className="min-w-0 truncate text-start text-fg-2 hover:text-fg-1 hover:underline" onClick={() => onOpenSession(key, p?.firstMsgIndex ?? undefined, call.query ?? undefined)}>
                      {p?.context || p?.ask || p?.title || r.targetId}
                    </button>
                  ) : (
                    <span className="min-w-0 truncate text-fg-2">{p?.context || p?.ask || p?.title || r.targetId}</span>
                  )}
                </li>
              );
            })}
            {!call.results.length && call.tool !== "memory_search" && <li className="text-caption text-fg-3">{t("mnemo.retrieval.noResult")}</li>}
          </ul>
        </div>
      )}
      {!isSearchTool(call.tool) && target && (
        <div className="mt-1.5 flex flex-col gap-1">
          <p className="truncate text-caption text-fg-2">
            <span className="text-fg-3">{t("mnemo.retrieval.traces.target")}：</span>
            {preview?.context || preview?.ask || preview?.title || target}
          </p>
        </div>
      )}
    </li>
  );
}

