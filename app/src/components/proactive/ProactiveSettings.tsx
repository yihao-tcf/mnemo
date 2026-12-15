// 主动 → 设置：本页的全部配置集中在这里（09 第十节第 1 小节）。
//   定时推送事件列表（默认每天 8:30 每日简报 → 对话）、主动程度（关 / 少 / 默认 / 多）、安静时段、
//   「待你拍板」即时推送、首页 / 对话页 / 新会话注入的开关（带注入预览）、各类卡片开关、近 30 天反馈、首次回扫、最近的后台运行。
// 开关类改了马上存；时间、提示词失焦时存。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, Play, Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import { fieldClass } from "@/components/ui/input";
import { IDEA_KINDS, NEEDS_KINDS, proactiveApi, type ProLevel, type ProSettings, type PushEvent } from "@/lib/api/proactive";
import { isMac } from "@/lib/platform";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { PRO_KEY, useProRefresh } from "./common";

const SETTINGS_KEY = [...PRO_KEY, "settings"] as const;

export function useProSettings() {
  const qc = useQueryClient();
  const refresh = useProRefresh();
  const q = useQuery({ queryKey: SETTINGS_KEY, queryFn: proactiveApi.settings });
  const save = useCallback(
    async (patch: Partial<ProSettings>) => {
      const cur = qc.getQueryData<ProSettings>(SETTINGS_KEY);
      if (!cur) return;
      const next = { ...cur, ...patch };
      qc.setQueryData(SETTINGS_KEY, next);
      try {
        const saved = await proactiveApi.saveSettings(next);
        qc.setQueryData(SETTINGS_KEY, saved);
        refresh();
      } catch (e) {
        qc.setQueryData(SETTINGS_KEY, cur);
        toast.error(extractErrorMessage(e));
      }
    },
    [qc, refresh],
  );
  return { settings: q.data, save };
}

const hmToMin = (s: string) => {
  const [h, m] = s.split(":").map(Number);
  return (h || 0) * 60 + (m || 0);
};

function inQuiet(quiet: string[], time: string) {
  if (quiet.length !== 2) return false;
  const [a, b, x] = [hmToMin(quiet[0]), hmToMin(quiet[1]), hmToMin(time)];
  if (a === b) return false;
  return a < b ? x >= a && x < b : x >= a || x < b;
}

function Card({ title, desc, actions, children, className }: { title: ReactNode; desc?: ReactNode; actions?: ReactNode; children?: ReactNode; className?: string }) {
  return (
    <section className={cn("flex flex-col gap-3 rounded-[12px] border border-border bg-surface px-[18px] py-4", className)}>
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <h3 className="m-0 text-body font-semibold text-fg-1">{title}</h3>
          {desc && <p className="m-0 text-caption text-fg-3">{desc}</p>}
        </div>
        {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
      </div>
      {children}
    </section>
  );
}

function Row({ label, desc, children }: { label: ReactNode; desc?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 border-b border-border py-2.5 last:border-b-0">
      <div className="flex min-w-0 flex-col">
        <span className="text-body text-fg-1">{label}</span>
        {desc && <span className="text-caption text-fg-3">{desc}</span>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

const timeInput = cn(fieldClass, "h-control-sm w-[92px] py-0 tabular-nums");

export function ProactiveSettings() {
  const { t } = useTranslation();
  const { settings: s, save } = useProSettings();
  if (!s) return <div className="h-40 animate-pulse rounded-[12px] bg-subtle" />;
  const quiet = s.quietHours.length === 2 ? s.quietHours : ["21:30", "08:30"];
  const setPush = (id: string, patch: Partial<PushEvent>) => void save({ pushes: s.pushes.map((p) => (p.id === id ? { ...p, ...patch } : p)) });
  const addPush = () => {
    const used = new Set(s.pushes.map((p) => p.id));
    let n = s.pushes.length + 1;
    while (used.has(`push${n}`)) n += 1;
    void save({ pushes: [...s.pushes, { id: `push${n}`, kind: "needs_you", time: "14:00", days: "weekdays", include: [], to: { chat: true, notify: false }, enabled: true }] });
  };
  const test = async (p: PushEvent) => {
    try {
      const r = await proactiveApi.pushTest(p.id);
      toast.success(r.silent ? t("pro.settings.testSilent") : t("pro.settings.testDone"));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const levels: ProLevel[] = ["off", "low", "default", "high"];
  return (
    <div className="flex flex-col gap-3.5">
      <Card title={t("pro.settings.pushes")} desc={t("pro.settings.pushesDesc")} actions={
        <Button size="compact" variant="neutral" onClick={addPush} disabled={s.pushes.length >= 8}>
          <Plus className="h-3.5 w-3.5" />
          {t("pro.settings.add")}
        </Button>
      }>
        <div className="flex flex-col gap-2">
          {s.pushes.map((p) => {
            const quietHit = inQuiet(quiet, p.time);
            return (
              <div key={p.id} className="flex flex-col gap-2 rounded-[10px] border border-border px-3 py-2.5">
                <div className="flex flex-wrap items-center gap-2.5">
                  <Switch checked={p.enabled} onCheckedChange={(v) => setPush(p.id, { enabled: v })} aria-label={t(`pro.settings.pushKinds.${p.kind}`)} />
                  <Select value={p.kind} onValueChange={(v) => setPush(p.id, { kind: v as PushEvent["kind"], include: v === "brief" ? ["needs_you", "yesterday", "ideas", "long_weekly"] : [] })}>
                    <SelectTrigger className="h-control-sm w-[150px]" aria-label={t("pro.settings.pushes")}><SelectValue /></SelectTrigger>
                    <SelectContent>
                      {(["brief", "needs_you", "long_weekly"] as const).map((k) => (
                        <SelectItem key={k} value={k}>{t(`pro.settings.pushKinds.${k}`)}</SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <input type="time" className={timeInput} defaultValue={p.time} key={`${p.id}-${p.time}`} onBlur={(e) => e.target.value && e.target.value !== p.time && setPush(p.id, { time: e.target.value })} aria-label={t("pro.settings.pushes")} />
                  <Select value={p.days} onValueChange={(v) => setPush(p.id, { days: v as PushEvent["days"] })}>
                    <SelectTrigger className="h-control-sm w-[100px]" aria-label={t("pro.settings.pushes")}><SelectValue /></SelectTrigger>
                    <SelectContent>
                      {(["everyday", "weekdays", "monday"] as const).map((d) => (
                        <SelectItem key={d} value={d}>{t(`pro.settings.days.${d}`)}</SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <label className="flex items-center gap-1.5 text-caption text-fg-2">
                    <input type="checkbox" checked={p.to.chat} onChange={(e) => setPush(p.id, { to: { ...p.to, chat: e.target.checked } })} className="accent-[var(--action-bg)]" />
                    {t("pro.settings.toChat")}
                  </label>
                  {isMac() && (
                    <label className="flex items-center gap-1.5 text-caption text-fg-2">
                      <input type="checkbox" checked={p.to.notify} onChange={(e) => setPush(p.id, { to: { ...p.to, notify: e.target.checked } })} className="accent-[var(--action-bg)]" />
                      {t("pro.settings.toNotify")}
                    </label>
                  )}
                  <span className="flex-1" />
                  <Button size="compact" variant="ghost" onClick={() => void test(p)}>
                    <Play className="h-3.5 w-3.5" />
                    {t("pro.settings.test")}
                  </Button>
                  <Button size="icon-compact" variant="ghost" aria-label={t("pro.settings.remove")} onClick={() => void save({ pushes: s.pushes.filter((x) => x.id !== p.id) })}>
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                </div>
                <div className="flex flex-wrap items-center gap-1.5 ps-[42px] text-caption text-fg-3">
                  {p.kind === "brief"
                    ? (["needs_you", "yesterday", "ideas", "long_weekly"] as const).map((k) => {
                        const on = p.include.includes(k);
                        return (
                          <button
                            key={k}
                            type="button"
                            aria-pressed={on}
                            onClick={() => setPush(p.id, { include: on ? p.include.filter((x) => x !== k) : [...p.include, k] })}
                            className={cn("h-6 rounded-full border px-2.5 transition-colors", on ? "border-action bg-action-soft text-action-text" : "border-border text-fg-3 hover:bg-subtle")}
                          >
                            {t(`pro.settings.include.${k}`)}
                          </button>
                        );
                      })
                    : <span>{t(`pro.settings.includeFixed.${p.kind}`)}</span>}
                  {quietHit && <span className="ms-2 text-warning-text">{t("pro.settings.quietWarn")}</span>}
                </div>
              </div>
            );
          })}
        </div>
      </Card>

      <Card title={t("pro.settings.level")} desc={t(`pro.settings.levelDesc.${s.level}`)} actions={
        <SegmentedControl<ProLevel> size="sm" aria-label={t("pro.settings.level")} value={s.level} onValueChange={(v) => void save({ level: v })} items={levels.map((l) => ({ value: l, label: t(`pro.settings.levels.${l}`) }))} />
      }>
        <div className="flex flex-col">
          <Row label={t("pro.settings.quiet")} desc={t("pro.settings.quietDesc")}>
            <input type="time" className={timeInput} defaultValue={quiet[0]} key={`q0-${quiet[0]}`} onBlur={(e) => e.target.value && e.target.value !== quiet[0] && void save({ quietHours: [e.target.value, quiet[1]] })} aria-label={t("pro.settings.quiet")} />
            <span className="text-fg-3">–</span>
            <input type="time" className={timeInput} defaultValue={quiet[1]} key={`q1-${quiet[1]}`} onBlur={(e) => e.target.value && e.target.value !== quiet[1] && void save({ quietHours: [quiet[0], e.target.value] })} aria-label={t("pro.settings.quiet")} />
          </Row>
          <Row label={t("pro.settings.instantAsk")} desc={t("pro.settings.instantAskDesc")}>
            <Switch checked={s.instantAsk} onCheckedChange={(v) => void save({ instantAsk: v })} aria-label={t("pro.settings.instantAsk")} />
          </Row>
          <Row label={t("pro.settings.inject")} desc={t("pro.settings.injectDesc")}>
            <Switch checked={s.inject} onCheckedChange={(v) => void save({ inject: v })} aria-label={t("pro.settings.inject")} />
          </Row>
          <Row label={t("pro.settings.home")} desc={t("pro.settings.homeDesc")}>
            <Switch checked={s.home} onCheckedChange={(v) => void save({ home: v })} aria-label={t("pro.settings.home")} />
          </Row>
          <Row label={t("pro.settings.quickPrompts")} desc={t("pro.settings.quickPromptsDesc")}>
            <Switch checked={s.quickPrompts} onCheckedChange={(v) => void save({ quickPrompts: v })} aria-label={t("pro.settings.quickPrompts")} />
          </Row>
        </div>
      </Card>

      {s.inject && s.level !== "off" && <InjectPreview />}

      <Card title={t("pro.settings.kinds")} desc={t("pro.settings.kindsDesc")}>
        {[
          { label: t("pro.settings.needsGroup"), kinds: NEEDS_KINDS },
          { label: t("pro.settings.ideasGroup"), kinds: IDEA_KINDS },
        ].map((g) => (
          <div key={g.label} className="flex flex-col">
            <div className="pb-1 text-caption font-medium text-fg-3">{g.label}</div>
            <div className="grid gap-x-7 sm:grid-cols-2">
              {g.kinds.map((k) => (
                <Row key={k} label={t(`pro.kinds.${k}`)} desc={t(`pro.kindHints.${k}`)}>
                  <Switch checked={s.kinds[k] !== false} onCheckedChange={(v) => void save({ kinds: { ...s.kinds, [k]: v } })} aria-label={t(`pro.kinds.${k}`)} />
                </Row>
              ))}
            </div>
          </div>
        ))}
      </Card>

      <FeedbackCard />
      <BackfillCard />
      <RunsCard />
    </div>
  );
}

function InjectPreview() {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: [...PRO_KEY, "inject"], queryFn: () => proactiveApi.injectPreview() });
  const project = q.data?.cwd?.split("/").filter(Boolean).slice(-1)[0] ?? "—";
  return (
    <Card title={t("pro.settings.injectPreview", { project })}>
      {q.data?.text ? (
        <pre className="m-0 whitespace-pre-wrap rounded-[8px] bg-subtle px-3 py-2.5 font-mono text-[12px] leading-[18px] text-fg-2">{q.data.text}</pre>
      ) : (
        <p className="m-0 text-caption text-fg-3">{t("pro.settings.injectNone")}</p>
      )}
    </Card>
  );
}

function FeedbackCard() {
  const { t } = useTranslation();
  const refresh = useProRefresh();
  const q = useQuery({ queryKey: [...PRO_KEY, "feedback"], queryFn: proactiveApi.feedback });
  const rows = q.data ?? [];
  return (
    <Card title={t("pro.settings.feedback")} desc={t("pro.settings.feedbackDesc")}>
      {rows.length === 0 ? (
        <p className="m-0 text-caption text-fg-3">{t("pro.settings.fbEmpty")}</p>
      ) : (
        <table className="w-full border-collapse text-[12px]">
          <thead>
            <tr className="text-start text-fg-3">
              {[t("pro.settings.fbKind"), t("pro.settings.fbTotal"), t("pro.settings.fbHandled"), t("pro.settings.fbRate"), ""].map((h, i) => (
                <th key={i} className="border-b border-border px-2 py-1.5 text-start font-medium">{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => {
              const rate = r.handled ? Math.round(((r.handled - r.rejected) / r.handled) * 100) : 0;
              return (
                <tr key={r.kind}>
                  <td className="border-b border-border px-2 py-1.5 text-fg-1">{t(`pro.kinds.${r.kind}`)}</td>
                  <td className="border-b border-border px-2 py-1.5 tabular-nums">{r.total}</td>
                  <td className="border-b border-border px-2 py-1.5 tabular-nums">{r.handled}</td>
                  <td className="border-b border-border px-2 py-1.5">
                    <span className="flex items-center gap-2">
                      <span className="h-1.5 w-28 overflow-hidden rounded-full bg-subtle"><span className="block h-full bg-action" style={{ width: `${rate}%` }} /></span>
                      <span className="tabular-nums text-fg-3">{r.handled ? `${rate}%` : "—"}</span>
                    </span>
                  </td>
                  <td className="border-b border-border px-2 py-1.5">
                    {r.demoted && (
                      <span className="flex items-center gap-1.5 text-warning-text">
                        {t("pro.settings.fbDemoted")} ·
                        <button type="button" className="text-action-text hover:underline" onClick={() => void proactiveApi.restoreKind(r.kind).then(refresh).catch((e) => toast.error(extractErrorMessage(e)))}>
                          {t("pro.settings.fbRestore")}
                        </button>
                      </span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </Card>
  );
}

export function BackfillCard({ banner, onDismiss }: { banner?: boolean; onDismiss?: () => void }) {
  const { t } = useTranslation();
  const refresh = useProRefresh();
  const est = useQuery({ queryKey: [...PRO_KEY, "backfillEstimate"], queryFn: proactiveApi.backfillEstimate });
  const status = useQuery({
    queryKey: [...PRO_KEY, "backfillStatus"],
    queryFn: proactiveApi.backfillStatus,
    refetchInterval: (q) => (q.state.data?.running ? 1500 : false),
  });
  const running = !!status.data?.running;
  const e = est.data;
  const tokens = e ? Math.round((e.inputTokens + e.outputTokens) / 100) * 100 : 0;
  const start = async () => {
    try {
      await proactiveApi.backfillStart();
      await status.refetch();
    } catch (err) {
      toast.error(extractErrorMessage(err));
    }
  };
  const finished = status.data && !running && status.data.finishedAt;
  const finishedAt = status.data?.finishedAt;
  // 回扫跑完：事、卡片、估算都重新拿
  useEffect(() => {
    if (finishedAt) refresh();
  }, [finishedAt, refresh]);
  const button = (
    <Button size="compact" variant={banner || !e?.done ? "solid" : "neutral"} disabled={running || !e?.rows} onClick={() => void start()}>
      {running && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
      {running ? t("pro.settings.backfillRunning", { done: status.data?.done ?? 0, total: status.data?.total ?? 0 }) : e?.done ? t("pro.settings.backfillAgain") : t("pro.settings.backfillStart")}
    </Button>
  );
  if (banner)
    return (
      <div className="flex items-center gap-3 rounded-[12px] border border-action/40 bg-action-soft px-4 py-3">
        <div className="flex min-w-0 flex-1 flex-col">
          <span className="text-body font-semibold text-fg-1">{t("pro.banner.backfillTitle")}</span>
          <span className="text-caption text-fg-2">{t("pro.banner.backfillDesc", { tokens: tokens.toLocaleString() })}</span>
        </div>
        {button}
        {!running && onDismiss && (
          <Button size="compact" variant="ghost" onClick={onDismiss}>{t("pro.banner.later")}</Button>
        )}
      </div>
    );
  return (
    <Card title={t("pro.settings.backfill")} desc={e ? t("pro.settings.backfillDesc", { days: e.days, rows: e.rows, projects: e.projects, tokens: tokens.toLocaleString() }) : undefined} actions={button}>
      {finished && !status.data?.error && <p className="m-0 text-caption text-success-text">{t("pro.settings.backfillDone", { n: status.data?.threads ?? 0 })}</p>}
      {status.data?.error && <p className="m-0 text-caption text-danger-text">{status.data.error}</p>}
      {e?.done && !finished && <p className="m-0 text-caption text-fg-3">{t("pro.settings.backfillDoneAt", { time: new Date(e.done).toLocaleString() })}</p>}
    </Card>
  );
}

function RunsCard() {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: [...PRO_KEY, "runs"], queryFn: () => proactiveApi.runs(12) });
  const rows = q.data ?? [];
  if (!rows.length) return null;
  return (
    <Card title={t("pro.settings.runs")} desc={t("pro.settings.runsDesc")}>
      <div className="flex flex-col text-[12px]">
        {rows.map((r) => (
          <div key={r.runId} className="flex items-center gap-3 border-b border-border py-1.5 last:border-b-0">
            <span className="w-[86px] shrink-0 tabular-nums text-fg-3">{new Date(r.at).toLocaleString(undefined, { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" })}</span>
            <span className="w-[72px] shrink-0 font-mono text-fg-2">{r.trigger}</span>
            <span className={cn("w-[48px] shrink-0", r.status === "error" ? "text-danger-text" : r.status === "silent" ? "text-fg-3" : "text-success-text")}>{r.status}</span>
            <span className="min-w-0 flex-1 truncate text-fg-2">{r.error ?? JSON.stringify(r.produced ?? {})}</span>
            {(r.tokensIn ?? 0) + (r.tokensOut ?? 0) > 0 && <span className="shrink-0 tabular-nums text-fg-3">{((r.tokensIn ?? 0) + (r.tokensOut ?? 0)).toLocaleString()} tok</span>}
          </div>
        ))}
      </div>
    </Card>
  );
}
