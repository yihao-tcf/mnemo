// 笔记日历右上角「整理设置」：每日笔记的后台整理。
//   每小时把各 Agent 新增的对话整理进当天笔记并提取记忆；更早的会话只在「导入历史会话」时整理一次（可暂停、重启后继续）；
//   Agent 原生记忆同步也在这里。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { History, Loader2, Pause, Play, RefreshCw, SlidersHorizontal, X } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { agentLabel, STATUS_KEY, SUMMARY_AGENTS } from "@/components/memories/MemorySettings";
import { NumberBox, useProviders } from "@/components/models/ModelSettings";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HelpTip } from "@/components/ui/help-tip";
import { Notice } from "@/components/ui/notice";
import { Switch } from "@/components/ui/switch";
import { brainApi } from "@/lib/api/brain";
import { memoriesApi, type ImportJob } from "@/lib/api/memories";
import { useExtraSourceNames } from "@/components/sessions/extraSources";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const K = "brain.daily.organize";
const fmtTime = (ms?: number | null) => (ms ? new Date(ms).toLocaleString() : "");
const fmtNum = (n: number) => (n >= 1_000_000 ? `${(n / 1_000_000).toFixed(1)}M` : n >= 1000 ? `${(n / 1000).toFixed(1)}K` : String(n));

/** 顶栏按钮：整理中转圈，点开弹窗 */
export function OrganizeButton({ onOpenModels }: { onOpenModels: () => void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  // 弹窗开着时每 2 秒刷新；关着时只在整理中刷新（按钮转圈）
  const status = useQuery({ queryKey: STATUS_KEY, queryFn: memoriesApi.status, refetchInterval: (q) => (open ? 2000 : q.state.data?.job.running ? 3000 : false) });
  const running = !!status.data?.job.running;
  return (
    <>
      <Button size="compact" variant="neutral" onClick={() => setOpen(true)}>
        {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <SlidersHorizontal className="h-3.5 w-3.5" />}
        {t(`${K}.button`)}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="flex max-h-[86vh] max-w-[640px] flex-col">
          <DialogHeader className="flex-row items-center justify-between gap-3 pe-4">
            <DialogTitle>{t(`${K}.title`)}</DialogTitle>
            <Button variant="ghost" size="icon-compact" aria-label={t("common.close")} onClick={() => setOpen(false)}>
              <X className="h-4 w-4" />
            </Button>
          </DialogHeader>
          {open && (
            <OrganizeBody
              onOpenModels={() => {
                setOpen(false);
                onOpenModels();
              }}
            />
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}

/** 导入进度：范围、状态、进度条；进行中可暂停，暂停 / 有失败的可继续 */
function ImportProgress({
  job,
  current,
  busy,
  canResume,
  onPause,
  onResume,
}: {
  job: ImportJob;
  current?: string | null;
  busy: string | null;
  canResume: boolean;
  onPause: () => void;
  onResume: () => void;
}) {
  const { t } = useTranslation();
  const pct = job.total ? Math.min(100, Math.round((job.done / job.total) * 100)) : 100;
  const left = Math.max(0, job.total - job.done);
  const running = job.state === "running";
  return (
    <Row
      label={
        <span className="flex items-center gap-2">
          <span className="tabular-nums">{t(`${K}.importJob`, { since: job.since, until: job.until })}</span>
          <span
            className={cn(
              "rounded-[4px] px-1.5 text-caption leading-[18px]",
              running ? "bg-action-soft text-action-text" : job.state === "done" && !left ? "bg-success-soft text-success-text" : "bg-subtle text-fg-2",
            )}
          >
            {t(`${K}.importState.${job.state}`)}
          </span>
        </span>
      }
      detail={
        <span className="flex flex-col gap-1.5">
          <span className="h-1.5 w-full max-w-[360px] overflow-hidden rounded-full bg-subtle" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <span className={cn("block h-full rounded-full transition-[width]", running ? "bg-action" : "bg-fg-3")} style={{ width: `${pct}%` }} />
          </span>
          <span className="tabular-nums">
            {t(`${K}.importProgress`, { done: job.done, total: job.total, pct })}
            {current ? ` · ${t(`${K}.importCurrent`, { date: current })}` : ""}
            {job.state === "done" && job.finishedAt ? ` · ${t(`${K}.importFinished`, { time: fmtTime(job.finishedAt) })}` : ""}
          </span>
          {job.error ? <span className="text-danger-text">{job.error}</span> : running ? <span>{t(`${K}.importResumeHint`)}</span> : null}
        </span>
      }
      control={
        running ? (
          <Button size="compact" variant="neutral" disabled={busy === "pause"} onClick={onPause}>
            <Pause className="h-3.5 w-3.5" />
            {t(`${K}.importPause`)}
          </Button>
        ) : left > 0 ? (
          <Button size="compact" variant="neutral" disabled={!canResume || busy === "resume"} onClick={onResume}>
            {busy === "resume" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
            {t(job.state === "paused" ? `${K}.importResume` : `${K}.importRetry`)}
          </Button>
        ) : null
      }
    />
  );
}

function Section({ title, help, actions, children }: { title: string; help?: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex min-h-7 items-center gap-1.5">
        <h3 className="m-0 text-body font-semibold text-fg-1">{title}</h3>
        {help && <HelpTip title={title}>{help}</HelpTip>}
        {actions && <div className="ms-auto flex items-center gap-2">{actions}</div>}
      </div>
      <div className="divide-y divide-border rounded-panel border border-border bg-surface">{children}</div>
    </section>
  );
}

function Row({ label, detail, control, children }: { label: ReactNode; detail?: ReactNode; control?: ReactNode; children?: ReactNode }) {
  return (
    <div className="px-4 py-3">
      <div className="flex min-h-[28px] items-center gap-4">
        <div className="min-w-0 flex-1">
          <div className="text-body font-medium text-fg-1">{label}</div>
          {detail && <div className="mt-0.5 text-caption text-fg-3">{detail}</div>}
        </div>
        {control && <div className="flex shrink-0 items-center gap-2">{control}</div>}
      </div>
      {children && <div className="mt-2">{children}</div>}
    </div>
  );
}

function OrganizeBody({ onOpenModels }: { onOpenModels: () => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const providers = useProviders();
  const status = useQuery({ queryKey: STATUS_KEY, queryFn: memoriesApi.status });
  const job = status.data?.job;
  const importJob = status.data?.import ?? null;
  const pending = useQuery({ queryKey: ["memory", "pending"], queryFn: brainApi.pending });
  const runs = useQuery({ queryKey: ["memory", "dailyRuns"], queryFn: () => brainApi.recentRuns(8) });
  const [importDays, setImportDays] = useState(7);
  const estimate = useQuery({ queryKey: ["memory", "estimate", importDays], queryFn: () => memoriesApi.estimate(importDays) });
  const [busy, setBusy] = useState<string | null>(null);

  // 整理进度一变，待整理和最近记录跟着刷新（不用退出页面）
  useEffect(() => {
    void queryClient.invalidateQueries({ queryKey: ["memory", "pending"] });
    void queryClient.invalidateQueries({ queryKey: ["memory", "dailyRuns"] });
    void queryClient.invalidateQueries({ queryKey: ["memory", "estimate"] });
    if (job && !job.running) void queryClient.invalidateQueries({ queryKey: ["brain"] });
  }, [job?.running, job?.done, job?.lastRunAt]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!memory) return <Loader2 className="mx-auto my-10 h-5 w-5 animate-spin text-fg-3" />;
  const save = (patch: Parameters<typeof update>[0]) => void update(patch).catch((e) => toast.error(extractErrorMessage(e)));
  const provider = (providers.data ?? []).find((p) => p.id === memory.summaryModel?.providerId);
  const hasModel = !!memory.summaryModel && !!provider?.enabled;
  const modelName = provider ? `${provider.name} · ${provider.models.find((m) => m.id === memory.summaryModel?.modelId)?.displayName ?? memory.summaryModel?.modelId}` : null;
  const stats = status.data?.stats;
  const est = estimate.data;

  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(null);
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
    }
  };

  // 自定义来源和钩子回写的会话也参与整理：跟内置 Agent 一起列出来，改过勾选后不会被悄悄排除
  const extraNames = useExtraSourceNames();
  const allAgents = [...SUMMARY_AGENTS, ...Object.keys(extraNames).filter((id) => !SUMMARY_AGENTS.includes(id))];
  const agentsAll = memory.agents.length === 0;
  const toggleAgent = (id: string, on: boolean) => {
    const cur = agentsAll ? allAgents : memory.agents;
    const next = on ? [...new Set([...cur, id])] : cur.filter((a) => a !== id);
    save({ agents: allAgents.every((a) => next.includes(a)) ? [] : next });
  };

  return (
    <div className="flex min-h-0 flex-col gap-5 overflow-y-auto px-6 pb-6">
      <p className="m-0 text-caption text-fg-2">{t(`${K}.intro`)}</p>
      {!hasModel && (
        <Notice
          tone="warning"
          title={t(`${K}.noModel`)}
          actions={
            <Button size="compact" variant="neutral" onClick={onOpenModels}>
              {t(`${K}.goModels`)}
            </Button>
          }
        />
      )}

      <Section title={t(`${K}.auto`)}>
        <Row
          label={t(`${K}.hourly`)}
          detail={t(`${K}.hourlyDetail`)}
          control={<Switch aria-label={t(`${K}.hourly`)} checked={memory.dailyEnabled} disabled={!hasModel && !memory.dailyEnabled} onCheckedChange={(v) => save({ dailyEnabled: v })} />}
        />
        <Row
          label={t(`${K}.model`)}
          detail={modelName ?? t(`${K}.modelNone`)}
          control={
            <Button size="compact" variant="neutral" onClick={onOpenModels}>
              {t(`${K}.changeModel`)}
            </Button>
          }
        />
        <Row label={t(`${K}.agents`)}>
          <div className="flex flex-wrap gap-x-4 gap-y-2">
            {allAgents.map((id) => (
              <label key={id} className="flex cursor-pointer items-center gap-1.5 text-body">
                <Checkbox checked={agentsAll || memory.agents.includes(id)} onCheckedChange={(v) => toggleAgent(id, v === true)} />
                {extraNames[id] ?? agentLabel(id)}
              </label>
            ))}
          </div>
        </Row>
      </Section>

      <Section
        title={t(`${K}.status`)}
        actions={
          <Button
            size="compact"
            variant="neutral"
            disabled={!hasModel || job?.running || busy === "run"}
            onClick={() =>
              run("run", async () => {
                await memoriesApi.runPending();
                toast.success(t(`${K}.runStarted`));
              })
            }
          >
            {job?.running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
            {t(`${K}.runNow`)}
          </Button>
        }
      >
        <Row
          label={
            job?.running
              ? t(job.trigger === "import" ? `${K}.runningImport` : `${K}.running`, { current: job.current ?? "", done: job.done, total: job.total })
              : t(`${K}.idle`)
          }
          detail={
            <span className="flex flex-col gap-0.5">
              {job?.lastRunAt ? <span>{t(`${K}.last`, { time: fmtTime(job.lastRunAt) })}</span> : null}
              {job?.lastStats ? <span>{t(`${K}.lastStats`, job.lastStats as unknown as Record<string, number>)}</span> : null}
              {job?.lastError ? <span className="text-danger-text">{t(`${K}.lastError`, { error: job.lastError })}</span> : null}
            </span>
          }
        />
        <Row
          label={t(`${K}.pending`)}
          detail={
            pending.data?.length ? (
              <span className="font-mono">{pending.data.map((p) => t(`${K}.pendingItem`, { date: p.date, count: p.segments })).join(" · ")}</span>
            ) : (
              t(`${K}.pendingNone`)
            )
          }
        />
        {(runs.data ?? []).length > 0 && (
          <Row label={t(`${K}.recent`)}>
            <ul className="m-0 flex list-none flex-col gap-1 p-0">
              {(runs.data ?? []).map((r) => (
                <li key={r.runId} className="flex items-center gap-2 text-caption" title={r.error ?? undefined}>
                  <span className="w-[136px] shrink-0 tabular-nums text-fg-3">{fmtTime(r.createdAt)}</span>
                  <span className="w-[80px] shrink-0 tabular-nums text-fg-2">{r.date}</span>
                  <span className="min-w-0 flex-1 truncate text-fg-2">
                    {t("brain.daily.runLine", { trigger: t(`brain.daily.trigger.${r.trigger}`, { defaultValue: r.trigger }), segments: r.segments, topics: r.topics, memories: r.memories })}
                  </span>
                  <span
                    className={cn(
                      "shrink-0 rounded-[4px] px-1.5 leading-[18px]",
                      r.status === "ok" ? "bg-success-soft text-success-text" : r.status === "error" ? "bg-danger-soft text-danger-text" : "bg-subtle text-fg-2",
                    )}
                  >
                    {t(`brain.daily.runStatus.${r.status}`, { defaultValue: r.status })}
                  </span>
                </li>
              ))}
            </ul>
          </Row>
        )}
      </Section>

      <Section title={t(`${K}.import`)} help={t(`${K}.importHelp`)}>
        {importJob && (
          <ImportProgress
            job={importJob}
            current={job?.running && job.trigger === "import" ? job.current : null}
            busy={busy}
            canResume={hasModel && !job?.running}
            onPause={() =>
              run("pause", async () => {
                await memoriesApi.pauseImport();
                toast.success(t(`${K}.importPausing`));
              })
            }
            onResume={() =>
              run("resume", async () => {
                const r = await memoriesApi.resumeImport();
                toast.success(r.segments ? t(`${K}.importResumed`, { count: r.segments }) : t(`${K}.importNothingLeft`));
              })
            }
          />
        )}
        <Row
          label={t(`${K}.importRange`)}
          detail={
            estimate.isLoading ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : estimate.isError ? (
              <span className="text-danger-text">{extractErrorMessage(estimate.error)}</span>
            ) : est && est.calls > 0 ? (
              <span>
                {t(`${K}.importEstimate`, { segments: est.segments, calls: est.calls, input: fmtNum(est.inputTokens), output: fmtNum(est.outputTokens) })}
                {est.cost ? t(`${K}.importCost`, { cost: est.cost.toFixed(2) }) : ""}
              </span>
            ) : (
              t(`${K}.importNone`)
            )
          }
          control={
            <>
              <NumberBox value={importDays} min={1} max={365} unit={t(`${K}.days`)} onCommit={(v) => setImportDays(v ?? 7)} />
              <Button
                size="compact"
                variant="neutral"
                disabled={!hasModel || job?.running || !est || est.calls === 0 || busy === "import"}
                onClick={() =>
                  run("import", async () => {
                    const r = await memoriesApi.importHistory(importDays);
                    toast.success(t(`${K}.importStarted`, { count: r.segments }));
                  })
                }
              >
                <History className="h-3.5 w-3.5" />
                {t(`${K}.importStart`)}
              </Button>
            </>
          }
        />
      </Section>

      <Section title={t(`${K}.native`)} help={t(`${K}.nativeHelp`)}>
        <Row
          label={t(`${K}.nativeStats`)}
          detail={stats ? t(`${K}.nativeBody`, { native: stats.byOwner.agent_native ?? 0, active: stats.active }) : null}
          control={
            <Button
              size="compact"
              variant="neutral"
              disabled={busy === "native"}
              onClick={() =>
                run("native", async () => {
                  const r = await memoriesApi.importNative();
                  toast.success(t(`${K}.nativeDone`, r));
                })
              }
            >
              {busy === "native" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
              {t(`${K}.nativeSync`)}
            </Button>
          }
        />
      </Section>
    </div>
  );
}
