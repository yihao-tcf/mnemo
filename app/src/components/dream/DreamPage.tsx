// Dreaming：顶部一行状态（是否满足自动运行条件，悬停看各项；具体条件在「计划配置」里改）、
// 立即执行 / 暂停 / 继续 / 取消；主区三个页签：
//   当前运行——上面是运行过程（默认对话视图，右侧流程图可跳到某一阶段；可切换为轨迹），本次结果（统计、记忆变更）放在最下面；
//   历史记录（账单、实证纠偏清单、文件 Diff、一键回滚）；待确认提议（契约文件 Diff 提议与冲突裁决）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CalendarClock,
  CheckCircle2,
  ChevronRight,
  CircleSlash,
  Copy,
  History,
  Loader2,
  Moon,
  Pause,
  Play,
  RotateCcw,
  Scale,
  Settings2,
  Sparkles,
  Square,
  UserPlus,
  XCircle,
} from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { DiffView, Empty, Loading, Pill, Stat, fmtNum, fmtTime } from "@/components/brain/common";
import { useDreamStatus } from "@/components/brain/hooks";
import { MemoryDetail, type SessionOpener } from "@/components/memories/MemoryPage";
import { ModelSelect, NumberBox, useProviders } from "@/components/models/ModelSettings";
import { TopBarTitle } from "@/components/shell/TopBar";
import { TrajectoryView } from "@/components/trace/TrajectoryView";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { brainApi, type DreamDetail, type DreamEval, type DreamProposal, type DreamRun, type DreamSettings, type DreamStatus, type DreamStep } from "@/lib/api/brain";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { SessionBlock, SessionMessage, SessionMeta, TurnIndex } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { DREAM_PHASES, DreamChat, countRounds, isToolError } from "./DreamChat";
import { ProposalList } from "./Proposals";
import { ForgettingDialog, ForgettingSummary } from "@/components/memories/ForgettingSettings";

type Tab = "current" | "history" | "proposals";
type ProposalFilter = "all" | "conflicts" | "edits";
const PHASES = DREAM_PHASES;
const EDIT_PROPOSAL_KINDS: DreamProposal["kind"][] = ["user_md", "identity_md", "soul_md", "agents_md", "memory_edit", "wiki_delete", "wiki_edit", "wiki_question"];

export function DreamPage({ opener }: { opener: SessionOpener }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const queryClient = useQueryClient();
  const status = useDreamStatus();
  const [tab, setTab] = useState<Tab>("current");
  const [proposalFilter, setProposalFilter] = useState<ProposalFilter>("all");
  const [schedule, setSchedule] = useState(false);
  const [starting, setStarting] = useState(false);
  const [inviting, setInviting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [memory, setMemory] = useState<string | null>(null);
  const s = status.data;
  const running = s?.running;
  const pending = s?.pendingProposals ?? 0;
  const pendingConflicts = s?.pendingConflicts ?? 0;
  const openConflicts = () => {
    setProposalFilter("conflicts");
    setTab("proposals");
  };
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try {
      await fn();
      toast.success(ok);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      void queryClient.invalidateQueries({ queryKey: ["brain", "dream"] });
    }
  };
  // 预算熔断 / 手动暂停、出错、崩溃后留下 running 的那次（没有进程在跑）：可以接着跑
  const resumable = !running && ["paused", "failed", "running"].includes(s?.last?.status ?? "") ? s!.last : null;
  return (
    <>
      <TopBarTitle
        icon={<Moon className={cn("h-4 w-4", running && running.status === "running" && "animate-pulse text-action-text")} strokeWidth={1.6} />}
        title={t(`${k}.title`)}
        tabs={
          <SegmentedControl<Tab>
            size="sm"
            aria-label={t(`${k}.title`)}
            value={tab}
            onValueChange={(v) => {
              setTab(v);
              if (v === "proposals") setProposalFilter("all");
            }}
            items={[
              { value: "current", label: t(`${k}.tabs.current`), icon: Sparkles },
              { value: "history", label: t(`${k}.tabs.history`), icon: History },
              { value: "proposals", label: t(`${k}.tabs.proposals`), icon: Scale, trailing: pending ? <Pill tone="warning" className="ms-1">{pending}</Pill> : undefined },
            ]}
          />
        }
        actions={
          <>
            <Button size="compact" variant="neutral" onClick={() => setSchedule(true)}>
              <CalendarClock className="h-3.5 w-3.5" />
              {t(`${k}.schedule`)}
            </Button>
            {running ? (
              <>
                {s?.paused || running.status === "paused" ? (
                  <Button
                    size="compact"
                    variant="neutral"
                    disabled={busy}
                    onClick={() => void act(() => brainApi.dreamResume(running.dreamId), running.triggerKind === "external" ? `${t(`${k}.resumed`)}：${t(`${k}.invite.resumeHint`)}` : t(`${k}.resumed`))}
                  >
                    <Play className="h-3.5 w-3.5" />
                    {t(`${k}.resume`)}
                  </Button>
                ) : (
                  <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(brainApi.dreamPause, t(`${k}.paused`))}>
                    <Pause className="h-3.5 w-3.5" />
                    {t(`${k}.pause`)}
                  </Button>
                )}
                <Button size="compact" variant="destructive" disabled={busy} onClick={() => void act(brainApi.dreamCancel, t(`${k}.canceled`))}>
                  <Square className="h-3.5 w-3.5" />
                  {t(`${k}.cancel`)}
                </Button>
              </>
            ) : (
              <>
                {resumable && (
                  <Button
                    size="compact"
                    variant="neutral"
                    disabled={busy}
                    onClick={() => void act(() => brainApi.dreamResume(resumable.dreamId), resumable.triggerKind === "external" ? `${t(`${k}.resumed`)}：${t(`${k}.invite.resumeHint`)}` : t(`${k}.resumed`))}
                  >
                    <Play className="h-3.5 w-3.5" />
                    {t(`${k}.continueLast`)}
                  </Button>
                )}
                <Button size="compact" variant="neutral" disabled={busy} onClick={() => setInviting(true)}>
                  <UserPlus className="h-3.5 w-3.5" />
                  {t(`${k}.invite.button`)}
                </Button>
                <Button size="compact" variant="solid" disabled={busy} onClick={() => setStarting(true)}>
                  <Sparkles className="h-3.5 w-3.5" />
                  {t(`${k}.runNow`)}
                </Button>
              </>
            )}
          </>
        }
      />
      <div className="flex min-h-0 flex-1">
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          {status.isError && <div className="p-4"><Notice tone="danger" title={extractErrorMessage(status.error)} /></div>}
          {s && <GateStrip s={s} onSchedule={() => setSchedule(true)} onOpenConflicts={tab !== "proposals" && pendingConflicts > 0 ? openConflicts : undefined} />}
          <div className="min-h-0 flex-1">
            {!s ? (
              <Loading />
            ) : tab === "current" ? (
              <CurrentRun s={s} onMemory={setMemory} onOpenConflicts={openConflicts} />
            ) : tab === "history" ? (
              <HistoryView onMemory={setMemory} />
            ) : (
              <div className="h-full overflow-y-auto">
                <div className="mx-auto flex w-full max-w-[860px] flex-col gap-3 px-6 py-5">
                  <SegmentedControl<ProposalFilter>
                    size="sm"
                    aria-label={t(`${k}.proposalFilter.aria`)}
                    value={proposalFilter}
                    onValueChange={setProposalFilter}
                    className="self-start"
                    items={[
                      { value: "all", label: t(`${k}.proposalFilter.all`), trailing: pending ? <Pill tone="neutral">{pending}</Pill> : undefined },
                      { value: "conflicts", label: t(`${k}.proposalFilter.conflicts`), trailing: pendingConflicts ? <Pill tone="warning">{pendingConflicts}</Pill> : undefined },
                      { value: "edits", label: t(`${k}.proposalFilter.edits`) },
                    ]}
                  />
                  <ProposalList
                    kinds={proposalFilter === "conflicts" ? ["memory_conflict"] : proposalFilter === "edits" ? EDIT_PROPOSAL_KINDS : undefined}
                    emptyHint={t(`${k}.proposalsHint`)}
                    onOpenMemory={setMemory}
                  />
                </div>
              </div>
            )}
          </div>
        </div>
        {memory && (
          <aside className="w-[400px] shrink-0 overflow-y-auto border-s border-border bg-surface">
            <MemoryDetail id={memory} opener={opener} onClose={() => setMemory(null)} onOpen={setMemory} onEdit={() => toast.info(t("brain.daily.editInMemory"))} />
          </aside>
        )}
      </div>
      {schedule && s && <ScheduleDialog current={s.settings} onClose={() => setSchedule(false)} />}
      {starting && <StartDialog onClose={() => setStarting(false)} />}
      {inviting && <StartDialog external onClose={() => setInviting(false)} />}
    </>
  );
}

// ─── 门禁 ────────────────────────────────────────────────────────────────────

function GateStrip({ s, onSchedule, onOpenConflicts }: { s: DreamStatus; onSchedule: () => void; onOpenConflicts?: () => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const unmet = s.gates.gates.filter((g) => !g.ok);
  // 各项条件只在悬停时列出，改条件去「计划配置」
  const tip = (
    <span className="flex flex-col gap-0.5">
      {s.gates.gates.map((g) => (
        <span key={g.key} className="flex items-center gap-1.5">
          {g.ok ? <CheckCircle2 className="h-3 w-3 shrink-0 text-success-text" /> : <XCircle className="h-3 w-3 shrink-0 text-warning-text" />}
          <span>{t(`${k}.gates.${g.key}`)}</span>
          {g.detail && <span className="opacity-70">{g.detail}</span>}
        </span>
      ))}
    </span>
  );
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-border bg-surface/60 px-5 py-2">
      <HoverTip content={tip} variant="card">
        <button type="button" onClick={onSchedule} className={cn("flex items-center gap-1 rounded-control px-1 text-caption font-medium hover:bg-subtle", s.gates.ready ? "text-success-text" : "text-fg-2")}>
          {s.gates.ready ? <CheckCircle2 className="h-3.5 w-3.5" /> : <CircleSlash className="h-3.5 w-3.5" />}
          {!s.settings.enabled ? t(`${k}.autoOff`) : s.gates.ready ? t(`${k}.ready`) : t(`${k}.waiting`)}
          {s.settings.enabled && !s.gates.ready && unmet.length > 0 && <span className="font-normal text-fg-3">{t(`${k}.unmet`, { count: unmet.length })}</span>}
        </button>
      </HoverTip>
      {onOpenConflicts && (s.pendingConflicts ?? 0) > 0 && (
        <button
          type="button"
          onClick={onOpenConflicts}
          className="inline-flex items-center gap-1.5 rounded-control border border-warning/30 bg-warning-soft px-2 py-0.5 text-caption font-medium text-warning-text hover:opacity-90"
        >
          <Scale className="h-3 w-3 shrink-0" />
          <span>{t(`${k}.conflictBanner`, { count: s.pendingConflicts })}</span>
          <ChevronRight className="h-3 w-3 shrink-0" />
        </button>
      )}
      <span className="ms-auto text-caption tabular-nums text-fg-3">{t(`${k}.todayTokens`, { used: fmtNum(s.todayTokens) })}</span>
    </div>
  );
}

// ─── 当前运行 ────────────────────────────────────────────────────────────────

function CurrentRun({ s, onMemory, onOpenConflicts }: { s: DreamStatus; onMemory: (id: string) => void; onOpenConflicts: () => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const run = s.running ?? s.last ?? null;
  const live = !!s.running;
  const detail = useQuery({
    queryKey: ["brain", "dream", "run", run?.dreamId ?? ""],
    queryFn: () => brainApi.dreamRun(run!.dreamId),
    enabled: !!run,
    refetchInterval: live ? 2000 : false,
  });
  if (!run) return <Empty icon={<Moon className="h-6 w-6" />} title={t(`${k}.never`)} hint={t(`${k}.neverHint`)} />;
  const header = (
    <>
      <h2 className="m-0 shrink-0 text-body font-semibold">{live ? t(`${k}.liveTitle`) : t(`${k}.lastTitle`)}</h2>
      <RunStatus run={run} />
      <span className="truncate font-mono text-caption text-fg-3">{run.dreamId}</span>
      <span className="hidden truncate text-caption text-fg-3 lg:inline">
        {run.scopeSpaceId ? t(`${k}.scopeSpace`, { space: run.scopeSpaceId }) : t(`${k}.scopeAll`)}
        {run.model ? ` · ${run.model}` : ""}
      </span>
    </>
  );
  return (
    <div className="flex h-full min-h-0 flex-col">
      {live && s.external && <ExternalStrip ext={s.external} paused={s.paused || run.status === "paused"} />}
      {run.error && (
        <div className="px-5 pt-3">
          <Notice tone={run.status === "paused" ? "warning" : "danger"} title={run.error} />
        </div>
      )}
      <div className="min-h-0 flex-1">
        {detail.data ? <RunConversation detail={detail.data} live={live} header={header} /> : <Loading />}
      </div>
      {/* 本次结果：放在最下面 */}
      <details className="group/s shrink-0 border-t border-border bg-surface/60" open={!live}>
        <summary className="flex cursor-pointer select-none list-none items-center gap-2 px-5 py-2 text-caption font-semibold text-fg-2 [&::-webkit-details-marker]:hidden">
          <ChevronRight className="h-3.5 w-3.5 transition-transform group-open/s:rotate-90" />
          <span className="shrink-0">{t(`${k}.summary`)}</span>
          <RunProgress run={run} retrying={live ? s.retrying : null} />
        </summary>
        <div className="flex max-h-[34vh] flex-col gap-3 overflow-y-auto px-5 pb-3">
          <RunStats run={run} onOpenConflicts={onOpenConflicts} />
          {detail.data && detail.data.memories.length > 0 && <MemoryChanges detail={detail.data} onMemory={onMemory} />}
        </div>
      </details>
    </div>
  );
}

/** 底部一栏：进度条、百分比、模型接口重试状态、本次累计 Token */
function RunProgress({ run, retrying }: { run: DreamRun; retrying?: DreamStatus["retrying"] }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const pct = Math.max(0, Math.min(100, run.progressPct));
  // 状态色：完成绿、失败或正在重试（模型接口出错）红、暂停黄、运行中蓝；取消 / 回滚浅灰
  const bar =
    run.status === "completed"
      ? "bg-success"
      : run.status === "failed" || retrying
        ? "bg-danger"
        : run.status === "paused"
          ? "bg-warning"
          : run.status === "running"
            ? "bg-action"
            : "bg-border-strong";
  const total = run.tokensIn + run.tokensOut;
  return (
    <span className="flex min-w-0 flex-1 items-center gap-3 font-normal text-fg-3">
      <span className="h-1.5 w-full min-w-[80px] max-w-[260px] overflow-hidden rounded-full bg-subtle" role="progressbar" aria-label={t(`${k}.progress`, { pct })} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
        <span className={cn("block h-full rounded-full transition-[width] duration-500", bar)} style={{ width: `${pct}%` }} />
      </span>
      <span className="shrink-0 tabular-nums">{pct}%</span>
      {retrying && (
        <HoverTip content={retrying.error}>
          <span className="flex min-w-0 items-center gap-1 truncate text-danger-text">
            <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
            <span className="truncate">{t(`${k}.retrying`, { n: retrying.attempt, max: retrying.max, error: retrying.error })}</span>
          </span>
        </HoverTip>
      )}
      <span className="ms-auto shrink-0 tabular-nums" title={t(`${k}.tokensDetail`, { input: fmtNum(run.tokensIn), output: fmtNum(run.tokensOut) })}>
        {t(`${k}.tokensRun`, { total: fmtNum(total), input: fmtNum(run.tokensIn), output: fmtNum(run.tokensOut) })}
        {!!run.tokensCache && run.tokensIn > 0 && t(`${k}.tokensCache`, { cache: fmtNum(run.tokensCache), pct: Math.round((run.tokensCache / run.tokensIn) * 100) })}
      </span>
    </span>
  );
}

export function RunStatus({ run }: { run: DreamRun }) {
  const { t } = useTranslation();
  const tone = run.status === "completed" ? "success" : run.status === "failed" ? "danger" : run.status === "running" ? "action" : run.status === "paused" ? "warning" : "neutral";
  return (
    <Pill tone={tone}>
      {run.status === "running" && <Loader2 className="h-3 w-3 animate-spin" />}
      {t(`brain.dream.status.${run.status}`)}
    </Pill>
  );
}

function RunStats({ run, onOpenConflicts }: { run: DreamRun; onOpenConflicts?: () => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const m = run.metrics;
  const totalItems = (m?.ruleHandled ?? 0) + (m?.llmHandled ?? 0);
  const zeroPct = totalItems > 0 ? Math.round(((m?.ruleHandled ?? 0) / totalItems) * 100) : null;
  const cachePct = run.tokensIn > 0 && (run.tokensCache ?? 0) > 0 ? Math.round(((run.tokensCache ?? 0) / run.tokensIn) * 100) : null;
  const showObs = !!(m || cachePct !== null);
  const zeroTip = m ? (
    <span className="flex flex-col gap-0.5 text-caption">
      {(m.anchorChecked > 0 || m.anchorFlagged > 0 || m.anchorRestored > 0) && (
        <span>{t(`${k}.obs.tipAnchor`, { checked: m.anchorChecked, flagged: m.anchorFlagged, restored: m.anchorRestored })}</span>
      )}
      {m.v1Skipped > 0 && <span>{t(`${k}.obs.tipV1Skipped`, { n: m.v1Skipped })}</span>}
      {(m.consolidateRule > 0 || m.consolidateLlm > 0) && <span>{t(`${k}.obs.tipConsolidate`, { rule: m.consolidateRule, llm: m.consolidateLlm })}</span>}
      {(m.wikiSkipped > 0 || m.wikiLlm > 0) && <span>{t(`${k}.obs.tipWiki`, { skipped: m.wikiSkipped, llm: m.wikiLlm })}</span>}
      {(m.promoteSkipped > 0 || m.promoteLlm > 0) && <span>{t(`${k}.obs.tipPromote`, { skipped: m.promoteSkipped, llm: m.promoteLlm })}</span>}
    </span>
  ) : null;
  return (
    <div className="flex flex-col gap-2">
      <div className="grid grid-cols-3 gap-2 lg:grid-cols-6">
        <Stat label={t(`${k}.stats.sessions`)} value={fmtNum(run.sessionsRead)} />
        <Stat label={t(`${k}.stats.checked`)} value={fmtNum(run.memoriesChecked)} />
        <Stat label={t(`${k}.stats.mismatches`)} value={fmtNum(run.mismatchesFound)} tone={run.mismatchesFound ? "danger" : undefined} />
        <Stat label={t(`${k}.stats.wiki`)} value={fmtNum(run.wikiPagesTouched)} />
        <Stat label={t(`${k}.stats.proposals`)} value={fmtNum(run.proposalsCreated)} tone={run.proposalsCreated ? "warning" : undefined} />
        <Stat label={t(`${k}.stats.tokens`)} value={`${fmtNum(run.tokensIn)} / ${fmtNum(run.tokensOut)}`} />
      </div>
      {showObs && (
        <div className="grid grid-cols-2 gap-2 lg:grid-cols-4">
          {zeroPct !== null && (
            <HoverTip content={zeroTip} variant="card">
              <div>
                <Stat label={t(`${k}.obs.zeroToken`)} value={t(`${k}.obs.zeroTokenRatio`, { pct: zeroPct, rule: fmtNum(m!.ruleHandled), total: fmtNum(totalItems) })} tone={zeroPct >= 50 ? "success" : undefined} />
              </div>
            </HoverTip>
          )}
          {m && (
            <Stat
              label={t(`${k}.obs.calls`)}
              value={m.batchCalls > 0 ? t(`${k}.obs.callsBatch`, { calls: fmtNum(m.llmCalls), batch: fmtNum(m.batchCalls) }) : t(`${k}.obs.callsVal`, { calls: fmtNum(m.llmCalls) })}
            />
          )}
          {cachePct !== null && (
            <Stat
              label={t(`${k}.obs.cacheHit`)}
              value={t(`${k}.obs.cacheHitVal`, { pct: cachePct, cache: fmtNum(run.tokensCache) })}
              tone={cachePct >= 50 ? "success" : undefined}
            />
          )}
          {m && m.conflictsRaised > 0 && (
            <div className="flex min-w-0 items-center justify-between gap-2 rounded-control bg-warning-soft/70 px-3 py-2">
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="truncate text-caption text-warning-text">{t(`${k}.obs.conflicts`)}</span>
                <span className="truncate text-section font-semibold tabular-nums text-warning-text">{fmtNum(m.conflictsRaised)}</span>
              </div>
              {onOpenConflicts && (
                <Button size="compact" variant="neutral" onClick={onOpenConflicts}>
                  {t(`${k}.obs.openConflicts`)}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** Dreaming 步骤 → 会话消息：每个阶段一轮；思考 = 一次模型请求，工具调用 / 结果配对 */
export function stepsToMessages(steps: DreamStep[], phaseLabel: (p: string) => string): { messages: SessionMessage[]; turns: TurnIndex[] } {
  const messages: SessionMessage[] = [];
  const turns: TurnIndex[] = [];
  let phase = "";
  let lastAssistant: SessionMessage | null = null;
  const openCalls: { id: string; tool: string }[] = [];
  const close = () => {
    const t = turns[turns.length - 1];
    if (t) t.lastMessageIndex = messages.length - 1;
  };
  for (const s of steps) {
    if (s.phase !== phase) {
      close();
      phase = s.phase;
      lastAssistant = null;
      turns.push({ turnId: `p_${phase}`, firstMessageIndex: messages.length, lastMessageIndex: messages.length, questionPreview: phaseLabel(phase), ts: s.at, stepCount: 0, errorCount: 0, hasFinalReply: false, aborted: false });
      messages.push({ role: "user", ts: s.at, blocks: [{ type: "text", text: phaseLabel(phase) }] });
    }
    const payload = (s.payload ?? {}) as Record<string, unknown>;
    if (s.kind === "thought") {
      const text = typeof payload.text === "string" && payload.text.trim() ? payload.text : s.summary;
      const blocks: SessionBlock[] = [];
      if (typeof payload.reasoning === "string" && payload.reasoning) blocks.push({ type: "thinking", text: payload.reasoning } as SessionBlock);
      blocks.push({ type: "text", text });
      lastAssistant = { role: "assistant", ts: s.at, blocks, meta: { inputTokens: Number(payload.tokensIn) || undefined, outputTokens: Number(payload.tokensOut) || undefined } };
      messages.push(lastAssistant);
      turns[turns.length - 1].stepCount += 1;
    } else if (s.kind === "tool_call") {
      if (!lastAssistant) {
        lastAssistant = { role: "assistant", ts: s.at, blocks: [] };
        messages.push(lastAssistant);
      }
      const id = `c${s.seq}`;
      const input = JSON.stringify(s.payload ?? {}, null, 2);
      lastAssistant.blocks!.push({ type: "tool_call", id, rawName: s.tool ?? "tool", kind: "other", title: s.summary, inputPreview: input, inputTotalLen: input.length });
      openCalls.push({ id, tool: s.tool ?? "" });
    } else if (s.kind === "tool_result") {
      const i = openCalls.findIndex((c) => c.tool === (s.tool ?? ""));
      const callId = i >= 0 ? openCalls.splice(i, 1)[0].id : "";
      const body = typeof s.payload === "string" ? s.payload : JSON.stringify(s.payload ?? s.summary, null, 2);
      const error = isToolError(s.summary, s.payload);
      messages.push({ role: "tool", ts: s.at, blocks: [{ type: "tool_result", callId, status: error ? "error" : "success", preview: `${s.summary}\n\n${body}`, totalLen: body.length, lineCount: body.split("\n").length, truncated: false }] });
      if (error) turns[turns.length - 1].errorCount += 1;
      lastAssistant = null;
    } else {
      messages.push({ role: "system", ts: s.at, blocks: [{ type: "text", text: s.summary }] });
      lastAssistant = null;
    }
  }
  close();
  return { messages, turns };
}

type RunView = "chat" | "trajectory";
const RUN_VIEW_KEY = "mnemo.dream.runView";

const usePhaseLabel = () => {
  const { t } = useTranslation();
  return (p: string) => (p === "done" ? t("brain.dream.phases.done") : `${t("brain.dream.phaseN", { n: PHASES.indexOf(p as (typeof PHASES)[number]) + 1 })} · ${t(`brain.dream.phases.${p}`, { defaultValue: p })}`);
};

/** 运行过程：默认对话视图（Markdown，像 AI Agent 对话），可切换为轨迹 */
function RunConversation({ detail, live, header }: { detail: DreamDetail; live: boolean; header?: ReactNode }) {
  const { t } = useTranslation();
  const k = "brain.dream.chat";
  const [view, setViewState] = useState<RunView>(() => (localStorage.getItem(RUN_VIEW_KEY) === "trajectory" ? "trajectory" : "chat"));
  const setView = (v: RunView) => {
    localStorage.setItem(RUN_VIEW_KEY, v);
    setViewState(v);
  };
  const label = usePhaseLabel();
  const counts = useMemo(() => countRounds(detail.steps), [detail.steps]);
  // 本次改过的记忆的标题（核验结论那几行用）
  const titles = useMemo(() => Object.fromEntries(detail.memories.filter((m) => m.title).map((m) => [m.id, m.title as string])), [detail.memories]);
  if (!detail.steps.length) return <Empty title={t("brain.dream.noSteps")} />;
  return (
    <div className="flex h-full min-h-[320px] flex-col">
      <div className="flex min-w-0 items-center gap-2 border-b border-border px-5 py-2">
        {header}
        <span className="shrink-0 text-caption tabular-nums text-fg-3">{t(`${k}.rounds`, counts)}</span>
        <SegmentedControl<RunView>
          size="sm"
          className="ms-auto shrink-0"
          aria-label={t(`${k}.view`)}
          value={view}
          onValueChange={setView}
          items={[
            { value: "chat", label: t(`${k}.viewChat`) },
            { value: "trajectory", label: t(`${k}.viewTrajectory`) },
          ]}
        />
      </div>
      {!!detail.stepsOmitted && <div className="shrink-0 px-5 pt-2 text-caption text-fg-3">{t("brain.dream.stepsOmitted", { count: detail.stepsOmitted })}</div>}
      <div className="min-h-0 flex-1">
        {view === "chat" ? <DreamChat steps={detail.steps} live={live} phaseLabel={label} run={detail.run} titles={titles} /> : <RunTrajectory detail={detail} live={live} />}
      </div>
    </div>
  );
}

function RunTrajectory({ detail, live }: { detail: DreamDetail; live: boolean }) {
  const label = usePhaseLabel();
  const { messages, turns } = useMemo(() => stepsToMessages(detail.steps, label), [detail.steps]); // eslint-disable-line react-hooks/exhaustive-deps
  const session: SessionMeta = useMemo(() => ({ providerId: "mnemo", sessionId: detail.run.dreamId, sourcePath: `dream:${detail.run.dreamId}`, title: detail.run.dreamId }), [detail.run.dreamId]);
  return (
    <div className="flex h-full min-h-[320px] flex-col">
      <TrajectoryView session={session} messages={messages} turnIndex={turns} loading={live} listQuery="" />
    </div>
  );
}

function MemoryChanges({ detail, onMemory }: { detail: DreamDetail; onMemory: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="m-0 text-caption font-semibold text-fg-3">{t(`${k}.memoryChanges`, { count: detail.memories.length })}</h3>
      <div className="overflow-hidden rounded-panel border border-border">
        {detail.memories.map((m) => (
          <button key={m.id} type="button" onClick={() => onMemory(m.id)} className="flex w-full items-center gap-2 border-b border-border px-3 py-1.5 text-start last:border-b-0 hover:bg-subtle">
            <span className="font-mono text-[11px] text-fg-3">{m.id}</span>
            <span className="min-w-0 flex-1 truncate text-body">{m.title ?? "—"}</span>
            {!m.before && <Pill tone="action">{t(`${k}.created`)}</Pill>}
            {m.before && m.after && (
              <span className="flex items-center gap-1 text-caption text-fg-3">
                <VerifyPill v={m.before.verify} />→<VerifyPill v={m.after.verify} />
                {m.before.status !== m.after.status && (
                  <span>
                    {t(`mem.status.${m.before.status}`, { defaultValue: m.before.status })}→{t(`mem.status.${m.after.status}`, { defaultValue: m.after.status })}
                  </span>
                )}
                {Math.abs(m.before.trust - m.after.trust) > 0.001 && <span className="tabular-nums">{Math.round(m.before.trust * 100)}%→{Math.round(m.after.trust * 100)}%</span>}
                {!m.before.archived && m.after.archived && <Pill>{t(`${k}.retired`)}</Pill>}
                {m.after.supersededBy && m.before.status === "active" && <span className="font-mono text-[11px]">{t(`${k}.mergedInto`, { id: m.after.supersededBy })}</span>}
              </span>
            )}
          </button>
        ))}
      </div>
    </section>
  );
}

/** 检索回放（05 第八节）：用最近的真实查询在整理前后各跑一次，看目标记忆还在不在前 5 */
function ReplayResult({ ev, label, onMemory }: { ev: DreamEval; label?: string | null; onMemory: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.dream.replay";
  if (ev.skipped) return <Notice tone="neutral" title={t(`${k}.title`)}>{ev.skipped}</Notice>;
  if (!ev.before) return null;
  const rate = (s?: { hit: number; total: number }) => (s && s.total ? Math.round((s.hit * 100) / s.total) : 0);
  return (
    <Notice tone={ev.worse ? "danger" : "neutral"} title={ev.worse ? t(`${k}.worseTitle`) : t(`${k}.title`)}>
      <div className="flex flex-col gap-1.5">
        <span className="tabular-nums">{ev.after ? t(`${k}.summary`, { label, before: rate(ev.beforeKept ?? ev.before), after: rate(ev.after) }) : t(`${k}.baseline`, { label })}</span>
        {ev.lost.length > 0 && (
          <details className="text-caption">
            <summary className="cursor-pointer select-none">{t(`${k}.lost`, { count: ev.lost.length })}</summary>
            <ul className="m-0 mt-1 flex list-none flex-col gap-0.5 p-0">
              {ev.lost.map((q, i) => (
                <li key={i} className="flex flex-col gap-0.5">
                  <div className="flex items-center gap-2">
                    <span className="min-w-0 flex-1 truncate">“{q.query}”</span>
                    <span className="shrink-0 tabular-nums text-fg-3">{t(`${k}.rank`, { before: q.beforeRank ?? "—" })}</span>
                    <button type="button" className="shrink-0 font-mono text-[11px] text-action-text hover:underline" onClick={() => onMemory(q.memoryId)}>
                      {q.memoryId}
                    </button>
                  </div>
                  {([["beforeTop", q.beforeTop], ["nowTop", q.afterTop]] as const).map(([key, ids]) =>
                    ids?.length ? (
                      <div key={key} className="flex flex-wrap items-center gap-x-1.5 pl-3 text-[11px] text-fg-3">
                        <span>{t(`${k}.${key}`)}</span>
                        {ids.map((id) => (
                          <button key={id} type="button" className="font-mono text-action-text hover:underline" onClick={() => onMemory(id)}>
                            {id}
                          </button>
                        ))}
                      </div>
                    ) : null,
                  )}
                </li>
              ))}
            </ul>
          </details>
        )}
        {ev.questions.some((q) => q.afterVia && q.afterViaKind) && (
          <details className="text-caption">
            <summary className="cursor-pointer select-none">{t("eng.replay.handover", { count: ev.questions.filter((q) => q.afterVia && q.afterViaKind).length })}</summary>
            <ul className="m-0 mt-1 flex list-none flex-col gap-0.5 p-0">
              {ev.questions
                .filter((q) => q.afterVia && q.afterViaKind)
                .map((q, i) => (
                  <li key={i} className="flex items-center gap-2">
                    <span className="min-w-0 flex-1 truncate">“{q.query}”</span>
                    <button type="button" className="shrink-0 text-[11px] text-action-text hover:underline" onClick={() => onMemory(q.afterVia!)}>
                      {t(`eng.replay.via.${q.afterViaKind}`, { id: q.afterVia })}
                    </button>
                    <button type="button" className="shrink-0 font-mono text-[11px] text-fg-3 hover:underline" onClick={() => onMemory(q.memoryId)}>
                      {q.memoryId}
                    </button>
                  </li>
                ))}
            </ul>
          </details>
        )}
        {!!ev.removed?.length && (
          <details className="text-caption">
            <summary className="cursor-pointer select-none">{t(`${k}.removed`, { count: ev.removed.length })}</summary>
            <ul className="m-0 mt-1 flex list-none flex-col gap-0.5 p-0">
              {ev.removed.map((q, i) => (
                <li key={i} className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate">“{q.query}”</span>
                  <span className="shrink-0 text-fg-3">{q.removed}</span>
                  <button type="button" className="shrink-0 font-mono text-[11px] text-action-text hover:underline" onClick={() => onMemory(q.memoryId)}>
                    {q.memoryId}
                  </button>
                </li>
              ))}
            </ul>
          </details>
        )}
        {ev.worse && <span>{t(`${k}.worseHint`)}</span>}
      </div>
    </Notice>
  );
}

function VerifyPill({ v }: { v: string }) {
  const { t } = useTranslation();
  return <Pill tone={v === "fact_mismatch" ? "danger" : v === "verified" ? "success" : "neutral"}>{t(`brain.verify.short.${v}`, { defaultValue: v })}</Pill>;
}

// ─── 历史 ────────────────────────────────────────────────────────────────────

function HistoryView({ onMemory }: { onMemory: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const runs = useQuery({ queryKey: ["brain", "dream", "runs"], queryFn: () => brainApi.dreamRuns(100) });
  const [sel, setSel] = useState<string | null>(null);
  const list = runs.data ?? [];
  const current = sel ?? list[0]?.dreamId ?? null;
  return (
    <div className="flex h-full min-h-0">
      <div className="w-[320px] shrink-0 overflow-y-auto border-e border-border">
        {runs.isLoading && <Loading />}
        {!runs.isLoading && !list.length && <Empty title={t(`${k}.noHistory`)} />}
        {list.map((r) => (
          <button key={r.dreamId} type="button" onClick={() => setSel(r.dreamId)} className={cn("flex w-full flex-col gap-1 border-b border-border px-4 py-2.5 text-start hover:bg-subtle", r.eval?.worse && "border-s-2 border-s-danger", current === r.dreamId && "bg-selected hover:bg-selected")}>
            <span className="flex items-center gap-2">
              <span className="text-body font-medium tabular-nums">{fmtTime(r.startedAt)}</span>
              <span className="flex-1" />
              <RunStatus run={r} />
            </span>
            <span className="flex flex-wrap gap-x-2 text-caption text-fg-3">
              <span>{t(`${k}.trigger.${r.triggerKind}`)}</span>
              {r.metrics && r.metrics.ruleHandled + r.metrics.llmHandled > 0 && (
                <span className="text-success-text tabular-nums">{t(`${k}.brief.zeroToken`, { pct: Math.round((r.metrics.ruleHandled / (r.metrics.ruleHandled + r.metrics.llmHandled)) * 100) })}</span>
              )}
              {r.metrics && r.metrics.llmCalls > 0 && <span className="tabular-nums">{t(`${k}.brief.calls`, { n: r.metrics.llmCalls })}</span>}
              <span>{t(`${k}.brief.checked`, { n: r.memoriesChecked })}</span>
              {r.mismatchesFound > 0 && <span className="text-danger-text">{t(`${k}.brief.mismatches`, { n: r.mismatchesFound })}</span>}
              {r.wikiPagesTouched > 0 && <span>{t(`${k}.brief.wiki`, { n: r.wikiPagesTouched })}</span>}
              {r.proposalsCreated > 0 && <span className="text-warning-text">{t(`${k}.brief.proposals`, { n: r.proposalsCreated })}</span>}
              {r.evalLabel && <span className={cn("tabular-nums", r.eval?.worse && "font-medium text-danger-text")}>{t(`${k}.brief.replay`, { label: r.evalLabel })}</span>}
            </span>
          </button>
        ))}
      </div>
      <div className="min-w-0 flex-1 overflow-y-auto">{current ? <RunDetail key={current} id={current} onMemory={onMemory} /> : null}</div>
    </div>
  );
}

type DetailTab = "changes" | "files" | "trajectory" | "proposals";

function RunDetail({ id, onMemory }: { id: string; onMemory: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "dream", "run", id], queryFn: () => brainApi.dreamRun(id) });
  const [tab, setTab] = useState<DetailTab>("changes");
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  if (q.isLoading) return <Loading />;
  if (q.isError || !q.data) return <div className="p-5"><Notice tone="danger" title={extractErrorMessage(q.error)} /></div>;
  const d = q.data;
  const r = d.run;
  const purged = !!r.backupPurgedAt;
  const canRollback = !purged && ["completed", "failed", "canceled", "paused"].includes(r.status) && (d.memories.length > 0 || d.files.length > 0 || d.proposals.length > 0);
  const rollback = async () => {
    setBusy(true);
    try {
      const res = await brainApi.dreamRollback(id);
      // 运行之后又被改过的条目保留现状，提示一下
      if (res.skipped?.length) toast.warning(res.message);
      else toast.success(res.message);
      void queryClient.invalidateQueries({ queryKey: ["brain"] });
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };
  const duration = r.endedAt ? Math.max(1, Math.round((r.endedAt - r.startedAt) / 1000)) : null;
  return (
    <div className="flex flex-col gap-4 px-5 py-4">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="m-0 font-mono text-body font-semibold">{r.dreamId}</h2>
        <RunStatus run={r} />
        <span className="text-caption text-fg-3">{t(`${k}.trigger.${r.triggerKind}`)} · {r.scopeSpaceId ? t(`${k}.scopeSpace`, { space: r.scopeSpaceId }) : t(`${k}.scopeAll`)}</span>
        <span className="flex-1" />
        {canRollback && (
          <Button size="compact" variant={r.eval?.worse ? "solid" : "neutral"} disabled={busy} onClick={() => setConfirm(true)}>
            <RotateCcw className="h-3.5 w-3.5" />
            {t(`${k}.rollback`)}
          </Button>
        )}
        {purged && (
          <HoverTip content={t(`${k}.backupPurged`, { date: new Date(r.backupPurgedAt!).toLocaleDateString() })}>
            <span>
              <Button size="compact" variant="neutral" disabled>
                <RotateCcw className="h-3.5 w-3.5" />
                {t(`${k}.rollback`)}
              </Button>
            </span>
          </HoverTip>
        )}
      </div>
      <dl className="m-0 grid grid-cols-[max-content_1fr_max-content_1fr] gap-x-4 gap-y-1 text-caption">
        <Meta label={t(`${k}.startedAt`)}>{fmtTime(r.startedAt)}</Meta>
        <Meta label={t(`${k}.duration`)}>{duration ? t(`${k}.seconds`, { n: duration }) : "—"}</Meta>
        <Meta label={t(`${k}.model`)}>{r.model ?? "—"}</Meta>
        <Meta label={t(`${k}.stats.tokens`)}>{`${fmtNum(r.tokensIn)} / ${fmtNum(r.tokensOut)}`}</Meta>
      </dl>
      <RunStats run={r} onOpenConflicts={() => setTab("proposals")} />
      {r.error && <Notice tone={r.status === "paused" ? "warning" : "danger"} title={r.error} />}
      {r.eval && <ReplayResult ev={r.eval} label={r.evalLabel} onMemory={onMemory} />}
      <SegmentedControl<DetailTab>
        size="sm"
        aria-label={t(`${k}.detailAria`)}
        value={tab}
        onValueChange={setTab}
        className="self-start"
        items={[
          { value: "changes", label: t(`${k}.detailTabs.changes`, { count: d.memories.length }) },
          { value: "files", label: t(`${k}.detailTabs.files`, { count: d.files.length }) },
          { value: "trajectory", label: t(`${k}.detailTabs.trajectory`, { count: d.steps.length }) },
          { value: "proposals", label: t(`${k}.detailTabs.proposals`, { count: d.proposals.length }) },
        ]}
      />
      {tab === "changes" && (d.memories.length ? <MemoryChanges detail={d} onMemory={onMemory} /> : <Empty title={t(`${k}.noChanges`)} />)}
      {tab === "files" &&
        (d.files.length ? (
          d.files.map((f) => (
            <section key={f.path} className="flex flex-col gap-1.5">
              <h3 className="m-0 flex items-center gap-2 font-mono text-caption text-fg-2">
                <span className="min-w-0 flex-1 truncate">{f.path}</span>
                {f.created && <Pill tone="action">{t(`${k}.created`)}</Pill>}
              </h3>
              <DiffView lines={f.diff} />
            </section>
          ))
        ) : (
          <Empty title={t(`${k}.noFiles`)} />
        ))}
      {tab === "trajectory" && (
        <div className="h-[560px] overflow-hidden rounded-panel border border-border">
          <RunConversation detail={d} live={false} />
        </div>
      )}
      {tab === "proposals" && <ProposalList status="all" dreamId={id} onOpenMemory={onMemory} />}
      <ConfirmDialog
        isOpen={confirm}
        title={t(`${k}.rollbackTitle`)}
        message={t(`${k}.rollbackBody`, { memories: d.memories.length, files: d.files.length })}
        confirmText={t(`${k}.rollback`)}
        pending={busy}
        onConfirm={() => void rollback()}
        onCancel={() => setConfirm(false)}
      />
    </div>
  );
}

function Meta({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-fg-3">{label}</dt>
      <dd className="m-0 min-w-0 truncate text-fg-1">{children}</dd>
    </>
  );
}

// ─── 立即执行 / 计划配置 ─────────────────────────────────────────────────────

/** 立即执行 / 邀请其他 AI（external）：选范围后开始；邀请生成后在对话框里显示邀请语，复制给对方 */
function StartDialog({ onClose, external }: { onClose: () => void; external?: boolean }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const queryClient = useQueryClient();
  const spaces = useQuery({ queryKey: ["brain", "spaces"], queryFn: brainApi.spaces });
  const [space, setSpace] = useState("_");
  const [busy, setBusy] = useState(false);
  const [invite, setInvite] = useState<string | null>(null);
  const start = async () => {
    setBusy(true);
    try {
      const scope = space === "_" ? null : space;
      if (external) {
        const r = await brainApi.dreamInvite(scope);
        setInvite(r.invite);
        void copyText(r.invite).then(() => toast.success(t(`${k}.invite.copied`)), () => toast.success(t(`${k}.invite.created`)));
        void queryClient.invalidateQueries({ queryKey: ["brain", "dream"] });
        return;
      }
      await brainApi.dreamStart(scope);
      toast.success(t(`${k}.started`));
      void queryClient.invalidateQueries({ queryKey: ["brain", "dream"] });
      onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{external ? t(`${k}.invite.title`) : t(`${k}.runNow`)}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-6 py-2">
          <p className="m-0 text-body text-fg-2">{external ? t(`${k}.invite.desc`) : t(`${k}.runNowDesc`)}</p>
          {invite ? (
            <InviteBox text={invite} />
          ) : (
          <label className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-fg-2">{t(`${k}.scope`)}</span>
            <Select value={space} onValueChange={setSpace}>
              <SelectTrigger aria-label={t(`${k}.scope`)}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="_">{t(`${k}.scopeAll`)}</SelectItem>
                {(spaces.data ?? []).map((s) => (
                  <SelectItem key={s.spaceId} value={s.spaceId}>
                    {s.name}（{t(`${k}.spaceMemories`, { count: s.memories })}）
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </label>
          )}
          <Notice tone="neutral" title={external ? t(`${k}.invite.needMcp`) : t(`${k}.safety`)} />
        </div>
        <DialogFooter>
          {invite ? (
            <Button size="compact" variant="solid" onClick={onClose}>
              {t(`${k}.invite.done`)}
            </Button>
          ) : (
            <>
              <Button size="compact" variant="neutral" onClick={onClose}>
                {t("mem.models.cancel")}
              </Button>
              <Button size="compact" variant="solid" disabled={busy} onClick={() => void start()}>
                {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : external ? <UserPlus className="h-3.5 w-3.5" /> : <Sparkles className="h-3.5 w-3.5" />}
                {external ? t(`${k}.invite.create`) : t(`${k}.start`)}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** 邀请语：只读文本 + 复制 */
function InviteBox({ text }: { text: string }) {
  const { t } = useTranslation();
  const k = "brain.dream.invite";
  return (
    <div className="flex flex-col gap-2">
      <div className="select-all rounded-control border border-border bg-subtle px-3 py-2 text-body text-fg-1">{text}</div>
      <div className="flex items-center gap-2">
        <Button size="compact" variant="neutral" onClick={() => void copyText(text).then(() => toast.success(t(`${k}.copied`)))}>
          <Copy className="h-3.5 w-3.5" />
          {t(`${k}.copy`)}
        </Button>
        <span className="min-w-0 flex-1 text-caption text-fg-3">{t(`${k}.again`)}</span>
      </div>
    </div>
  );
}


/** 外部 AI 的运行：在等它交第几轮、它上次什么时候来过，随时可以再复制邀请语 */
function ExternalStrip({ ext, paused }: { ext: NonNullable<DreamStatus["external"]>; paused: boolean }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const mb = ext.mailbox;
  const seen = Math.max(mb?.answeredAt ?? 0, mb?.fetchedAt ?? 0) || null;
  const ago = (ms: number) => {
    const sec = Math.max(0, Math.round((Date.now() - ms) / 1000));
    return sec < 60 ? t(`${k}.invite.ago.s`, { n: sec }) : sec < 3600 ? t(`${k}.invite.ago.m`, { n: Math.round(sec / 60) }) : t(`${k}.invite.ago.h`, { n: Math.round(sec / 3600) });
  };
  return (
    <div className="flex min-w-0 items-center gap-2 border-b border-border bg-action-soft/40 px-5 py-1.5 text-caption">
      <UserPlus className="h-3.5 w-3.5 shrink-0 text-action-text" />
      <span className="shrink-0 font-medium text-fg-1">{t(`${k}.trigger.external`)}</span>
      {mb?.mode && <Pill tone={mb.mode === "batch_json" ? "success" : "neutral"}>{t(`${k}.externalMode.${mb.mode}`)}</Pill>}
      {mb?.waiting && !paused && (
        <span className="flex min-w-0 items-center gap-1 truncate text-fg-2">
          <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
          {mb.fetchedAt ? t(`${k}.chat.waitingExternal`, { turn: mb.turn }) : t(`${k}.chat.waitingExternalNever`, { turn: mb.turn })}
        </span>
      )}
      {paused && <span className="truncate text-warning-text">{t(`${k}.invite.resumeHint`)}</span>}
      {seen && <span className="shrink-0 text-fg-3">{t(`${k}.chat.externalSeen`, { agent: mb?.agent ?? "AI", ago: ago(seen) })}</span>}
      <Button size="compact" variant="neutral" className="ms-auto shrink-0" onClick={() => void copyText(ext.invite).then(() => toast.success(t(`${k}.invite.copied`)))}>
        <Copy className="h-3.5 w-3.5" />
        {t(`${k}.invite.copy`)}
      </Button>
    </div>
  );
}

/** 1 = 周一 … 7 = 周日；空 = 每天 */
const WEEKDAYS = [1, 2, 3, 4, 5, 6, 7];

function ScheduleDialog({ current, onClose }: { current: DreamSettings; onClose: () => void }) {
  const { t } = useTranslation();
  const k = "brain.dream";
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const providers = useProviders();
  const [d, setD] = useState<DreamSettings>(current);
  const [busy, setBusy] = useState(false);
  const [forgetting, setForgetting] = useState(false);
  const set = (patch: Partial<DreamSettings>) => setD((x) => ({ ...x, ...patch }));
  const wd = t(`${k}.weekdayShort`, { returnObjects: true }) as string[];
  const save = async () => {
    setBusy(true);
    try {
      await update({ dream: d });
      toast.success(t(`${k}.scheduleSaved`));
      void queryClient.invalidateQueries({ queryKey: ["brain", "dream"] });
      onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const row = (label: string, help: string | null, control: ReactNode) => (
    <div className="flex items-center gap-3 border-b border-border py-2.5 last:border-b-0">
      <div className="min-w-0 flex-1">
        <div className="text-body">{label}</div>
        {help && <div className="text-caption text-fg-3">{help}</div>}
      </div>
      <div className="shrink-0">{control}</div>
    </div>
  );
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[620px]">
        <DialogHeader className="border-b border-border pb-3">
          <DialogTitle className="flex items-center gap-2">
            <Settings2 className="h-4 w-4" />
            {t(`${k}.schedule`)}
          </DialogTitle>
        </DialogHeader>
        <div className="flex max-h-[70vh] flex-col overflow-y-auto px-6 py-2">
          {row(t(`${k}.cfg.enabled`), t(`${k}.cfg.enabledHelp`), <Switch aria-label={t(`${k}.cfg.enabled`)} checked={d.enabled} onCheckedChange={(v) => set({ enabled: v })} />)}
          {row(
            t(`${k}.cfg.autoHygiene`),
            t(`${k}.cfg.autoHygieneHelp`),
            <Switch
              aria-label={t(`${k}.cfg.autoHygiene`)}
              checked={memory?.autoHygiene ?? true}
              onCheckedChange={(v) =>
                void update({ autoHygiene: v })
                  .then(() => queryClient.invalidateQueries({ queryKey: ["memory", "hygiene"] }))
                  .catch((e) => toast.error(extractErrorMessage(e)))
              }
            />,
          )}
          {row(t("eng.forget.title"), t("eng.forget.enabledHelp"), <ForgettingSummary onConfigure={() => setForgetting(true)} />)}
          {row(
            t(`${k}.cfg.model`),
            t(`${k}.cfg.modelHelp`),
            <ModelSelect ariaLabel={t(`${k}.cfg.model`)} providers={providers.data ?? []} value={memory?.dreamModel} onChange={(v) => void update({ dreamModel: v }).catch((e) => toast.error(extractErrorMessage(e)))} placeholder={t("mem.models.sameAsSummary")} allowEmpty />,
          )}
          {row(t(`${k}.cfg.allDay`), t(`${k}.cfg.allDayHelp`), <Switch aria-label={t(`${k}.cfg.allDay`)} checked={d.allDay} onCheckedChange={(v) => set({ allDay: v })} />)}
          {!d.allDay &&
            row(
              t(`${k}.cfg.window`),
              t(`${k}.cfg.windowHelp`),
              <span className="flex items-center gap-1.5">
                <Input type="time" aria-label={t(`${k}.cfg.windowStart`)} className="w-[110px]" value={d.windowStart} onChange={(e) => set({ windowStart: e.target.value })} />
                <span className="text-fg-3">–</span>
                <Input type="time" aria-label={t(`${k}.cfg.windowEnd`)} className="w-[110px]" value={d.windowEnd} onChange={(e) => set({ windowEnd: e.target.value })} />
              </span>,
            )}
          {row(
            t(`${k}.cfg.weekdays`),
            null,
            <span className="flex gap-1" role="group" aria-label={t(`${k}.cfg.weekdays`)}>
              {WEEKDAYS.map((w, i) => {
                const all = d.weekdays.length === 0;
                const on = all || d.weekdays.includes(w);
                const base = all ? WEEKDAYS : d.weekdays;
                return (
                  <button
                    key={w}
                    type="button"
                    aria-pressed={on}
                    onClick={() => {
                      const next = on ? base.filter((x) => x !== w) : [...base, w].sort((a, b) => a - b);
                      set({ weekdays: next.length === WEEKDAYS.length ? [] : next });
                    }}
                    className={cn("h-7 w-7 rounded-control border text-caption", on ? "border-action bg-action/10 text-action-text" : "border-border text-fg-3 hover:bg-subtle")}
                  >
                    {wd[i]}
                  </button>
                );
              })}
            </span>,
          )}
          {row(t(`${k}.cfg.idle`), t(`${k}.cfg.idleHelp`), <NumberBox value={d.idleMinutes} min={0} max={240} unit={t(`${k}.minutes`)} onCommit={(v) => set({ idleMinutes: v ?? 20 })} />)}
          {row(t(`${k}.cfg.quiet`), t(`${k}.cfg.quietHelp`), <NumberBox value={d.quietMinutes} min={0} max={240} unit={t(`${k}.minutes`)} onCommit={(v) => set({ quietMinutes: v ?? 15 })} />)}
          {row(
            t(`${k}.cfg.minIntervalHours`),
            t(`${k}.cfg.minIntervalHoursHelp`),
            <NumberBox value={d.minIntervalHours ?? 12} min={0} max={720} unit={(d.minIntervalHours ?? 12) ? t(`${k}.hours`) : t(`${k}.unlimited`)} onCommit={(v) => set({ minIntervalHours: v ?? 0 })} />,
          )}
          {row(t(`${k}.cfg.minChanges`), t(`${k}.cfg.minChangesHelp`), <NumberBox value={d.minChanges} min={1} max={1000} unit={t(`${k}.items`)} onCommit={(v) => set({ minChanges: v ?? 8 })} />)}
          {row(t(`${k}.cfg.minDirty`), t(`${k}.cfg.minDirtyHelp`), <NumberBox value={d.minDirty ?? 3} min={1} max={500} unit={t(`${k}.items`)} onCommit={(v) => set({ minDirty: v ?? 3 })} />)}
          {row(t(`${k}.cfg.acOnly`), t(`${k}.cfg.acOnlyHelp`), <Switch aria-label={t(`${k}.cfg.acOnly`)} checked={d.acOnly} onCheckedChange={(v) => set({ acOnly: v })} />)}
          {row(
            t(`${k}.cfg.maxCalls`),
            t(`${k}.cfg.maxCallsHelp`),
            <NumberBox value={d.maxCalls ? d.maxCalls : null} min={5} max={10000} unit={d.maxCalls ? t(`${k}.calls`) : t(`${k}.unlimited`)} onCommit={(v) => set({ maxCalls: v ?? 0 })} />,
          )}
          {row(
            t(`${k}.cfg.autoCodeVerify`),
            t(`${k}.cfg.autoCodeVerifyHelp`),
            <Switch aria-label={t(`${k}.cfg.autoCodeVerify`)} checked={d.autoCodeVerify ?? false} onCheckedChange={(v) => set({ autoCodeVerify: v })} />,
          )}
          {d.autoCodeVerify && (
            <>
              {row(t(`${k}.cfg.roundsPerMemory`), t(`${k}.cfg.roundsPerMemoryHelp`), <NumberBox value={d.roundsPerMemory} min={1} max={20} unit={t(`${k}.rounds`)} onCommit={(v) => set({ roundsPerMemory: v ?? 4 })} />)}
              {row(
                t(`${k}.cfg.verifyRecentDays`),
                t(`${k}.cfg.verifyRecentDaysHelp`),
                <NumberBox value={d.verifyRecentDays ? d.verifyRecentDays : null} min={1} max={3650} unit={d.verifyRecentDays ? t(`${k}.days`) : t(`${k}.allDays`)} onCommit={(v) => set({ verifyRecentDays: v ?? 0 })} />,
              )}
              {row(
                t(`${k}.cfg.maxRounds`),
                t(`${k}.cfg.maxRoundsHelp`),
                <NumberBox value={d.maxRounds ? d.maxRounds : null} min={20} max={100000} unit={d.maxRounds ? t(`${k}.rounds`) : t(`${k}.unlimited`)} onCommit={(v) => set({ maxRounds: v ?? 0 })} />,
              )}
              {row(t(`${k}.cfg.maxSessions`), t(`${k}.cfg.maxSessionsHelp`), <NumberBox value={d.maxSessions} min={1} max={100} unit={t(`${k}.items`)} onCommit={(v) => set({ maxSessions: v ?? 30 })} />)}
            </>
          )}
        </div>
        <DialogFooter className="border-t border-border">
          <Button size="compact" variant="neutral" onClick={onClose}>
            {t("mem.models.cancel")}
          </Button>
          <Button size="compact" variant="solid" disabled={busy} onClick={() => void save()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.saveSchedule`)}
          </Button>
        </DialogFooter>
      </DialogContent>
      {forgetting && <ForgettingDialog onClose={() => setForgetting(false)} />}
    </Dialog>
  );
}
