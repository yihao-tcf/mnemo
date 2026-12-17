// 设置 → 连接器中心 → 接入：一键接入（08 第九节）。
// 每个 Agent 一行：接入等级、能不能读会话、四件事（钩子 / MCP / 技能 / 说明）分别开关、近几天的使用统计、装了却从没触发的提醒；
// 行内展开：注入策略、受控推送（OpenClaw / Muse）、待实测 MCP 的可复制配置、宿主自记、写入位置。
// 下面一节是 MCP 服务名、目录范围、接入清单和 mnemo-mcp 位置。写配置都在后端（memory/connector.rs），这里只调接口。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ChevronDown, FolderPlus, Loader2, Plug, X } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Pill, fmtNum, type Tone } from "@/components/brain/common";
import { CodeLine } from "@/components/connectors/ConnectorSettings";
import { HookCheckDialog } from "@/components/memories/MemorySettings";
import { SettingsBlock, SettingsCard, SettingsRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { settingsApi, type AppId } from "@/lib/api";
import { memoriesApi, type ConnectAgentRow, type ConnectOverview, type ConnectParts, type ConnectResult, type HookCheck } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export const CONNECT_KEY = ["memory", "connect"] as const;
const PARTS = ["hook", "mcp", "skill", "guide"] as const;
type Part = (typeof PARTS)[number];
const START_OPTS = ["off", "directory", "recall"] as const;
const LEVEL_TONE: Record<string, Tone> = { A: "success", B: "action", C: "action", D: "neutral", E: "neutral" };
const k = "eng.conn";

/** 接入状态一变，钩子 / 使用说明 / 技能 / 设置几处的缓存一起刷新（设置里的 inject、push、mcpName 是后端改的） */
function useRefreshAll() {
  const queryClient = useQueryClient();
  return (overview?: ConnectOverview) => {
    if (overview) queryClient.setQueryData(CONNECT_KEY, overview);
    else void queryClient.invalidateQueries({ queryKey: CONNECT_KEY });
    for (const key of [["memory", "hooks"], ["memory", "guide"], ["memory", "skill"], ["settings"]]) void queryClient.invalidateQueries({ queryKey: key });
  };
}

/** 一次接入 / 断开里失败的那几件，逐条报出来 */
function reportFailures(r: ConnectResult, t: (key: string, o?: Record<string, unknown>) => string) {
  const failed = Object.entries(r.results).filter(([, x]) => !x.ok);
  for (const [part, x] of failed) toast.error(`${r.name} · ${t(`${k}.partFailed`, { part: t(`${k}.parts.${part}`), error: x.error ?? "" })}`);
  return failed.length;
}

export function OneClickConnect() {
  const { t } = useTranslation();
  const refresh = useRefreshAll();
  const ov = useQuery({ queryKey: CONNECT_KEY, queryFn: memoriesApi.connectOverview });
  const hooks = useQuery({ queryKey: ["memory", "hooks"], queryFn: memoriesApi.hooks });
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const [showMissing, setShowMissing] = useState(false);
  const [allOpen, setAllOpen] = useState(false);
  const [check, setCheck] = useState<{ agent: string; data?: HookCheck; busy: boolean } | null>(null);

  if (ov.isLoading) return <Loader2 className="mx-auto my-10 h-5 w-5 animate-spin text-fg-3" />;
  if (!ov.data) return <p className="text-body text-danger-text">{extractErrorMessage(ov.error)}</p>;
  const d = ov.data;
  const detected = d.agents.filter((a) => a.detected);
  const missing = d.agents.filter((a) => !a.detected);

  const toggle = async (row: ConnectAgentRow, part: Part, on: boolean) => {
    setBusy((b) => ({ ...b, [row.agent]: true }));
    try {
      const r = await memoriesApi.connectAgent(row.agent, { [part]: true }, on);
      refresh(r.overview);
      if (!reportFailures(r.result, t) && on && (part === "hook" || part === "mcp")) {
        toast.info(row.agent === "codex" && part === "hook" ? t("mem.settings.codexTrust") : t(`${k}.restartHint`, { name: row.name }));
      }
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy((b) => ({ ...b, [row.agent]: false }));
    }
  };

  const runCheck = async (agent: string) => {
    setCheck({ agent, busy: true });
    try {
      const data = await memoriesApi.checkHook(agent);
      setCheck({ agent, data, busy: false });
      void hooks.refetch();
    } catch (e) {
      toast.error(extractErrorMessage(e));
      setCheck(null);
    }
  };
  const checkHook = check ? hooks.data?.find((h) => h.agent === check.agent) : undefined;

  const renderRow = (row: ConnectAgentRow) => (
    <AgentRow
      key={row.agent}
      row={row}
      days={d.statsDays}
      busy={!!busy[row.agent]}
      expanded={!!open[row.agent]}
      onExpand={() => setOpen((o) => ({ ...o, [row.agent]: !o[row.agent] }))}
      onToggle={(part, on) => void toggle(row, part, on)}
      onCheck={() => void runCheck(row.agent)}
      onChanged={refresh}
    />
  );

  return (
    <SettingsBlock
      title={t(`${k}.title`)}
      help={{ title: t(`${k}.title`), body: t(`${k}.help`) }}
      actions={
        <Button variant="solid" size="compact" disabled={!detected.length} onClick={() => setAllOpen(true)}>
          <Plug className="h-3.5 w-3.5" />
          {t(`${k}.connectAll`)}
        </Button>
      }
    >
      {!d.binary && <p className="text-caption text-warning-text">{t(`${k}.binaryMissing`)}</p>}
      <SettingsCard>
        {detected.map(renderRow)}
        {missing.length > 0 && (
          <button
            type="button"
            className="flex w-full items-center gap-1.5 px-4 py-2.5 text-start text-caption text-fg-2 hover:bg-subtle hover:text-fg-1"
            aria-expanded={showMissing}
            onClick={() => setShowMissing((v) => !v)}
          >
            <ChevronDown className={cn("h-3.5 w-3.5 transition-transform", !showMissing && "-rotate-90")} />
            {showMissing ? t(`${k}.hideMissing`) : t(`${k}.showMissing`, { count: missing.length })}
          </button>
        )}
        {showMissing && missing.map(renderRow)}
      </SettingsCard>
      {allOpen && (
        <ConnectAllDialog
          count={detected.length}
          onClose={() => setAllOpen(false)}
          onDone={(overview) => {
            refresh(overview);
            setAllOpen(false);
          }}
        />
      )}
      {check && checkHook && (
        <HookCheckDialog hook={checkHook} check={check.data} busy={check.busy} onRecheck={() => void runCheck(check.agent)} onClose={() => setCheck(null)} />
      )}
    </SettingsBlock>
  );
}

function AgentRow({
  row,
  days,
  busy,
  expanded,
  onExpand,
  onToggle,
  onCheck,
  onChanged,
}: {
  row: ConnectAgentRow;
  days: number;
  busy: boolean;
  expanded: boolean;
  onExpand: () => void;
  onToggle: (part: Part, on: boolean) => void;
  onCheck: () => void;
  onChanged: (ov?: ConnectOverview) => void;
}) {
  const { t } = useTranslation();
  const s = row.stats;
  const capture = row.hook.supported && !!row.hook.capture;
  return (
    <SettingsRow
      label={
        <span className="flex min-w-0 flex-wrap items-center gap-2">
          {row.agent in APP_DISPLAY_NAME && <AppGlyph app={row.agent as AppId} size={14} />}
          <span className="truncate">{row.name}</span>
          <HoverTip content={`${t(`${k}.levelTip`)}：${t(`${k}.levelHelp.${row.level}`)}`}>
            <span tabIndex={0}>
              <Pill tone={LEVEL_TONE[row.level] ?? "neutral"}>{t(`${k}.levels.${row.level}`)}</Pill>
            </span>
          </HoverTip>
          {!row.detected && <Pill>{t(`${k}.notDetected`)}</Pill>}
          <Pill tone={row.readable ? "neutral" : "warning"}>{row.readable ? t(`${k}.readable`) : t(`${k}.readableNo`)}</Pill>
          {capture && (
            <HoverTip content={t(row.hook.supported && row.hook.captureReplies ? `${k}.captureTip` : `${k}.captureTipAsksOnly`)} variant="card">
              <span tabIndex={0}>
                <Pill tone="action">{t(`${k}.capture`)}</Pill>
              </span>
            </HoverTip>
          )}
          {busy && <Loader2 className="h-3.5 w-3.5 animate-spin text-fg-3" />}
        </span>
      }
      description={
        <>
        {row.hint && (
          <span className="flex flex-wrap items-center gap-x-2">
            <span className="text-warning-text">{t(`${k}.never`)}</span>
            {row.hook.supported && row.hook.installed && (
              <Button variant="link" className="h-auto p-0 text-caption" onClick={onCheck}>
                {t(`${k}.check`)}
              </Button>
            )}
          </span>
        )}
        {row.active || s.connections || s.failedCalls ? (
          t(`${k}.stats`, { days, starts: s.starts, recalls: s.recalls, chars: fmtNum(s.injectedChars), calls: s.mcpCalls, connections: s.connections, failed: s.failedCalls, writes: s.writes, annotations: s.annotations })
        ) : (row.hook.installed || row.mcp.installed) ? (
          t(`${k}.statsNone`, { days })
        ) : undefined}
        </>
      }
      control={
        <HoverTip content={expanded ? t(`${k}.collapse`) : t(`${k}.expand`)}>
          <Button variant="ghost" size="icon-compact" aria-expanded={expanded} aria-label={`${row.name} · ${expanded ? t(`${k}.collapse`) : t(`${k}.expand`)}`} onClick={onExpand}>
            <ChevronDown className={cn("h-4 w-4 transition-transform", expanded && "rotate-180")} />
          </Button>
        </HoverTip>
      }
    >
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        {PARTS.map((part) => (
          <PartSwitch key={part} row={row} part={part} busy={busy} onToggle={onToggle} />
        ))}
      </div>
      {expanded && <AgentSettings row={row} onChanged={onChanged} />}
    </SettingsRow>
  );
}

/** 四件事之一的开关：不支持的置灰；MCP 待实测的只给复制；路径过期 / 同名冲突打个黄三角 */
function PartSwitch({ row, part, busy, onToggle }: { row: ConnectAgentRow; part: Part; busy: boolean; onToggle: (part: Part, on: boolean) => void }) {
  const { t } = useTranslation();
  const label = t(`${k}.parts.${part}`);
  const p = row[part];
  const pending = part === "mcp" && !!row.mcp.pending;
  const on = !!p.installed;
  const outdated = on && p.upToDate === false;
  const conflict = part === "mcp" && !!row.mcp.conflict;
  const path = p.configPath ?? p.path;
  const tip = (
    <div className="space-y-1">
      <p>{p.supported || pending ? t(`${k}.partsHelp.${part}`) : t(`${k}.unsupported`)}</p>
      {pending && <p className="text-warning-text">{t(`${k}.mcpPendingTip`)}</p>}
      {outdated && <p className="text-warning-text">{t(`${k}.outdatedTip`)}</p>}
      {conflict && <p className="text-warning-text">{t(`${k}.mcpConflict`, { name: row.mcp.name ?? "" })}</p>}
      {part === "mcp" && row.mcp.error && <p className="text-danger-text">{row.mcp.error}</p>}
      {path && <p className="break-all font-mono text-[11px] opacity-80">{path}</p>}
    </div>
  );
  return (
    <HoverTip content={tip} variant="card">
      <label className={cn("inline-flex items-center gap-1.5 text-caption", p.supported ? "text-fg-1" : "text-fg-3")}>
        <Switch size="sm" checked={on} disabled={busy || !p.supported} onCheckedChange={(v) => onToggle(part, v)} aria-label={`${row.name} · ${label}`} />
        {label}
        {pending && <Pill tone="warning">{t(`${k}.pending`)}</Pill>}
        {(outdated || conflict) && <AlertTriangle className="h-3 w-3 text-warning-text" aria-label={outdated ? t(`${k}.outdated`) : t(`${k}.mcpConflict`, { name: row.mcp.name ?? "" })} />}
      </label>
    </HoverTip>
  );
}

function Line({ label, help, children }: { label: string; help?: string; children: ReactNode }) {
  return (
    <div className="flex min-h-7 items-center gap-3">
      <span className="flex flex-1 items-center gap-1 text-body text-fg-1">
        {label}
        {help && <HelpTip title={label}>{help}</HelpTip>}
      </span>
      {children}
    </div>
  );
}

function Section({ title, help, children }: { title: string; help?: string; children: ReactNode }) {
  return (
    <div className="space-y-1.5">
      <div className="flex items-center gap-1 text-caption font-medium text-fg-2">
        {title}
        {help && <HelpTip title={title}>{help}</HelpTip>}
      </div>
      {children}
    </div>
  );
}

/** 行内展开：注入策略、受控推送、待实测 MCP 的配置、宿主自记、写入位置 */
function AgentSettings({ row, onChanged }: { row: ConnectAgentRow; onChanged: (ov?: ConnectOverview) => void }) {
  const { t } = useTranslation();
  const [saving, setSaving] = useState(false);
  const [preview, setPreview] = useState<string[] | null>(null);
  const observer = !row.readable && !(row.hook.supported && row.hook.capture);
  const observerText = useQuery({ queryKey: [...CONNECT_KEY, "observer", row.agent], queryFn: () => memoriesApi.hostObserverText(row.agent), enabled: observer });
  const paths = PARTS.map((p) => [p, row[p].installed ? (row[p].configPath ?? row[p].path) : null] as const).filter(([, path]) => !!path);

  const set = async (patch: { start?: string; prompt?: boolean; push?: boolean }) => {
    setSaving(true);
    try {
      onChanged(await memoriesApi.connectSetAgent(row.agent, patch));
      toast.success(t(`${k}.saved`));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };
  const loadPreview = async () => {
    try {
      setPreview(await memoriesApi.pushPreview());
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  const blocks: ReactNode[] = [];
  if (row.hook.supported) {
    blocks.push(
      <Section key="inject" title={t(`${k}.inject`)}>
        <Line label={t(`${k}.start`)}>
          <Select value={row.inject.start} disabled={saving} onValueChange={(v) => void set({ start: v })}>
            <SelectTrigger className="w-[260px]" aria-label={`${row.name} · ${t(`${k}.start`)}`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {START_OPTS.map((o) => (
                <SelectItem key={o} value={o}>
                  {t(`${k}.startOpts.${o}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Line>
        <Line label={t(`${k}.prompt`)}>
          <Switch checked={row.inject.prompt} disabled={saving} onCheckedChange={(v) => void set({ prompt: v })} aria-label={`${row.name} · ${t(`${k}.prompt`)}`} />
        </Line>
      </Section>,
    );
  }
  if (row.pushSupported) {
    blocks.push(
      <Section key="push" title={t(`${k}.push`)} help={t(`${k}.pushHelp`)}>
        <Line label={t(`${k}.push`)}>
          <Button variant="neutral" size="compact" onClick={() => void loadPreview()}>
            {t(`${k}.pushPreview`)}
          </Button>
          <Switch checked={row.push} disabled={saving} onCheckedChange={(v) => void set({ push: v })} aria-label={`${row.name} · ${t(`${k}.push`)}`} />
        </Line>
        {preview && (
          <div className="rounded-control border border-border bg-surface px-2.5 py-1.5 font-mono text-[12px] text-fg-1">
            {preview.length ? preview.map((l, i) => <div key={i} className="whitespace-pre-wrap break-all">{l}</div>) : <span className="text-fg-3">{t(`${k}.pushEmpty`)}</span>}
          </div>
        )}
      </Section>,
    );
  }
  if (row.mcp.pending && row.mcp.manual) {
    blocks.push(
      <Section key="manual" title={t(`${k}.copyConfig`)} help={t(`${k}.mcpPendingTip`)}>
        <CodeLine text={JSON.stringify(row.mcp.manual, null, 2)} label={t(`${k}.copyConfig`)} />
      </Section>,
    );
  }
  if (observer) {
    blocks.push(
      <Section key="observer" title={t(`${k}.hostObserver`)} help={t(`${k}.hostObserverHelp`)}>
        {observerText.data ? <CodeLine text={observerText.data} label={t(`${k}.copy`)} /> : <Loader2 className="h-4 w-4 animate-spin text-fg-3" />}
      </Section>,
    );
  }
  if (paths.length) {
    blocks.push(
      <Section key="paths" title={t(`${k}.paths`)}>
        <ul className="space-y-0.5">
          {paths.map(([p, path]) => (
            <li key={p} className="flex gap-2 text-caption">
              <span className="w-10 shrink-0 text-fg-2">{t(`${k}.parts.${p}`)}</span>
              <span className="min-w-0 break-all font-mono text-[11px] text-fg-1">{path}</span>
            </li>
          ))}
        </ul>
      </Section>,
    );
  }
  if (!blocks.length) return null;
  return <div className="mt-3 space-y-3 rounded-control border border-border bg-subtle p-3">{blocks}</div>;
}

/** 「全部接入」：勾选要做的几件，只对检测到的 Agent；待实测的 MCP 自动跳过 */
function ConnectAllDialog({ count, onClose, onDone }: { count: number; onClose: () => void; onDone: (ov: ConnectOverview) => void }) {
  const { t } = useTranslation();
  const [parts, setParts] = useState<ConnectParts>({ hook: true, mcp: true, skill: true, guide: true });
  const [running, setRunning] = useState(false);
  const run = async () => {
    setRunning(true);
    try {
      const r = await memoriesApi.connectAll([], parts);
      const ok = r.results.length - r.failed;
      if (ok > 0) toast.success(t(`${k}.done`, { count: ok }));
      if (r.failed > 0) {
        toast.error(t(`${k}.failed`, { count: r.failed }));
        r.results.forEach((x) => reportFailures(x, t));
      }
      onDone(r.overview);
    } catch (e) {
      toast.error(extractErrorMessage(e));
      setRunning(false);
    }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && !running && onClose()}>
      <DialogContent className="max-w-[480px]">
        <DialogHeader>
          <DialogTitle>{t(`${k}.connectAllTitle`)}</DialogTitle>
          <DialogDescription>{t(`${k}.connectAllConfirm`, { count })}</DialogDescription>
        </DialogHeader>
        <div className="space-y-2.5">
          {PARTS.map((p) => (
            <label key={p} className="flex items-start gap-2.5">
              <Checkbox className="mt-0.5" checked={parts[p]} disabled={running} onCheckedChange={(v) => setParts((x) => ({ ...x, [p]: v }))} />
              <span className="min-w-0">
                <span className="block text-body font-medium text-fg-1">{t(`${k}.parts.${p}`)}</span>
                <span className="block text-caption text-fg-2">{t(`${k}.partsHelp.${p}`)}</span>
              </span>
            </label>
          ))}
        </div>
        <DialogFooter>
          <Button variant="neutral" size="compact" disabled={running} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="solid" size="compact" disabled={running || !Object.values(parts).some(Boolean)} onClick={() => void run()}>
            {running && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {running ? t(`${k}.connecting`) : t(`${k}.connectAll`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const NAME_RE = /^[A-Za-z0-9_-]{1,40}$/;

/** 接入设置：MCP 服务名（改名时智忆写过的服务跟着改）、目录范围、接入清单、mnemo-mcp 位置 */
export function ConnectScopeSettings() {
  const { t } = useTranslation();
  const refresh = useRefreshAll();
  const { memory, update } = useMemorySettings();
  const ov = useQuery({ queryKey: CONNECT_KEY, queryFn: memoriesApi.connectOverview });
  const [name, setName] = useState("");
  const [renaming, setRenaming] = useState(false);
  const saved = memory?.connect.mcpName ?? "mnemo";
  useEffect(() => setName(saved), [saved]);
  if (!memory) return null;
  const c = memory.connect;
  const invalid = !NAME_RE.test(name.trim());

  const save = async (patch: Partial<typeof c>) => {
    try {
      await update({ connect: { ...c, ...patch } });
      refresh();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const rename = async () => {
    const next = name.trim();
    if (next === saved) return;
    if (invalid) {
      setName(saved);
      toast.error(t(`${k}.nameInvalid`));
      return;
    }
    setRenaming(true);
    try {
      const r = await memoriesApi.connectRenameMcp(next);
      refresh(r.overview);
      toast.success(r.renamed > 0 ? t(`${k}.renamed`, { count: r.renamed }) : t(`${k}.saved`));
      for (const f of r.failed) toast.error(t(`${k}.renameFailed`, { name: f.name, error: f.error }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
      setName(saved);
    } finally {
      setRenaming(false);
    }
  };
  const addDir = async () => {
    const dir = await settingsApi.pickDirectory();
    if (dir && !c.dirs.includes(dir)) await save({ dirs: [...c.dirs, dir] });
  };

  return (
    <SettingsBlock title={t(`${k}.scopeTitle`)}>
      <SettingsCard>
        <SettingsRow
          label={t(`${k}.mcpName`)}
          help={{ title: t(`${k}.mcpName`), body: t(`${k}.mcpNameHelp`) }}
          control={
            <>
              {renaming && <Loader2 className="h-3.5 w-3.5 animate-spin text-fg-3" />}
              <Input
                className="w-[180px] font-mono"
                value={name}
                disabled={renaming}
                aria-label={t(`${k}.mcpName`)}
                aria-invalid={invalid}
                onChange={(e) => setName(e.target.value)}
                onBlur={() => void rename()}
                onKeyDown={(e) => e.key === "Enter" && (e.currentTarget as HTMLInputElement).blur()}
              />
            </>
          }
        />
        <SettingsRow
          label={t(`${k}.scope`)}
          help={{
            title: t(`${k}.scope`),
            body: (
              <div className="space-y-2">
                <p>{t(`${k}.scopeHelp`)}</p>
                <p>{t(`${k}.scopeNote`)}</p>
              </div>
            ),
          }}
          control={
            <Select value={c.scope} onValueChange={(v) => void save({ scope: v })}>
              <SelectTrigger className="w-[180px]" aria-label={t(`${k}.scope`)}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {(["all", "only", "exclude"] as const).map((o) => (
                  <SelectItem key={o} value={o}>
                    {t(`${k}.scopeOpts.${o}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          }
        >
          {c.scope !== "all" && (
            <div className="space-y-1.5">
              {c.dirs.length === 0 ? (
                <p className="text-caption text-warning-text">{t(`${k}.noDirs`)}</p>
              ) : (
                c.dirs.map((dir) => (
                  <div key={dir} className="flex items-center gap-2 rounded-control border border-border bg-subtle px-2.5 py-1">
                    <span className="min-w-0 flex-1 break-all font-mono text-[12px] text-fg-1">{dir}</span>
                    <HoverTip content={t(`${k}.removeDir`)}>
                      <Button variant="ghost" size="icon-compact" aria-label={`${t(`${k}.removeDir`)} ${dir}`} onClick={() => void save({ dirs: c.dirs.filter((x) => x !== dir) })}>
                        <X className="h-3.5 w-3.5" />
                      </Button>
                    </HoverTip>
                  </div>
                ))
              )}
              <Button variant="neutral" size="compact" onClick={() => void addDir()}>
                <FolderPlus className="h-3.5 w-3.5" />
                {t(`${k}.addDir`)}
              </Button>
            </div>
          )}
        </SettingsRow>
        <SettingsRow label={t(`${k}.manifest`)} description={ov.data ? <span className="font-mono">{ov.data.manifest}</span> : undefined} />
        <SettingsRow
          label={t(`${k}.binary`)}
          description={ov.data ? ov.data.binary ? <span className="font-mono">{ov.data.binary}</span> : <span className="text-warning-text">{t(`${k}.binaryMissing`)}</span> : undefined}
        />
      </SettingsCard>
    </SettingsBlock>
  );
}
