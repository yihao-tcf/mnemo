// 连接器中心 → 生命周期钩子：各 Agent 的召回 hook 开关与自检（HookSettings）；设置 → 记忆 → 自动召回：参数与记录（MemoryRecallSettings）。
// 每日笔记整理的设置在笔记日历右上角「整理设置」（components/daily/OrganizeDialog.tsx）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, CheckCircle2, ChevronRight, CircleAlert, Info, Loader2, RotateCw, Stethoscope } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { NumberBox } from "@/components/models/ModelSettings";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { Switch } from "@/components/ui/switch";
import type { AppId } from "@/lib/api";
import { memoriesApi, type CheckLevel, type HookCheck, type HookStatus } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

/** 能汇总的 Agent（和会话记录支持的一致） */
export const SUMMARY_AGENTS = ["claude", "codex", "opencode", "openclaw", "hermes", "qoder", "qoder_cn", "workbuddy", "qwenwork", "kimi", "qwen", "cursor", "copilot", "kiro", "pi", "mcode", "octop", "dsh", "agy", "zcode"];
/** 会话记录里没有、但生命周期钩子 / 使用说明要显示的 Agent */
const EXTRA_AGENT_NAMES: Record<string, string> = {
  gemini: "Gemini CLI",
  cursor: "Cursor",
  windsurf: "Windsurf",
  codebuddy: "CodeBuddy Code",
  qwen: "Qwen Code",
  droid: "Factory Droid",
  iflow: "iFlow CLI",
  trae: "Trae",
  trae_cn: "Trae CN",
  kimi: "Kimi Code",
  kiro: "Kiro",
  cline: "Cline",
  copilot: "Copilot CLI",
};
export const agentLabel = (id?: string | null) => (id ? ((APP_DISPLAY_NAME as Record<string, string>)[id] ?? EXTRA_AGENT_NAMES[id] ?? id) : "");

export const STATUS_KEY = ["memory", "status"] as const;

const fmtTime = (ms?: number | null) => (ms ? new Date(ms).toLocaleString() : "");

const LEVEL_ICON: Record<CheckLevel, { Icon: typeof Info; cls: string }> = {
  ok: { Icon: CheckCircle2, cls: "text-success-text" },
  warn: { Icon: AlertTriangle, cls: "text-warning-text" },
  error: { Icon: CircleAlert, cls: "text-danger-text" },
  info: { Icon: Info, cls: "text-fg-2" },
};

/** 「还没有安装」只是状态，不算问题：显示成普通提示 */
const stepLevel = (s: HookCheck["steps"][number]): CheckLevel => (s.key === "installed" && s.level === "error" ? "info" : s.level);

/** 一次检查的结论：整体级别 + 提醒 / 问题条数（行内小标签和顶部汇总用）；没装但其他都正常时是 info（可以安装） */
function checkSummary(c: HookCheck) {
  const levels = c.steps.map(stepLevel);
  const warn = levels.filter((l) => l === "warn").length;
  const error = levels.filter((l) => l === "error").length;
  const notInstalled = c.steps.some((s) => s.key === "installed" && s.level === "error");
  const level: CheckLevel = error ? "error" : warn ? "warn" : notInstalled ? "info" : "ok";
  return { level, warn, error };
}

/** 安装状态的文字和配色 */
function hookState(h: HookStatus, t: (key: string) => string) {
  const k = "mem.settings";
  if (!h.detected && !h.installed) return { text: t(`${k}.agentNotDetected`), cls: "bg-subtle text-fg-3" };
  if (!h.installed) return { text: t(`${k}.notInstalled`), cls: "bg-subtle text-fg-2" };
  if (!h.upToDate) return { text: t(`${k}.outdated`), cls: "bg-warning-soft text-warning-text" };
  return { text: t(`${k}.installed`), cls: "bg-success-soft text-success-text" };
}

function StateBadge({ h }: { h: HookStatus }) {
  const { t } = useTranslation();
  const state = hookState(h, t);
  return <span className={cn("shrink-0 rounded-[4px] px-1.5 text-[11px] font-normal leading-[18px]", state.cls)}>{state.text}</span>;
}

/** 行内的检查结论：点开看详情 */
function CheckChip({ c, onOpen }: { c: HookCheck; onOpen: () => void }) {
  const { t } = useTranslation();
  const k = "mem.settings";
  const { level, warn, error } = checkSummary(c);
  const { Icon, cls } = LEVEL_ICON[level];
  const text = error
    ? t(`${k}.checkError`, { count: error })
    : warn
      ? t(`${k}.checkWarn`, { count: warn })
      : level === "info"
        ? t(`${k}.checkReady`)
        : t(`${k}.checkOk`);
  return (
    <HoverTip content={t(`${k}.viewCheck`)}>
      <button
        type="button"
        onClick={onOpen}
        className="flex shrink-0 items-center gap-1 rounded-[4px] px-1 text-[11px] font-normal leading-[18px] text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1"
      >
        <Icon className={cn("h-3 w-3", cls)} strokeWidth={2} />
        {text}
      </button>
    </HoverTip>
  );
}

/** 事件名（短写在行里，完整说明在弹窗里） */
function eventsText(h: HookStatus, t: (key: string, o?: Record<string, unknown>) => string) {
  const k = "mem.settings";
  const { start, prompt } = h.events ?? {};
  if (start && prompt) return t(`${k}.events`, { start, prompt });
  if (prompt) return t(`${k}.eventsPromptOnly`, { prompt });
  if (start) return t(`${k}.eventsStartOnly`, { start });
  return "";
}

/** 连接器中心 → 生命周期钩子：每个 Agent 一行（状态、检查结论、开关），检查详情在弹窗里，本机没有的 Agent 收起 */
export function HookSettings() {
  const { t } = useTranslation();
  const k = "mem.settings";
  const queryClient = useQueryClient();
  const hooks = useQuery({ queryKey: ["memory", "hooks"], queryFn: memoriesApi.hooks });
  const [checks, setChecks] = useState<Record<string, HookCheck>>({});
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [detail, setDetail] = useState<string | null>(null);
  const [showHidden, setShowHidden] = useState(false);
  const [batch, setBatch] = useState<{ total: number; done: number } | null>(null);

  const check = async (agent: string) => {
    setBusy((b) => ({ ...b, [agent]: true }));
    try {
      const c = await memoriesApi.checkHook(agent);
      setChecks((x) => ({ ...x, [agent]: c }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy((b) => ({ ...b, [agent]: false }));
      void queryClient.invalidateQueries({ queryKey: ["memory", "recallLogs"] });
    }
  };

  const toggle = async (h: HookStatus, on: boolean) => {
    setBusy((b) => ({ ...b, [h.agent]: true }));
    try {
      if (on) {
        await memoriesApi.installHook(h.agent);
        toast.success(t(`${k}.installOk`, { path: h.configPath ?? "" }));
        if (h.agent === "codex") toast.info(t(`${k}.codexTrust`));
        else toast.info(t(`${k}.restartHint`, { name: agentLabel(h.agent) }));
      } else {
        await memoriesApi.uninstallHook(h.agent);
        toast.success(t(`${k}.uninstallOk`));
      }
      await hooks.refetch();
      setBusy((b) => ({ ...b, [h.agent]: false }));
      await check(h.agent);
    } catch (e) {
      toast.error(extractErrorMessage(e));
      setBusy((b) => ({ ...b, [h.agent]: false }));
    }
  };

  const all = [...(hooks.data ?? [])];
  const shown = all
    .filter((h) => h.detected || h.installed)
    .sort((a, b) => Number(b.installed) - Number(a.installed));
  const hidden = all.filter((h) => !h.detected && !h.installed);

  /** 全部检查：只查本机有的 Agent，结论显示成每行的小标签，不展开 */
  const checkAll = async () => {
    setBatch({ total: shown.length, done: 0 });
    await Promise.all(
      shown.map((h) => check(h.agent).finally(() => setBatch((b) => (b ? { ...b, done: b.done + 1 } : b)))),
    );
    setBatch(null);
  };

  const installed = shown.filter((h) => h.installed && h.upToDate).length;
  const outdated = shown.filter((h) => h.installed && !h.upToDate).length;
  const checked = shown.map((h) => checks[h.agent]).filter(Boolean).map(checkSummary);
  const detailHook = detail ? all.find((h) => h.agent === detail) : undefined;

  const renderRow = (h: HookStatus) => {
    const c = checks[h.agent];
    const last = h.lastTriggered;
    const events = eventsText(h, t);
    return (
      <SettingsRow
        key={h.agent}
        label={
          <span className="flex min-w-0 items-center gap-2">
            {h.agent in APP_DISPLAY_NAME && <AppGlyph app={h.agent as AppId} size={14} />}
            <span className="truncate">{agentLabel(h.agent)}</span>
            <StateBadge h={h} />
            {c && !busy[h.agent] && <CheckChip c={c} onOpen={() => setDetail(h.agent)} />}
          </span>
        }
        description={
          <HoverTip content={h.configPath ? <span className="break-all font-mono text-[11px]">{h.configPath}</span> : events} side="bottom">
            <span className="block truncate">
              {[events, last ? t(`${k}.lastTriggered`, { time: fmtTime(last.createdAt) }) : t(`${k}.neverTriggered`)].filter(Boolean).join(" · ")}
            </span>
          </HoverTip>
        }
        control={
          <>
            <HoverTip content={t(`${k}.check`)}>
              <Button
                size="compact"
                variant="ghost"
                aria-label={`${agentLabel(h.agent)} · ${t(`${k}.check`)}`}
                disabled={busy[h.agent]}
                onClick={() => {
                  setDetail(h.agent);
                  void check(h.agent);
                }}
              >
                {busy[h.agent] ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Stethoscope className="h-3.5 w-3.5" />}
              </Button>
            </HoverTip>
            <HoverTip content={t("brain.connectors.recallHookTip")}>
              <span className="flex items-center gap-1.5 text-caption text-fg-2">
                {t("brain.connectors.recallHook")}
                <Switch checked={h.installed} disabled={busy[h.agent] || (!h.detected && !h.installed)} onCheckedChange={(v) => void toggle(h, v)} aria-label={`${agentLabel(h.agent)} · ${t("brain.connectors.recallHook")}`} />
              </span>
            </HoverTip>
          </>
        }
      />
    );
  };

  return (
    <>
      <SettingsBlock
        title={t(`${k}.recall`)}
        help={{ title: t(`${k}.recall`), body: <span className="flex flex-col gap-2"><span>{t(`${k}.recallDesc`)}</span><span>{t(`${k}.recallUnsupported`)}</span></span> }}
        actions={
          <Button size="compact" variant="neutral" disabled={!!batch || !shown.length} onClick={() => void checkAll()}>
            {batch ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Stethoscope className="h-3.5 w-3.5" />}
            {batch ? t(`${k}.checkProgress`, { done: batch.done, total: batch.total }) : t(`${k}.checkAll`)}
          </Button>
        }
      >
        {hooks.isError && <Notice tone="danger" title={extractErrorMessage(hooks.error)} />}
        {!!shown.length && (
          <div className="-mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-caption text-fg-2">
            <span>{t(`${k}.hookSummary`, { installed, outdated, off: shown.length - installed - outdated })}</span>
            {checked.length > 0 && (
              <span className="flex items-center gap-2">
                <span className="text-fg-3">·</span>
                {(["ok", "info", "warn", "error"] as const).map((level) => {
                  const n = checked.filter((c) => c.level === level).length;
                  if (!n) return null;
                  const { Icon, cls } = LEVEL_ICON[level];
                  return (
                    <span key={level} className="flex items-center gap-1">
                      <Icon className={cn("h-3.5 w-3.5", cls)} strokeWidth={1.8} />
                      {t(`${k}.checkCount.${level}`, { count: n })}
                    </span>
                  );
                })}
              </span>
            )}
          </div>
        )}
        <SettingsCard>
          {shown.map(renderRow)}
          {hooks.isLoading && (
            <div className="flex justify-center py-6">
              <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
            </div>
          )}
        </SettingsCard>
        {hidden.length > 0 && (
          <>
            <button
              type="button"
              className="flex items-center gap-1.5 self-start px-1 text-left text-caption text-fg-3 hover:text-fg-1"
              aria-expanded={showHidden}
              onClick={() => setShowHidden((v) => !v)}
            >
              <ChevronRight className={cn("h-3.5 w-3.5 shrink-0 transition-transform", showHidden && "rotate-90")} />
              {t("mnemo.settings.notDetected", { count: hidden.length, names: hidden.map((h) => agentLabel(h.agent)).join("、") })}
            </button>
            {showHidden && <SettingsCard>{hidden.map(renderRow)}</SettingsCard>}
          </>
        )}
      </SettingsBlock>
      {detailHook && (
        <HookCheckDialog
          hook={detailHook}
          check={checks[detailHook.agent]}
          busy={!!busy[detailHook.agent]}
          onRecheck={() => void check(detailHook.agent)}
          onClose={() => setDetail(null)}
        />
      )}
    </>
  );
}

/** 一个 Agent 的检查详情：状态、事件、配置文件、最近触发 + 逐项结果 */
export function HookCheckDialog({
  hook: h,
  check: c,
  busy,
  onRecheck,
  onClose,
}: {
  hook: HookStatus;
  check?: HookCheck;
  busy: boolean;
  onRecheck: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const k = "mem.settings";
  const last = h.lastTriggered;
  const meta: [string, ReactNode][] = [
    [t(`${k}.hookEvents`), eventsText(h, t) || "—"],
    [t(`${k}.hookConfig`), h.configPath ? <span className="break-all font-mono text-[12px]">{h.configPath}</span> : "—"],
    [t(`${k}.hookLast`), last ? fmtTime(last.createdAt) : t(`${k}.neverTriggered`)],
  ];
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[560px]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {h.agent in APP_DISPLAY_NAME && <AppGlyph app={h.agent as AppId} size={16} />}
            {t(`${k}.checkTitle`, { name: agentLabel(h.agent) })}
            <StateBadge h={h} />
          </DialogTitle>
        </DialogHeader>
        <div className="flex max-h-[60vh] flex-col gap-3 overflow-y-auto px-6 py-2">
          <dl className="m-0 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 rounded-panel bg-subtle px-3 py-2.5 text-caption">
            {meta.map(([label, value]) => (
              <div key={label} className="contents">
                <dt className="text-fg-3">{label}</dt>
                <dd className="m-0 min-w-0 text-fg-1">{value}</dd>
              </div>
            ))}
          </dl>
          {busy && !c ? (
            <div className="flex items-center justify-center gap-2 py-8 text-caption text-fg-2">
              <Loader2 className="h-4 w-4 animate-spin" />
              {t(`${k}.checking`)}
            </div>
          ) : c ? (
            <ul className={cn("m-0 flex list-none flex-col gap-2.5 p-0 transition-opacity", busy && "opacity-50")}>
              {c.steps.map((s) => {
                const { Icon, cls } = LEVEL_ICON[stepLevel(s)];
                return (
                  <li key={s.key} className="flex items-start gap-2">
                    <Icon className={cn("mt-0.5 h-3.5 w-3.5 shrink-0", cls)} strokeWidth={1.8} />
                    <div className="min-w-0 flex-1">
                      <div className="text-body text-fg-1">{s.title}</div>
                      {s.detail && (
                        <div className="mt-0.5 max-h-40 overflow-y-auto whitespace-pre-wrap break-all rounded-[6px] text-caption text-fg-3">{s.detail}</div>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          ) : null}
        </div>
        <DialogFooter>
          <Button size="compact" variant="neutral" disabled={busy} onClick={onRecheck}>
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RotateCw className="h-3.5 w-3.5" />}
            {t(`${k}.recheck`)}
          </Button>
          <Button size="compact" variant="solid" onClick={onClose}>
            {t(`${k}.close`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** 记忆 → 自动召回：召回参数与最近的召回记录（各 Agent 的 hook 开关在「连接器中心 → 生命周期钩子」） */
export function MemoryRecallSettings({ onOpenHooks }: { onOpenHooks?: () => void }) {
  const { t } = useTranslation();
  const k = "mem.settings";
  const { memory, updateRecall } = useMemorySettings();
  const logs = useQuery({ queryKey: ["memory", "recallLogs"], queryFn: () => memoriesApi.recallLogs(undefined, 30) });
  if (!memory) return <Loader2 className="mx-auto my-16 h-6 w-6 animate-spin text-fg-3" />;
  const r = memory.recall;
  const save = (patch: Partial<typeof r>) => void updateRecall(patch).catch((e) => toast.error(extractErrorMessage(e)));
  return (
    <>
      <Notice
        tone="neutral"
        title={t("brain.connectors.hooksMoved")}
        actions={
          onOpenHooks ? (
            <Button size="compact" variant="neutral" onClick={onOpenHooks}>
              {t("brain.connectors.openHooks")}
            </Button>
          ) : undefined
        }
      />
      <SettingsBlock title={t(`${k}.params`)}>
        <SettingsCard>
          <SettingsRow label={t(`${k}.topK`)} control={<NumberBox value={r.topK} min={1} max={10} onCommit={(v) => save({ topK: v ?? 3 })} />} />
          <SettingsRow
            label={t(`${k}.minCoverage`)}
            help={{ title: t(`${k}.minCoverage`), body: t(`${k}.minCoverageHelp`) }}
            control={<NumberBox value={r.minCoverage} min={0} max={1} decimal onCommit={(v) => save({ minCoverage: v ?? 0.34 })} />}
          />
          <SettingsRow
            label={t(`${k}.maxChars`)}
            help={{ title: t(`${k}.maxChars`), body: t(`${k}.maxCharsHelp`) }}
            control={<NumberBox value={r.maxChars} min={200} max={8000} unit="Token" onCommit={(v) => save({ maxChars: v ?? 1200 })} />}
          />
          <SettingsRow
            label={t(`${k}.minPromptChars`)}
            help={{ title: t(`${k}.minPromptChars`), body: t(`${k}.minPromptCharsHelp`) }}
            control={<NumberBox value={r.minPromptChars} min={1} max={100} unit={t("mem.models.chars")} onCommit={(v) => save({ minPromptChars: v ?? 6 })} />}
          />
          <SettingsSwitchRow label={t(`${k}.projectOnly`)} checked={r.projectOnly} onCheckedChange={(v) => save({ projectOnly: v })} />
          <SettingsSwitchRow label={t(`${k}.useVectors`)} help={{ title: t(`${k}.useVectors`), body: t(`${k}.useVectorsHelp`) }} checked={r.useVectors} onCheckedChange={(v) => save({ useVectors: v })} />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.logs`)}>
        <SettingsCard>
          {(logs.data ?? []).length === 0 && <div className="px-4 py-4 text-caption text-fg-3">{logs.isLoading ? "…" : t(`${k}.logsEmpty`)}</div>}
          {(logs.data ?? []).map((l) => {
            const hits = (l.hits as { title?: string }[]).map((h) => (typeof h === "string" ? h : h.title)).filter(Boolean);
            return (
              <div key={l.logId} className="flex items-start gap-3 px-4 py-2.5">
                <span className="w-24 shrink-0 text-caption tabular-nums text-fg-3">{new Date(l.createdAt).toLocaleString(undefined, { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" })}</span>
                <span className="w-20 shrink-0 text-caption text-fg-2">{agentLabel(l.agent)}</span>
                <div className="min-w-0 flex-1">
                  <div className="truncate text-body text-fg-1">{l.prompt}</div>
                  {hits.length > 0 && <div className="truncate text-caption text-fg-3">→ {hits.join(" · ")}</div>}
                </div>
                <span className={cn("shrink-0 rounded-[4px] px-1.5 text-[11px] leading-[18px]", l.status === "ok" || l.status === "start" ? "bg-success-soft text-success-text" : l.status === "error" || l.status === "timeout" ? "bg-danger-soft text-danger-text" : "bg-subtle text-fg-2")}>
                  {t(`${k}.logStatus.${l.status}`, { defaultValue: l.status })}
                  {(l.status === "ok" || l.status === "start") && l.injectedChars ? ` · ${t(`${k}.injected`, { chars: l.injectedChars })}` : ""}
                </span>
              </div>
            );
          })}
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}
