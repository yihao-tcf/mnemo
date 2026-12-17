// 笔记日历 → 报告：日报 / 周报 / 月报 / 自定义时间段的工作报告。
//   左侧：新建报告 + 历史报告（超过留存天数自动删除，天数在左下角改）；后台生成中 / 失败的任务排在最上面
//   生成在后台进行（10～60 秒），不用等着：可以离开页面，完成后弹提示、出现在列表里
//   右侧：新建表单（类型、时间范围、风格卡片 + 模板预览、Agent、项目多选、补充说明、先补齐每日笔记）或报告正文（复制、导出 .md、删除）
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertCircle, CalendarDays, Copy, Download, FileText, Loader2, Plus, Sparkles, Trash2, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Pill } from "@/components/brain/common";
import { agentLabel } from "@/components/memories/MemorySettings";
import { useProviders } from "@/components/models/ModelSettings";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input, fieldClass } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { memoriesApi, type MemoryReport, type ReportJob, type ReportKind, type ReportTemplate } from "@/lib/api/memories";
import { sessionsApi } from "@/lib/api/sessions";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export const REPORT_AGENTS = ["claude", "codex", "opencode", "openclaw", "hermes", "qoder", "qoder_cn", "workbuddy", "qwenwork", "kimi", "qwen", "cursor", "copilot", "kiro", "pi", "mcode", "octop", "dsh", "agy", "zcode"];
const KINDS: ReportKind[] = ["daily", "weekly", "monthly", "custom"];
const DAY_MS = 86_400_000;
/** 和后端 report::NOTE_MAX_CHARS 一致 */
const NOTE_MAX = 2000;
/** 项目多时先显示这么多 */
const PROJECTS_FOLD = 12;

const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);

type Preset = "today" | "yesterday" | "thisWeek" | "lastWeek" | "thisMonth" | "lastMonth" | "last7" | "last30";
const PRESETS: Record<ReportKind, Preset[]> = {
  daily: ["today", "yesterday"],
  weekly: ["thisWeek", "lastWeek"],
  monthly: ["thisMonth", "lastMonth"],
  custom: ["last7", "last30", "thisMonth", "lastMonth"],
};

/** 预设时间范围（周一开头） */
export function presetRange(p: Preset, now = new Date()): { start: string; end: string } {
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const monday = addDays(today, -((today.getDay() + 6) % 7));
  switch (p) {
    case "today":
      return { start: ymd(today), end: ymd(today) };
    case "yesterday":
      return { start: ymd(addDays(today, -1)), end: ymd(addDays(today, -1)) };
    case "thisWeek":
      return { start: ymd(monday), end: ymd(addDays(monday, 6)) };
    case "lastWeek":
      return { start: ymd(addDays(monday, -7)), end: ymd(addDays(monday, -1)) };
    case "thisMonth":
      return { start: ymd(new Date(today.getFullYear(), today.getMonth(), 1)), end: ymd(new Date(today.getFullYear(), today.getMonth() + 1, 0)) };
    case "lastMonth":
      return { start: ymd(new Date(today.getFullYear(), today.getMonth() - 1, 1)), end: ymd(new Date(today.getFullYear(), today.getMonth(), 0)) };
    case "last7":
      return { start: ymd(addDays(today, -6)), end: ymd(today) };
    case "last30":
      return { start: ymd(addDays(today, -29)), end: ymd(today) };
  }
}

/** 和后端 report::title 一致 */
function reportTitle(kind: ReportKind, start: string, end: string) {
  if (kind === "daily") return start === end ? `日报 ${start}` : `日报 ${start} ～ ${end}`;
  if (kind === "weekly") return `周报 ${start} ～ ${end}`;
  if (kind === "monthly") {
    const s = new Date(`${start}T00:00:00`);
    const e = new Date(`${end}T00:00:00`);
    const whole = s.getDate() === 1 && s.getMonth() === e.getMonth() && s.getFullYear() === e.getFullYear() && addDays(e, 1).getMonth() !== e.getMonth();
    return whole ? `月报 ${start.slice(0, 7)}` : `月报 ${start} ～ ${end}`;
  }
  return `工作报告 ${start} ～ ${end}`;
}

const PERIOD: Record<ReportKind, [string, string]> = { daily: ["今日", "明日"], weekly: ["本周", "下周"], monthly: ["本月", "下月"], custom: ["本期", "下阶段"] };
const renderTemplate = (tpl: string, kind: ReportKind, title: string) => tpl.split("{{title}}").join(title).split("{{period}}").join(PERIOD[kind][0]).split("{{next}}").join(PERIOD[kind][1]);

/** 导出：桌面端弹保存对话框；浏览器预览里退回成下载 */
async function exportReport(r: MemoryReport, t: (k: string, o?: Record<string, unknown>) => string) {
  const name = `${r.title.replace(/[\\/:*?"<>|～]+/g, " ").replace(/\s+/g, "-")}.md`;
  try {
    const path = await sessionsApi.exportMarkdown(name, r.content);
    if (path) toast.success(t("work.report.exported", { path }));
  } catch {
    const url = URL.createObjectURL(new Blob([r.content], { type: "text/markdown;charset=utf-8" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    toast.success(t("work.report.downloaded", { name }));
  }
}

const JOBS_KEY = ["memory", "reportJobs"] as const;

/** 后台报告任务；有在生成的就每 2 秒刷新一次 */
export function useReportJobs() {
  return useQuery({
    queryKey: JOBS_KEY,
    queryFn: memoriesApi.reportJobs,
    refetchInterval: (q) => (q.state.data?.some((j) => j.status === "running") ? 2000 : false),
  });
}

/** 常驻在应用里：任务结束时刷新报告列表并提示（不在报告页也能看到） */
export function ReportJobWatcher({ onOpen }: { onOpen: (reportId: string) => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const jobs = useReportJobs();
  const seen = useRef<Map<string, ReportJob["status"]>>(new Map());
  useEffect(() => {
    for (const j of jobs.data ?? []) {
      const before = seen.current.get(j.id);
      seen.current.set(j.id, j.status);
      if (before !== "running" || j.status === "running") continue;
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      if (j.status === "done") {
        toast.success(t("work.report.jobDone", { title: j.title }), {
          duration: 6000,
          action: j.reportId ? { label: t("work.report.view"), onClick: () => onOpen(j.reportId!) } : undefined,
        });
        if (j.fillErrors?.length) toast.warning(t("work.report.fillErrors", { count: j.fillErrors.length, errors: j.fillErrors.slice(0, 3).join("；") }));
      } else toast.error(t("work.report.jobFailed", { title: j.title, error: j.error ?? "" }), { duration: 8000 });
    }
  }, [jobs.data, queryClient, onOpen, t]);
  return null;
}

export function ReportsView({ tabs, focus }: { tabs: ReactNode; focus?: { id: string; nonce: number } }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const reports = useQuery({ queryKey: ["memory", "reports"], queryFn: memoriesApi.reports });
  const jobs = useReportJobs();
  // 打开的：报告 ID / 后台任务 ID（rj_…）/ 新建
  const [open, setOpen] = useState<string | "new" | null>(focus?.id ?? null);
  useEffect(() => {
    if (focus) setOpen(focus.id);
  }, [focus?.nonce]); // eslint-disable-line react-hooks/exhaustive-deps
  const list = reports.data ?? [];
  const pending = (jobs.data ?? []).filter((j) => j.status !== "done");
  const job = (jobs.data ?? []).find((j) => j.id === open);
  // 正在看的任务生成好了：换成那份报告
  useEffect(() => {
    if (job?.status === "done" && job.reportId && list.some((r) => r.reportId === job.reportId)) setOpen(job.reportId);
  }, [job?.status, job?.reportId, list]); // eslint-disable-line react-hooks/exhaustive-deps
  // 没选时：有报告看最新一份，没有就是新建
  const current = open === "new" || job ? null : (list.find((r) => r.reportId === open) ?? (open ? null : list[0]));
  const showNew = !job && (open === "new" || (!current && !reports.isLoading));
  const dismiss = async (id: string) => {
    try {
      await memoriesApi.dismissReportJob(id);
      await queryClient.invalidateQueries({ queryKey: JOBS_KEY });
      if (open === id) setOpen(null);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  return (
    <>
      <TopBarTitle
        icon={<CalendarDays className="h-4 w-4" strokeWidth={1.6} />}
        title={t("brain.daily.title")}
        tabs={tabs}
        actions={
          <Button size="compact" variant="solid" onClick={() => setOpen("new")}>
            <Plus className="h-3.5 w-3.5" />
            {t("work.report.new")}
          </Button>
        }
      />
      <div className="flex min-h-0 flex-1">
        <aside aria-label={t("work.report.history")} className="flex w-[248px] shrink-0 flex-col border-e border-border">
          <div className="px-4 pb-1 pt-3 text-caption font-medium text-fg-3">{t("work.report.history")}</div>
          <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
            {pending.map((j) => (
              <JobRow key={j.id} job={j} active={open === j.id} onOpen={() => setOpen(j.id)} onDismiss={() => void dismiss(j.id)} />
            ))}
            {list.length === 0 && pending.length === 0 && !reports.isLoading && <p className="px-2 py-4 text-caption text-fg-3">{t("work.report.empty")}</p>}
            {list.map((r) => (
              <button
                key={r.reportId}
                type="button"
                onClick={() => setOpen(r.reportId)}
                aria-current={!showNew && current?.reportId === r.reportId ? "true" : undefined}
                className={cn("flex w-full flex-col gap-0.5 rounded-control px-2.5 py-2 text-start hover:bg-subtle", !showNew && current?.reportId === r.reportId && "bg-selected hover:bg-selected")}
              >
                <span className="flex items-center gap-1.5">
                  <FileText className="h-3.5 w-3.5 shrink-0 text-fg-3" strokeWidth={1.6} />
                  <span className="min-w-0 flex-1 truncate text-body font-medium">{r.title}</span>
                </span>
                <span className="truncate ps-5 text-caption text-fg-3">
                  {[t(`work.report.kinds.${r.kind}`), new Date(r.createdAt).toLocaleDateString()].join(" · ")}
                </span>
              </button>
            ))}
          </div>
          <RetentionSetting />
        </aside>
        <main className="min-w-0 flex-1 overflow-y-auto">
          {job ? <JobDetail job={job} onDismiss={() => void dismiss(job.id)} /> : showNew ? <Composer onStarted={(id) => setOpen(id)} /> : current ? <ReportDetail key={current.reportId} report={current} onDeleted={() => setOpen(null)} /> : null}
        </main>
      </div>
    </>
  );
}

/** 列表里的后台任务：生成中转圈，失败显示原因、可以移除 */
function JobRow({ job, active, onOpen, onDismiss }: { job: ReportJob; active: boolean; onOpen: () => void; onDismiss: () => void }) {
  const { t } = useTranslation();
  const failed = job.status === "failed";
  return (
    <div className={cn("group flex items-start gap-1 rounded-control hover:bg-subtle", active && "bg-selected hover:bg-selected")}>
      <button type="button" onClick={onOpen} aria-current={active ? "true" : undefined} className="flex min-w-0 flex-1 flex-col gap-0.5 px-2.5 py-2 text-start">
        <span className="flex items-center gap-1.5">
          {failed ? <AlertCircle className="h-3.5 w-3.5 shrink-0 text-danger-text" strokeWidth={1.8} /> : <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-action-text" />}
          <span className="min-w-0 flex-1 truncate text-body font-medium">{job.title}</span>
        </span>
        <span className={cn("truncate ps-5 text-caption", failed ? "text-danger-text" : "text-fg-3")}>{failed ? t("work.report.jobFailedShort") : t("work.report.jobRunning")}</span>
      </button>
      {failed && (
        <HoverTip content={t("work.report.dismiss")}>
          <button type="button" aria-label={t("work.report.dismiss")} onClick={onDismiss} className="me-1 mt-1.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-control text-fg-3 hover:bg-hover hover:text-fg-1">
            <X className="h-3.5 w-3.5" />
          </button>
        </HoverTip>
      )}
    </div>
  );
}

function JobDetail({ job, onDismiss }: { job: ReportJob; onDismiss: () => void }) {
  const { t } = useTranslation();
  const failed = job.status === "failed";
  return (
    <div className="mx-auto flex w-full max-w-[720px] flex-col items-center gap-3 px-6 py-20 text-center">
      {failed ? <AlertCircle className="h-8 w-8 text-danger-text" strokeWidth={1.6} /> : <Loader2 className="h-8 w-8 animate-spin text-action-text" />}
      <h2 className="m-0 text-[16px] font-semibold text-fg-1">{job.title}</h2>
      {failed ? (
        <>
          <p className="max-w-[560px] whitespace-pre-wrap break-words text-body text-danger-text">{job.error}</p>
          <Button size="compact" variant="neutral" onClick={onDismiss}>
            {t("work.report.dismiss")}
          </Button>
        </>
      ) : (
        <p className="max-w-[480px] text-body text-fg-3">{t("work.report.jobRunningHint")}</p>
      )}
    </div>
  );
}

/** 左下角：报告保留天数 */
function RetentionSetting() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const saved = memory?.report?.retentionDays ?? 30;
  const [value, setValue] = useState(String(saved));
  useEffect(() => setValue(String(saved)), [saved]);
  const commit = async () => {
    const n = Math.max(0, Math.min(3650, Math.round(Number(value) || 0)));
    setValue(String(n));
    if (!memory || n === saved) return;
    try {
      await update({ report: { ...memory.report, retentionDays: n } });
      toast.success(t("work.report.retentionSaved"));
      void queryClient.invalidateQueries({ queryKey: ["memory", "reports"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  return (
    <div className="border-t border-border px-4 py-3">
      <label className="flex items-center gap-2 text-caption text-fg-2">
        {t("work.report.retention")}
        <Input
          type="number"
          min={0}
          className="h-7 w-16 text-caption"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onBlur={() => void commit()}
          onKeyDown={(e) => e.key === "Enter" && (e.currentTarget as HTMLInputElement).blur()}
          aria-label={t("work.report.retention")}
        />
        {t("work.report.days")}
      </label>
      <p className="mt-1 text-[11px] leading-4 text-fg-3">{t("work.report.retentionHint")}</p>
    </div>
  );
}

function Field({ label, children, tip, hint }: { label: string; children: ReactNode; tip?: string; hint?: string }) {
  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-caption font-medium text-fg-2" title={tip}>
        {label}
        {hint && <span className="ms-1.5 font-normal text-fg-3">{hint}</span>}
      </span>
      {children}
    </div>
  );
}

/** 项目多选：列出这段时间有对话的项目（按片段数排），可多选；不选 = 全部。时间范围 / Agent 变了，不在新列表里的勾选去掉 */
function ProjectPicker({
  start,
  end,
  agents,
  valid,
  value,
  onChange,
}: {
  start: string;
  end: string;
  agents: string[];
  valid: boolean;
  value: string[];
  onChange: (v: string[]) => void;
}) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const projects = useQuery({
    queryKey: ["memory", "reportProjects", start, end, agents],
    queryFn: () => memoriesApi.reportProjects(start, end, agents),
    enabled: valid,
    placeholderData: (prev) => prev,
  });
  const list = projects.data ?? [];
  useEffect(() => {
    if (!projects.data) return;
    const names = new Set(projects.data.map((p) => p.name));
    const kept = value.filter((v) => names.has(v));
    if (kept.length !== value.length) onChange(kept);
  }, [projects.data]); // eslint-disable-line react-hooks/exhaustive-deps
  // 折起来时也要显示已勾选的
  const shown = expanded || list.length <= PROJECTS_FOLD ? list : list.filter((p, i) => i < PROJECTS_FOLD || value.includes(p.name));
  const hidden = list.length - shown.length;
  const toggle = (name: string, on: boolean) => onChange(on ? [...value, name] : value.filter((x) => x !== name));
  return (
    <Field label={t("work.report.projects")} tip={t("work.report.projectsHint")}>
      {projects.isLoading ? (
        <Loader2 className="h-4 w-4 animate-spin text-fg-3" />
      ) : list.length === 0 ? (
        <span className="text-caption text-fg-3">{t("work.report.projectsNone")}</span>
      ) : (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <label className="flex cursor-pointer items-center gap-1.5 text-body">
            <Checkbox checked={value.length === 0} onCheckedChange={(v) => v === true && onChange([])} />
            {t("work.report.projectsAll")}
          </label>
          {shown.map((p) => (
            <HoverTip key={p.name} content={p.dir ?? p.name}>
              <label className="flex cursor-pointer items-center gap-1.5 text-body">
                <Checkbox checked={value.includes(p.name)} onCheckedChange={(v) => toggle(p.name, v === true)} />
                <span className="max-w-[200px] truncate">{p.name}</span>
                {p.segments > 0 && <span className="text-caption tabular-nums text-fg-3">{t("work.report.projectSegments", { count: p.segments })}</span>}
              </label>
            </HoverTip>
          ))}
          {list.length > PROJECTS_FOLD && (
            <Button size="compact" variant="quiet" onClick={() => setExpanded((x) => !x)}>
              {expanded ? t("work.report.projectsLess") : t("work.report.projectsMore", { count: hidden })}
            </Button>
          )}
        </div>
      )}
    </Field>
  );
}

function Composer({ onStarted }: { onStarted: (jobId: string) => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const providers = useProviders();
  const templates = useQuery({ queryKey: ["memory", "reportTemplates"], queryFn: memoriesApi.reportTemplates });
  const [kind, setKind] = useState<ReportKind>("weekly");
  const [range, setRange] = useState(() => presetRange("thisWeek"));
  const [style, setStyle] = useState<string | null>(null);
  const [agents, setAgents] = useState<string[]>([]);
  const [projects, setProjects] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [fill, setFill] = useState(true);
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<string | null>(null);
  const styleId = style ?? memory?.report?.defaultStyle ?? "standard";
  const tpl: ReportTemplate | undefined = templates.data?.find((x) => x.id === styleId) ?? templates.data?.[1];
  const title = reportTitle(kind, range.start, range.end);
  const preview = useMemo(() => renderTemplate(draft ?? tpl?.template ?? "", kind, title), [draft, tpl, kind, title]);
  const hasModel = !!(memory?.reportModel ?? memory?.summaryModel) && !!providers.data?.length;
  const valid = !!range.start && !!range.end && range.start <= range.end;

  const pickKind = (k: ReportKind) => {
    setKind(k);
    setRange(presetRange(PRESETS[k][0]));
  };
  const pickStyle = (id: string) => {
    setStyle(id);
    setEditing(false);
    setDraft(null);
  };
  const saveTemplate = async () => {
    if (!memory || draft === null) return;
    try {
      await update({ report: { ...memory.report, customTemplate: draft } });
      await queryClient.invalidateQueries({ queryKey: ["memory", "reportTemplates"] });
      setDraft(null);
      setEditing(false);
      toast.success(t("work.report.templateSaved"));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const generate = async () => {
    setBusy(true);
    try {
      const job = await memoriesApi.startReport({ kind, style: styleId, start: range.start, end: range.end, agents, projects, note: note.trim(), fillDays: fill });
      queryClient.setQueryData<ReportJob[]>(JOBS_KEY, (l) => [job, ...(l ?? []).filter((j) => j.id !== job.id)]);
      void queryClient.invalidateQueries({ queryKey: JOBS_KEY });
      toast.info(t("work.report.started"));
      if (memory && memory.report?.defaultStyle !== styleId) void update({ report: { ...memory.report, defaultStyle: styleId } }).catch(() => undefined);
      onStarted(job.id);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mx-auto grid w-full max-w-[1120px] gap-5 px-6 py-5 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
      <div className="flex min-w-0 flex-col gap-4">
        {!hasModel && providers.isFetched && <Notice tone="warning" title={t("work.report.noModel")} />}
        <Field label={t("work.report.kind")}>
          <SegmentedControl<ReportKind> size="sm" aria-label={t("work.report.kind")} value={kind} onValueChange={pickKind} items={KINDS.map((k) => ({ value: k, label: t(`work.report.kinds.${k}`) }))} />
        </Field>
        <Field label={t("work.report.range")}>
          <div className="flex flex-wrap items-center gap-2">
            {kind === "daily" ? (
              <Input type="date" className="w-40" aria-label={t("work.report.range")} value={range.start} onChange={(e) => setRange({ start: e.target.value, end: e.target.value })} />
            ) : (
              <>
                <Input type="date" className="w-40" aria-label={t("work.report.range")} value={range.start} onChange={(e) => setRange((r) => ({ ...r, start: e.target.value }))} />
                <span className="text-fg-3">—</span>
                <Input type="date" className="w-40" aria-label={t("work.report.range")} value={range.end} onChange={(e) => setRange((r) => ({ ...r, end: e.target.value }))} />
              </>
            )}
            {PRESETS[kind].map((p) => {
              const r = presetRange(p);
              const on = r.start === range.start && r.end === range.end;
              return (
                <Button key={p} variant={on ? "neutral" : "quiet"} size="compact" aria-pressed={on} onClick={() => setRange(r)}>
                  {t(`work.report.presets.${p}`)}
                </Button>
              );
            })}
          </div>
        </Field>
        <Field label={t("work.report.style")}>
          <div role="radiogroup" aria-label={t("work.report.style")} className="grid grid-cols-2 gap-2 sm:grid-cols-3">
            {(templates.data ?? []).map((s) => (
              <button
                key={s.id}
                type="button"
                role="radio"
                aria-checked={styleId === s.id}
                onClick={() => pickStyle(s.id)}
                className={cn(
                  "flex flex-col gap-0.5 rounded-control border border-border px-3 py-2 text-start transition-colors hover:bg-subtle",
                  styleId === s.id && "border-action bg-action/5 ring-1 ring-action hover:bg-action/5",
                )}
              >
                <span className="text-body font-medium">{s.name}</span>
                <span className="line-clamp-2 text-caption text-fg-3">{s.description}</span>
              </button>
            ))}
          </div>
        </Field>
        <Field label={t("work.report.agents")}>
          <div className="flex flex-wrap gap-x-4 gap-y-2">
            <label className="flex cursor-pointer items-center gap-1.5 text-body">
              <Checkbox checked={agents.length === 0} onCheckedChange={(v) => v === true && setAgents([])} />
              {t("work.report.agentsAll")}
            </label>
            {REPORT_AGENTS.map((a) => (
              <label key={a} className="flex cursor-pointer items-center gap-1.5 text-body">
                <Checkbox checked={agents.includes(a)} onCheckedChange={(v) => setAgents((x) => (v === true ? [...x, a] : x.filter((y) => y !== a)))} />
                {agentLabel(a)}
              </label>
            ))}
          </div>
        </Field>
        <ProjectPicker start={range.start} end={range.end} agents={agents} valid={valid} value={projects} onChange={setProjects} />
        <Field label={t("work.report.note")} hint={t("work.report.noteOptional")}>
          <textarea
            className={cn(fieldClass, "min-h-[88px] resize-y py-2 text-body leading-relaxed")}
            value={note}
            maxLength={NOTE_MAX}
            placeholder={t("work.report.notePlaceholder")}
            onChange={(e) => setNote(e.target.value)}
            aria-label={t("work.report.note")}
          />
          {note.length > NOTE_MAX * 0.8 && <span className="self-end text-caption tabular-nums text-fg-3">{t("work.report.noteCount", { n: note.length, max: NOTE_MAX })}</span>}
        </Field>
        <div className="flex items-center gap-3 border-t border-border pt-4">
          <HoverTip content={t("work.report.fillDaysTip")}>
            <label className="flex cursor-pointer items-center gap-1.5 text-body">
              <Checkbox checked={fill} onCheckedChange={(v) => setFill(v === true)} />
              {t("work.report.fillDays")}
            </label>
          </HoverTip>
          <span className="flex-1" />
          <Button variant="solid" disabled={busy || !valid || !hasModel} onClick={() => void generate()}>
            {busy ? <Loader2 className="h-4 w-4 animate-spin" /> : <Sparkles className="h-4 w-4" />}
            {t("work.report.generate")}
          </Button>
        </div>
      </div>

      <section aria-label={t("work.report.preview")} className="flex min-w-0 flex-col rounded-panel border border-border bg-surface">
        <header className="flex items-center gap-2 border-b border-border px-4 py-2.5">
          <span className="text-body font-medium">{t("work.report.preview")}</span>
          {tpl && <Pill>{tpl.name}</Pill>}
          <span className="flex-1" />
          {styleId === "custom" &&
            (editing ? (
              <>
                <Button size="compact" variant="quiet" onClick={() => setEditing(false)}>
                  {t("work.report.previewTemplate")}
                </Button>
                <Button size="compact" variant="solid" disabled={draft === null} onClick={() => void saveTemplate()}>
                  {t("work.report.saveTemplate")}
                </Button>
              </>
            ) : (
              <Button
                size="compact"
                variant="neutral"
                onClick={() => {
                  setDraft(draft ?? tpl?.template ?? "");
                  setEditing(true);
                }}
              >
                {t("work.report.editTemplate")}
              </Button>
            ))}
        </header>
        {editing ? (
          <div className="flex flex-col gap-2 p-4">
            <textarea
              className={cn(fieldClass, "min-h-[320px] py-2 font-mono text-caption")}
              value={draft ?? ""}
              onChange={(e) => setDraft(e.target.value)}
              aria-label={t("work.report.editTemplate")}
            />
            <p className="text-caption text-fg-3">
              {t("work.report.placeholders")}：<code>{"{{title}}"}</code> {t("work.report.phTitle")}、<code>{"{{period}}"}</code> {t("work.report.phPeriod")}、<code>{"{{next}}"}</code> {t("work.report.phNext")}
            </p>
          </div>
        ) : (
          <div className="px-5 py-4">
            <SessionMarkdown content={preview} />
            <p className="mt-4 border-t border-border pt-3 text-caption text-fg-3">{t("work.report.previewHint")}</p>
          </div>
        )}
      </section>
    </div>
  );
}

function ReportDetail({ report, onDeleted }: { report: MemoryReport; onDeleted: () => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { memory } = useMemorySettings();
  const templates = useQuery({ queryKey: ["memory", "reportTemplates"], queryFn: memoriesApi.reportTemplates, staleTime: 60_000 });
  const [confirm, setConfirm] = useState(false);
  const days = memory?.report?.retentionDays ?? 30;
  const left = days > 0 ? Math.ceil((report.createdAt + days * DAY_MS - Date.now()) / DAY_MS) : null;
  const styleName = templates.data?.find((s) => s.id === report.style)?.name;
  return (
    <article className="mx-auto flex w-full max-w-[860px] flex-col gap-3 px-6 py-5">
      <div className="flex flex-wrap items-center gap-2">
        <Pill tone="action">{t(`work.report.kinds.${report.kind}`)}</Pill>
        {styleName && <Pill>{styleName}</Pill>}
        <Pill>{left === null ? t("work.report.keepForever") : left <= 0 ? t("work.report.expiresToday") : t("work.report.expiresIn", { n: left })}</Pill>
        <span className="flex-1" />
        <Button
          variant="neutral"
          size="compact"
          onClick={() =>
            void copyText(report.content)
              .then(() => toast.success(t("work.report.copied")))
              .catch((e) => toast.error(extractErrorMessage(e)))
          }
        >
          <Copy className="h-3.5 w-3.5" />
          {t("work.report.copy")}
        </Button>
        <Button variant="neutral" size="compact" onClick={() => void exportReport(report, t)}>
          <Download className="h-3.5 w-3.5" />
          {t("work.report.export")}
        </Button>
        <Button variant="ghost" size="compact" className="text-danger-text" onClick={() => setConfirm(true)}>
          <Trash2 className="h-3.5 w-3.5" />
          {t("work.report.delete")}
        </Button>
      </div>
      <p className="text-caption text-fg-3">
        {t("work.report.meta", { model: report.model ?? "", tokens: (report.tokensIn ?? 0) + (report.tokensOut ?? 0), time: new Date(report.createdAt).toLocaleString() })}
        {report.agents.length > 0 && ` · ${report.agents.map(agentLabel).join("、")}`}
      </p>
      {(report.projects?.length ?? 0) > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-caption text-fg-3">{t("work.report.projects")}</span>
          {report.projects!.map((p) => (
            <Pill key={p}>{p}</Pill>
          ))}
        </div>
      )}
      {report.note && (
        <div className="rounded-control bg-subtle px-3 py-2 text-caption text-fg-2">
          <span className="me-1.5 font-medium text-fg-1">{t("work.report.noteLabel")}</span>
          <span className="whitespace-pre-wrap break-words">{report.note}</span>
        </div>
      )}
      <div className="rounded-panel border border-border bg-surface px-6 py-5">
        <SessionMarkdown content={report.content} />
      </div>
      <ConfirmDialog
        isOpen={confirm}
        title={t("work.report.deleteConfirm")}
        message={report.title}
        confirmText={t("work.report.delete")}
        onCancel={() => setConfirm(false)}
        onConfirm={() => {
          setConfirm(false);
          void memoriesApi
            .deleteReport(report.reportId)
            .then(() => queryClient.invalidateQueries({ queryKey: ["memory", "reports"] }))
            .then(onDeleted)
            .catch((e) => toast.error(extractErrorMessage(e)));
        }}
      />
    </article>
  );
}
