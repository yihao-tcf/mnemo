// 每日笔记：一级大月历 Title 视图 ↔ 二级当日笔记详情。
//   月历格：日期 + 状态徽章（手写 / 已离线整理 / 会话数）+ 当日主题（同主题「更新 —」并成 ↻N，放不下显示 +N）；
//           没有笔记但有会话的日子用虚线卡展示会话主话题预览。
//   详情页：前一天 / 后一天、阅读 / Markdown 编辑、立即补齐；主题段落、更新段的 supersede 胶囊、
//           折叠式 Verified extraction 凭证卡（sources 点开原始会话）；右栏是当天新增 / 更新的记忆和关联会话。
// 顶部「日历 | 报告」切换：报告是日报 / 周报 / 月报 / 自定义时间段的工作报告（components/reports/ReportsView）。
// 笔记文件是 vault/daily/YYYY-MM-DD.md：人可以随便改全文，机器写入只追加（后端 notes.rs）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpenText,
  CalendarDays,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  FileText,
  Loader2,
  MessageSquareText,
  Moon,
  PenLine,
  Save,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Empty, Loading, MarkdownEditor, Pill, fmtClock, baseName, pad2, todayStr, ymd } from "@/components/brain/common";
import { OrganizeButton } from "@/components/daily/OrganizeDialog";
import { agentLabel } from "@/components/memories/MemorySettings";
import { MemoryDetail, type SessionOpener } from "@/components/memories/MemoryPage";
import { ReportsView } from "@/components/reports/ReportsView";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import type { AppId } from "@/lib/api";
import { brainApi, type CalendarDay, type DayNote, type NoteExtraction, type NoteSection, type NoteSession } from "@/lib/api/brain";
import type { MemoryItem } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const DAY_MS = 86_400_000;
const shift = (date: string, days: number) => {
  const [y, m, d] = date.split("-").map(Number);
  return ymd(new Date(new Date(y, m - 1, d).getTime() + days * DAY_MS));
};

export type DailyView = "calendar" | "reports";

export function DailyPage({
  opener,
  date: routeDate,
  onDateChange,
  view,
  onViewChange,
  reportFocus,
  onOpenModels,
}: {
  opener: SessionOpener;
  date?: string | null;
  onDateChange: (date: string | null) => void;
  /** 月历 / 工作报告（顶部切换） */
  view: DailyView;
  onViewChange: (v: DailyView) => void;
  /** 打开某份报告（对话助手的「查看报告」按钮） */
  reportFocus?: { id: string; nonce: number };
  /** 整理设置里「去选模型」 */
  onOpenModels: () => void;
}) {
  const { t } = useTranslation();
  const [month, setMonth] = useState(() => {
    const d = routeDate ? new Date(`${routeDate}T00:00:00`) : new Date();
    return { y: d.getFullYear(), m: d.getMonth() };
  });
  useEffect(() => {
    if (!routeDate) return;
    const d = new Date(`${routeDate}T00:00:00`);
    setMonth({ y: d.getFullYear(), m: d.getMonth() });
  }, [routeDate]);
  const tabs = (
    <SegmentedControl<DailyView>
      size="sm"
      aria-label={t("work.report.modeLabel")}
      value={view}
      onValueChange={onViewChange}
      items={[
        { value: "calendar", label: t("work.report.tabCalendar"), icon: CalendarDays },
        { value: "reports", label: t("work.report.tabReports"), icon: FileText },
      ]}
    />
  );
  if (routeDate) return <DayView key={routeDate} date={routeDate} opener={opener} onDate={onDateChange} onOpenModels={onOpenModels} />;
  if (view === "reports") return <ReportsView tabs={tabs} focus={reportFocus} />;
  return <MonthView month={month} onMonth={setMonth} onOpen={onDateChange} tabs={tabs} onOpenModels={onOpenModels} />;
}

// ─── 大月历 ──────────────────────────────────────────────────────────────────

const MAX_TOPICS = 4;

function MonthView({ month, onMonth, onOpen, tabs, onOpenModels }: { month: { y: number; m: number }; onMonth: (m: { y: number; m: number }) => void; onOpen: (date: string) => void; tabs: ReactNode; onOpenModels: () => void }) {
  const { t, i18n } = useTranslation();
  const k = "brain.daily";
  // 周一开头的 6 周网格
  const first = new Date(month.y, month.m, 1);
  const lead = (first.getDay() + 6) % 7;
  const start = new Date(month.y, month.m, 1 - lead);
  const days = Array.from({ length: 42 }, (_, i) => ymd(new Date(start.getFullYear(), start.getMonth(), start.getDate() + i)));
  const since = days[0];
  const until = days[41];
  const cal = useQuery({ queryKey: ["brain", "calendar", since, until], queryFn: () => brainApi.calendar(since, until), refetchInterval: 60_000 });
  const today = todayStr();
  const monthPrefix = `${month.y}-${pad2(month.m + 1)}`;
  const title = new Date(month.y, month.m, 1).toLocaleDateString(i18n.language === "zh" ? "zh-CN" : "en-US", { year: "numeric", month: "long" });
  const go = (delta: number) => {
    const d = new Date(month.y, month.m + delta, 1);
    onMonth({ y: d.getFullYear(), m: d.getMonth() });
  };
  const weekdays = t(`${k}.weekdays`, { returnObjects: true }) as string[];
  const totals = useMemo(() => {
    const v = Object.entries(cal.data ?? {}).filter(([d]) => d.startsWith(monthPrefix));
    return { notes: v.filter(([, x]) => x.note).length, sessions: v.reduce((n, [, x]) => n + x.sessions, 0) };
  }, [cal.data, monthPrefix]);
  return (
    <>
      <TopBarTitle
        icon={<CalendarDays className="h-4 w-4" strokeWidth={1.6} />}
        title={t(`${k}.title`)}
        tabs={tabs}
        actions={
          <>
            <HoverTip content={t(`${k}.prevMonth`)}>
              <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.prevMonth`)} onClick={() => go(-1)}>
                <ChevronLeft className="h-4 w-4" />
              </Button>
            </HoverTip>
            <span className="min-w-[96px] text-center text-body font-medium tabular-nums">{title}</span>
            <HoverTip content={t(`${k}.nextMonth`)}>
              <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.nextMonth`)} onClick={() => go(1)}>
                <ChevronRight className="h-4 w-4" />
              </Button>
            </HoverTip>
            <Button
              size="compact"
              variant="neutral"
              onClick={() => {
                const d = new Date();
                onMonth({ y: d.getFullYear(), m: d.getMonth() });
              }}
            >
              {t(`${k}.thisMonth`)}
            </Button>
            <Button size="compact" variant="solid" onClick={() => onOpen(today)}>
              <PenLine className="h-3.5 w-3.5" />
              {t(`${k}.openToday`)}
            </Button>
            <OrganizeButton onOpenModels={onOpenModels} />
          </>
        }
      />
      <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-5 pb-5 pt-3">
        {cal.isError && <Notice tone="danger" title={extractErrorMessage(cal.error)} />}
        <div className="grid grid-cols-7 gap-2 px-0.5 text-caption text-fg-3">
          {weekdays.map((w) => (
            <div key={w} className="px-1">
              {w}
            </div>
          ))}
        </div>
        <div className="grid min-h-[620px] flex-1 grid-cols-7 grid-rows-6 gap-2" role="grid" aria-label={title}>
          {days.map((d) => (
            <DayCell key={d} date={d} day={cal.data?.[d]} inMonth={d.startsWith(monthPrefix)} today={d === today} future={d > today} onOpen={() => onOpen(d)} />
          ))}
        </div>
        <Legend summary={cal.data ? t(`${k}.monthSummary`, totals) : undefined} />
      </div>
    </>
  );
}

function DayCell({ date, day, inMonth, today, future, onOpen }: { date: string; day?: CalendarDay; inMonth: boolean; today: boolean; future: boolean; onOpen: () => void }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  const topics = day?.topics ?? [];
  const preview = !day?.note && (day?.preview.length ?? 0) > 0;
  const shown = topics.slice(0, MAX_TOPICS);
  const more = topics.length - shown.length;
  const n = Number(date.slice(8));
  const label = [date, topics.length ? t(`${k}.topicCount`, { count: topics.length }) : "", day?.sessions ? t(`${k}.sessionCount`, { count: day.sessions }) : ""].filter(Boolean).join("，");
  return (
    <button
      type="button"
      role="gridcell"
      aria-label={label}
      onClick={onOpen}
      disabled={future && !day}
      className={cn(
        "group flex min-h-[96px] min-w-0 flex-col gap-1 overflow-hidden rounded-panel border bg-surface p-2 text-start transition-colors hover:border-border-strong hover:bg-subtle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:hover:border-border disabled:hover:bg-surface",
        preview ? "border-dashed border-border-strong bg-transparent" : "border-border",
        !inMonth && "opacity-45",
        today && "border-action ring-1 ring-action/40",
      )}
    >
      <div className="flex items-center gap-1">
        <span className={cn("flex h-5 min-w-5 items-center justify-center rounded-full px-1 text-caption font-semibold tabular-nums", today ? "bg-action text-action-fg" : "text-fg-1")}>{n}</span>
        <span className="flex-1" />
        {day?.hasHuman && (
          <HoverTip content={t(`${k}.badgeHuman`)}>
            <span className="flex text-success-text">
              <PenLine className="h-3 w-3" aria-label={t(`${k}.badgeHuman`)} />
            </span>
          </HoverTip>
        )}
        {day?.dreamed && day.note && (
          <HoverTip content={t(`${k}.badgeDreamed`)}>
            <span className="flex text-action-text">
              <Moon className="h-3 w-3" aria-label={t(`${k}.badgeDreamed`)} />
            </span>
          </HoverTip>
        )}
        {!!day?.extractions && (
          <HoverTip content={t(`${k}.badgeExtractions`, { count: day.extractions })}>
            <span className="flex items-center gap-0.5 text-[10px] tabular-nums text-fg-3">
              <ShieldCheck className="h-3 w-3" />
              {day.extractions}
            </span>
          </HoverTip>
        )}
        {!!day?.sessions && (
          <HoverTip content={t(`${k}.badgeSessions`, { count: day.sessions })}>
            <span className="flex items-center gap-0.5 rounded-full bg-subtle px-1 text-[10px] tabular-nums text-fg-2 group-hover:bg-surface">
              <MessageSquareText className="h-2.5 w-2.5" />
              {day.sessions}
            </span>
          </HoverTip>
        )}
      </div>
      <div className="flex min-w-0 flex-col gap-0.5">
        {shown.map((tp) => (
          <span key={tp.anchor} className="flex min-w-0 items-center gap-1 text-[12px] leading-[17px] text-fg-1">
            <span className="h-1 w-1 shrink-0 rounded-full bg-fg-3" />
            <span className="min-w-0 truncate">{tp.title}</span>
            {tp.updates > 0 && (
              <span className="shrink-0 rounded-[3px] bg-warning-soft px-0.5 text-[10px] leading-[14px] text-warning-text" title={t(`${k}.updates`, { count: tp.updates })}>
                ↻{tp.updates}
              </span>
            )}
          </span>
        ))}
        {more > 0 && <span className="text-[11px] text-fg-3">{t(`${k}.moreTopics`, { count: more })}</span>}
        {preview &&
          day!.preview.slice(0, 3).map((p, i) => (
            <span key={i} className="truncate text-[11px] italic leading-[16px] text-fg-3">
              {p}
            </span>
          ))}
      </div>
    </button>
  );
}

/** 图例；本月统计放在最右（不放顶栏标题后面：那里放了会让「日历 | 报告」分页在切换时左右挪动） */
function Legend({ summary }: { summary?: string }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  return (
    <div className="flex flex-wrap items-center gap-4 px-1 text-caption text-fg-3">
      <span className="flex items-center gap-1">
        <PenLine className="h-3 w-3 text-success-text" />
        {t(`${k}.badgeHuman`)}
      </span>
      <span className="flex items-center gap-1">
        <Moon className="h-3 w-3 text-action-text" />
        {t(`${k}.badgeDreamed`)}
      </span>
      <span className="flex items-center gap-1">
        <ShieldCheck className="h-3 w-3" />
        {t(`${k}.legendExtractions`)}
      </span>
      <span className="flex items-center gap-1">
        <span className="rounded-[3px] bg-warning-soft px-0.5 text-[10px] text-warning-text">↻2</span>
        {t(`${k}.legendUpdates`)}
      </span>
      <span className="flex items-center gap-1">
        <span className="inline-block h-3 w-5 rounded-[3px] border border-dashed border-border-strong" />
        {t(`${k}.legendPreview`)}
      </span>
      {summary && <span className="ms-auto tabular-nums text-fg-2">{summary}</span>}
    </div>
  );
}

// ─── 当日详情 ────────────────────────────────────────────────────────────────

type Mode = "read" | "edit";

function DayView({ date, opener, onDate, onOpenModels }: { date: string; opener: SessionOpener; onDate: (d: string | null) => void; onOpenModels: () => void }) {
  const { t, i18n } = useTranslation();
  const k = "brain.daily";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "day", date], queryFn: () => brainApi.day(date), refetchInterval: 30_000 });
  const [mode, setMode] = useState<Mode>("read");
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [filling, setFilling] = useState(false);
  const [memory, setMemory] = useState<string | null>(null);
  const [flash, setFlash] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const today = todayStr();
  const note = q.data;
  const dirty = draft !== null && note && draft !== note.content;

  const reload = () => {
    void queryClient.invalidateQueries({ queryKey: ["brain", "day", date] });
    void queryClient.invalidateQueries({ queryKey: ["brain", "calendar"] });
    void queryClient.invalidateQueries({ queryKey: ["memory"] });
  };

  const save = async () => {
    if (!note || draft === null) return;
    setSaving(true);
    try {
      const r = await brainApi.saveDay(date, draft, note.exists ? note.hash : undefined);
      toast.success(r.message || t(`${k}.saved`));
      setDraft(null);
      setMode("read");
      reload();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  const fill = async () => {
    setFilling(true);
    try {
      const r = await brainApi.fillDay(date);
      toast.success(r.message || t(`${k}.filled`, { count: r.segments }));
      reload();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setFilling(false);
    }
  };

  const openSource = async (source: string) => {
    try {
      const r = await brainApi.resolveSource(source);
      const key = r?.sessionKey ?? undefined;
      if (key && opener.hasSession(key)) opener.onOpenSession(key, r?.messageIndex ?? undefined);
      else toast.warning(t(`${k}.sourceMissing`, { source }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  /** supersede 胶囊：被取代的是记忆 → 打开记忆；同时高亮前文同主题段落 */
  const jumpTopic = (topic: string, before: number) => {
    const target = note?.sections.find((s) => s.kind === "topic" && s.topic === topic && s.line < before);
    if (!target) return;
    setFlash(target.anchor);
    scroller.current?.querySelector(`#${CSS.escape(target.anchor)}`)?.scrollIntoView({ behavior: "smooth", block: "start" });
    window.setTimeout(() => setFlash(null), 1800);
  };

  const weekday = new Date(`${date}T00:00:00`).toLocaleDateString(i18n.language === "zh" ? "zh-CN" : "en-US", { weekday: "long" });
  const segs = note?.segments;
  const pendingSegs = segs ? Math.max(0, segs.total - segs.extracted) : 0;

  return (
    <>
      <TopBarTitle
        icon={<CalendarDays className="h-4 w-4" strokeWidth={1.6} />}
        title={
          <span className="flex items-center gap-1.5">
            <button type="button" className="pointer-events-auto text-fg-2 hover:text-fg-1 hover:underline" onClick={() => onDate(null)}>
              {t(`${k}.title`)}
            </button>
            <span className="text-fg-3">/</span>
            <span className="tabular-nums">{date}</span>
          </span>
        }
        sub={weekday}
        tabs={
          <SegmentedControl<Mode>
            size="sm"
            aria-label={t(`${k}.mode`)}
            value={mode}
            onValueChange={(v) => {
              if (v === "edit" && note) setDraft(note.content || defaultNote(date));
              if (v === "read" && dirty) return setConfirmDiscard(true);
              if (v === "read") setDraft(null);
              setMode(v);
            }}
            items={[
              { value: "read", label: t(`${k}.read`), icon: BookOpenText },
              { value: "edit", label: t(`${k}.edit`), icon: PenLine },
            ]}
          />
        }
        actions={
          <>
            <HoverTip content={t(`${k}.prevDay`)}>
              <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.prevDay`)} onClick={() => onDate(shift(date, -1))}>
                <ChevronLeft className="h-4 w-4" />
              </Button>
            </HoverTip>
            <HoverTip content={t(`${k}.nextDay`)}>
              <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.nextDay`)} disabled={date >= today} onClick={() => onDate(shift(date, 1))}>
                <ChevronRight className="h-4 w-4" />
              </Button>
            </HoverTip>
            {mode === "edit" ? (
              <Button size="compact" variant="solid" disabled={!dirty || saving} onClick={() => void save()}>
                {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
                {t(`${k}.save`)}
              </Button>
            ) : (
              <HoverTip content={t(`${k}.fillTip`)}>
                <Button size="compact" variant="neutral" disabled={filling} onClick={() => void fill()}>
                  {filling ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
                  {t(`${k}.fill`)}
                  {pendingSegs > 0 && <Pill tone="warning">{pendingSegs}</Pill>}
                </Button>
              </HoverTip>
            )}
            <OrganizeButton onOpenModels={onOpenModels} />
          </>
        }
      />
      <div className="flex min-h-0 flex-1">
        <div ref={scroller} className="min-w-0 flex-1 overflow-y-auto">
          <div className="mx-auto flex w-full max-w-[820px] flex-col gap-4 px-6 py-5">
            {q.isLoading && <Loading />}
            {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
            {note && segs && segs.total > 0 && (
              <div className="flex flex-wrap items-center gap-2 text-caption text-fg-3">
                <span>{t(`${k}.segments`, { done: segs.extracted, total: segs.total })}</span>
                <span className="font-mono">{note.path}</span>
              </div>
            )}
            {note && mode === "edit" && (
              <>
                <Notice tone="neutral" title={t(`${k}.editHint`)} />
                <MarkdownEditor ariaLabel={t(`${k}.edit`)} value={draft ?? ""} onChange={setDraft} rows={30} className="min-h-[520px]" />
              </>
            )}
            {note && mode === "read" && !note.exists && (
              <Empty
                icon={<FileText className="h-6 w-6" />}
                title={t(`${k}.noNote`)}
                hint={note.sessions.length ? t(`${k}.noNoteHasSessions`, { count: note.sessions.length }) : t(`${k}.noNoteHint`)}
                action={
                  <span className="flex gap-2">
                    {note.sessions.length > 0 && (
                      <Button size="compact" variant="solid" disabled={filling} onClick={() => void fill()}>
                        {filling ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
                        {t(`${k}.fill`)}
                      </Button>
                    )}
                    <Button
                      size="compact"
                      variant="neutral"
                      onClick={() => {
                        setDraft(defaultNote(date));
                        setMode("edit");
                      }}
                    >
                      <PenLine className="h-3.5 w-3.5" />
                      {t(`${k}.writeNote`)}
                    </Button>
                  </span>
                }
              />
            )}
            {note && mode === "read" && note.exists && (
              <NoteBody note={note} flash={flash} onMemory={setMemory} onSource={(s) => void openSource(s)} onJumpTopic={jumpTopic} />
            )}
          </div>
        </div>
        {note && (
          <aside className="flex w-[340px] shrink-0 flex-col overflow-y-auto border-s border-border bg-surface">
            {memory ? (
              <MemoryDetail id={memory} opener={opener} onClose={() => setMemory(null)} onOpen={setMemory} onEdit={() => toast.info(t(`${k}.editInMemory`))} />
            ) : (
              <DayAside note={note} opener={opener} onMemory={setMemory} />
            )}
          </aside>
        )}
      </div>
      <ConfirmDialog
        isOpen={confirmDiscard}
        title={t(`${k}.discardTitle`)}
        message={t(`${k}.discard`)}
        confirmText={t(`${k}.discardOk`)}
        onConfirm={() => {
          setConfirmDiscard(false);
          setDraft(null);
          setMode("read");
        }}
        onCancel={() => setConfirmDiscard(false)}
      />
    </>
  );
}

const defaultNote = (date: string) => `---\ndate: ${date}\n---\n\n## 随手记\n\n- \n`;

function NoteBody({ note, flash, onMemory, onSource, onJumpTopic }: { note: DayNote; flash: string | null; onMemory: (id: string) => void; onSource: (s: string) => void; onJumpTopic: (topic: string, before: number) => void }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  const sections = note.sections.filter((s) => s.kind !== "meta" || s.bullets.length);
  if (!sections.length) return <Empty title={t(`${k}.emptyNote`)} />;
  return (
    <article className="flex flex-col gap-5">
      {sections.map((s) =>
        s.kind === "extraction" ? (
          <ExtractionCard key={s.anchor} section={s} onMemory={onMemory} onSource={onSource} />
        ) : (
          <section key={s.anchor} id={s.anchor} className={cn("scroll-mt-4 rounded-panel px-1 transition-colors duration-500", flash === s.anchor && "bg-warning-soft")}>
            <h2 className="m-0 mb-1.5 flex items-center gap-2 text-section font-semibold">
              {s.kind === "update" && <Pill tone="warning">{t(`${k}.updateTag`)}</Pill>}
              <span className="min-w-0">{s.kind === "update" ? s.topic : s.title}</span>
            </h2>
            {s.kind === "update" && (
              <div className="mb-1.5 flex flex-wrap items-center gap-1.5">
                <button type="button" className="rounded-full border border-border px-2 text-caption text-fg-2 hover:border-border-strong hover:text-fg-1" onClick={() => onJumpTopic(s.topic, s.line)}>
                  {t(`${k}.jumpOriginal`)}
                </button>
                {s.supersedes.map((id) => (
                  <HoverTip key={id} content={t(`${k}.supersedeTip`)}>
                    <button type="button" onClick={() => onMemory(id)} className="flex items-center gap-1 rounded-full bg-danger-soft px-2 font-mono text-[11px] leading-[20px] text-danger-text hover:underline">
                      supersede {id}
                    </button>
                  </HoverTip>
                ))}
              </div>
            )}
            <SessionMarkdown content={s.bullets.join("\n")} className="text-body" />
          </section>
        ),
      )}
    </article>
  );
}

const SALIENCE_TONE: Record<string, "danger" | "warning" | "neutral"> = { high: "danger", medium: "warning", low: "neutral" };

function ExtractionCard({ section, onMemory, onSource }: { section: NoteSection; onMemory: (id: string) => void; onSource: (s: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  const [open, setOpen] = useState(false);
  return (
    <section id={section.anchor} className="overflow-hidden rounded-panel border border-border bg-subtle/60">
      <button type="button" aria-expanded={open} onClick={() => setOpen((v) => !v)} className="flex w-full items-center gap-2 px-3 py-2 text-start hover:bg-subtle">
        <ShieldCheck className="h-4 w-4 shrink-0 text-success-text" />
        <span className="text-body font-medium">{t(`${k}.extractionTitle`)}</span>
        {section.time && <span className="text-caption tabular-nums text-fg-3">{section.time}</span>}
        {section.runId && <span className="font-mono text-[11px] text-fg-3">{section.runId}</span>}
        <span className="flex-1" />
        <span className="text-caption text-fg-3">{t(`${k}.extractionCount`, { count: section.extractions.length })}</span>
        <ChevronDown className={cn("h-4 w-4 text-fg-3 transition-transform", open && "rotate-180")} />
      </button>
      {!open && (
        <div className="flex flex-wrap gap-1 px-3 pb-2">
          {section.extractions.slice(0, 6).map((e, i) => (
            <span key={i} className="max-w-[240px] truncate rounded-full bg-surface px-2 text-[11px] leading-[20px] text-fg-2">
              {e.text}
            </span>
          ))}
        </div>
      )}
      {open && (
        <ul className="m-0 flex list-none flex-col divide-y divide-border border-t border-border p-0">
          {section.extractions.map((e, i) => (
            <ExtractionRow key={i} e={e} onMemory={onMemory} onSource={onSource} />
          ))}
          {section.extractions.length === 0 && <li className="px-3 py-2 text-caption text-fg-3">{t(`${k}.extractionEmpty`)}</li>}
        </ul>
      )}
    </section>
  );
}

function ExtractionRow({ e, onMemory, onSource }: { e: NoteExtraction; onMemory: (id: string) => void; onSource: (s: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  const claimId = e.claim && /^m_[0-9a-zA-Z]+$/.test(e.claim) ? e.claim : null;
  return (
    <li className="flex flex-col gap-1 bg-surface px-3 py-2">
      <div className="flex items-start gap-1.5">
        <Pill>{t(`mem.kinds.${e.kind}`, { defaultValue: e.kind })}</Pill>
        <Pill tone={SALIENCE_TONE[e.salience] ?? "neutral"}>{t(`${k}.salience.${e.salience}`, { defaultValue: e.salience })}</Pill>
        <span className="min-w-0 flex-1 text-body text-fg-1">{e.text}</span>
      </div>
      {e.quote && <blockquote className="m-0 border-s-2 border-border-strong ps-2 text-caption italic text-fg-2">“{e.quote}”</blockquote>}
      <div className="flex flex-wrap items-center gap-1.5 text-caption">
        {claimId && (
          <button type="button" className="rounded-full bg-action/10 px-2 font-mono text-[11px] leading-[20px] text-action-text hover:underline" onClick={() => onMemory(claimId)}>
            {claimId}
          </button>
        )}
        {e.sources.map((s) => (
          <HoverTip key={s} content={t(`${k}.openSource`)}>
            <button type="button" className="flex items-center gap-1 rounded-full border border-border px-2 font-mono text-[11px] leading-[20px] text-fg-2 hover:border-border-strong hover:text-fg-1" onClick={() => onSource(s)}>
              <ExternalLink className="h-3 w-3" />
              {s}
            </button>
          </HoverTip>
        ))}
      </div>
    </li>
  );
}

function DayAside({ note, opener, onMemory }: { note: DayNote; opener: SessionOpener; onMemory: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.daily";
  return (
    <div className="flex flex-col gap-4 p-4">
      <AsideSection title={t(`${k}.dayMemories`)} count={note.items.length}>
        {note.items.length === 0 && <div className="text-caption text-fg-3">{t(`${k}.noMemories`)}</div>}
        {note.items.slice(0, 60).map((m) => (
          <MemoryLine key={m.memoryId} m={m} onOpen={() => onMemory(m.memoryId)} />
        ))}
      </AsideSection>
      <AsideSection title={t(`${k}.daySessions`)} count={note.sessions.length}>
        {note.sessions.length === 0 && <div className="text-caption text-fg-3">{t(`${k}.noSessions`)}</div>}
        {note.sessions.map((s) => (
          <SessionLine key={s.sessionId} s={s} opener={opener} />
        ))}
      </AsideSection>
    </div>
  );
}

function AsideSection({ title, count, children }: { title: string; count: number; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-1">
      <h3 className="m-0 flex items-center gap-1.5 text-caption font-semibold uppercase tracking-wide text-fg-3">
        {title}
        <span className="tabular-nums">{count}</span>
      </h3>
      <div className="flex flex-col">{children}</div>
    </section>
  );
}

function MemoryLine({ m, onOpen }: { m: MemoryItem; onOpen: () => void }) {
  const { t } = useTranslation();
  return (
    <button type="button" onClick={onOpen} className={cn("flex flex-col gap-0.5 rounded-control px-2 py-1.5 text-start hover:bg-subtle", m.status !== "active" && "opacity-60")}>
      <span className="flex min-w-0 items-center gap-1.5">
        <Pill>{t(`mem.kinds.${m.kind}`)}</Pill>
        <span className={cn("min-w-0 flex-1 truncate text-body", m.status !== "active" && "line-through")}>{m.title}</span>
        {m.verifyStatus === "fact_mismatch" && <Pill tone="danger">{t("brain.verify.mismatchShort")}</Pill>}
      </span>
      <span className="flex min-w-0 items-center gap-1.5 text-caption text-fg-3">
        <span>{t(`mem.owners.${m.owner}`)}</span>
        {m.agent && <span>{agentLabel(m.agent)}</span>}
        <span className="ms-auto font-mono text-[10px]">{m.memoryId}</span>
      </span>
    </button>
  );
}

function SessionLine({ s, opener }: { s: NoteSession; opener: SessionOpener }) {
  const { t } = useTranslation();
  const key = s.sessionKey ?? undefined;
  const can = !!key && opener.hasSession(key);
  return (
    <button
      type="button"
      disabled={!can}
      onClick={() => key && opener.onOpenSession(key, s.firstMessage ?? undefined)}
      className="flex items-start gap-2 rounded-control px-2 py-1.5 text-start hover:bg-subtle disabled:cursor-default disabled:hover:bg-transparent"
    >
      <span className="mt-0.5">
        <AppGlyph app={s.agent as AppId} size={14} badgeClassName="bg-surface" />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-body">{s.title || s.sessionId}</span>
        <span className="flex gap-1.5 text-caption text-fg-3">
          <span>{agentLabel(s.agent)}</span>
          {s.projectDir && <span className="truncate">{baseName(s.projectDir)}</span>}
          <span className="ms-auto tabular-nums">
            {fmtClock(s.firstAt)}–{fmtClock(s.lastAt)}
          </span>
        </span>
        <span className="text-caption text-fg-3">{t("brain.daily.sessionSegments", { count: s.segments })}</span>
      </span>
    </button>
  );
}
