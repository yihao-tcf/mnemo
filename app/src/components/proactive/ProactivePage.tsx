// 一级菜单「主动」（09 第十节第 1 小节）：智忆从各 Agent 的对话和记忆里看出来的事。
//   顶部「此刻」：最近 2 小时有新片段的会话（没有就不显示）；
//   分页：需要你（卡片按分数排）/ 事（进行中 / 长任务 / 已完成，点开右侧详情）/ 建议（按类型分组，去做 / 多来点这种 / 不感兴趣）/
//   简报（今天的在最上面，可编辑提示词、现在生成一份）/ 设置（本页全部配置）。
// 第一次打开、还没有任何「事」时，顶部出首次回扫的提示（点了才跑）。
import { useQuery } from "@tanstack/react-query";
import { FileText, Flag, Lightbulb, Loader2, MessageCircle, Moon, RefreshCw, Repeat, Sparkles, Wrench } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { openSessionLink, SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { fieldClass } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { PageTabs } from "@/components/ui/page-tabs";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { parseMnemoLink, type ChatTarget } from "@/lib/api/chat";
import { IDEA_KINDS, proactiveApi, type BriefItem, type CardAction, type CardKind, type NowSession, type ProCard, type ProThread } from "@/lib/api/proactive";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { AgentIcon, CardView, EmptyState, PRO_KEY, useAgo, useCardAction, useProRefresh, type ProHost } from "./common";
import { BackfillCard, ProactiveSettings, useProSettings } from "./ProactiveSettings";
import { ALL, collectProjects, matchProject, ProjectSections, ProjectSelect, useProjectFilter, type ProjectOption } from "./projects";
import { AgentCounts, ThreadSheet, ThreadStatus } from "./ThreadSheet";

export type ProTab = "needs" | "threads" | "ideas" | "brief" | "settings";
const TABS: ProTab[] = ["needs", "threads", "ideas", "brief", "settings"];
const BANNER_KEY = "mnemo.proactive.backfillBanner";

export interface ProactiveFocus {
  thread?: string;
  tab?: string;
  nonce: number;
}

interface Props {
  focus?: ProactiveFocus;
  onNavigate: (t: ChatTarget) => void;
  onOpenSession: (sessionId: string) => void;
  onResume: (sessionId: string) => Promise<boolean>;
  /** 带着一句话去「对话」 */
  onAsk: (text: string) => void;
}

export function ProactivePage({ focus, onNavigate, onOpenSession, onResume, onAsk }: Props) {
  const { t } = useTranslation();
  const refresh = useProRefresh();
  const [tab, setTab] = useState<ProTab>("needs");
  const [thread, setThread] = useState<string | null>(null);
  const [bannerHidden, setBannerHidden] = useState(() => localStorage.getItem(BANNER_KEY) === "hidden");
  const data = useQuery({ queryKey: [...PRO_KEY, "overview"], queryFn: proactiveApi.overview, refetchInterval: 60_000 });
  const o = data.data;

  // 从对话里的链接、首页、动态跳进来：打开某件事 / 某个分页
  useEffect(() => {
    if (!focus) return;
    if (focus.tab && TABS.includes(focus.tab as ProTab)) setTab(focus.tab as ProTab);
    if (focus.thread) {
      setTab("threads");
      setThread(focus.thread);
    }
  }, [focus]);

  const host = useMemo<ProHost>(() => ({ onNavigate, onOpenSession, onResume, onOpenThread: (id) => setThread(id) }), [onNavigate, onOpenSession, onResume]);
  const act = useCardAction(host);
  const recheck = async () => {
    try {
      const r = await proactiveApi.refresh();
      refresh();
      toast.success(t("pro.refreshed", { cards: Number(r.cards ?? 0) }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  const open = (o?.threads ?? []).filter((x) => ["active", "waiting", "idle"].includes(x.status));
  // 按项目（工作区 / 文件夹）：下拉里的项目从事、需要你、建议、此刻收集，条数按没收口的事 + 卡片算
  const projects = useMemo<ProjectOption[]>(
    () =>
      collectProjects([
        ...(o?.threads ?? []).map((x) => ({ key: x.projectKey, label: x.project, weight: open.includes(x) ? 1 : 0 })),
        ...[...(o?.needs ?? []), ...(o?.ideas ?? [])].map((c) => ({ key: c.source.projectKey, label: c.source.project })),
        ...(o?.now.sessions ?? []).map((s) => ({ key: s.projectKey, label: s.project, weight: 0 })),
      ]),
    [o], // eslint-disable-line react-hooks/exhaustive-deps
  );
  const [project, setProject] = useProjectFilter(projects, !!o);
  const inProject = (k?: string | null) => matchProject(project, k);
  const needs = (o?.needs ?? []).filter((c) => inProject(c.source.projectKey));
  const ideas = (o?.ideas ?? []).filter((c) => inProject(c.source.projectKey));
  const threads = (o?.threads ?? []).filter((x) => inProject(x.projectKey));
  const nowSessions = (o?.now.sessions ?? []).filter((s) => inProject(s.projectKey));
  const showPicker = projects.length > 1 && tab !== "brief" && tab !== "settings";
  const cardKey = (c: ProCard) => c.source.projectKey;
  const counts: Record<ProTab, number | undefined> = { needs: o ? needs.length : undefined, threads: o ? threads.filter((x) => open.includes(x)).length : undefined, ideas: o ? ideas.length : undefined, brief: undefined, settings: undefined };
  return (
    <>
      <TopBarTitle
        icon={<Sparkles className="h-4 w-4" strokeWidth={1.6} />}
        title={t("pro.title")}
        sub={t("pro.subtitle")}
        actions={
          <Button size="compact" variant="neutral" onClick={() => void recheck()} disabled={o?.level === "off"}>
            <RefreshCw className="h-3.5 w-3.5" />
            {t("pro.refresh")}
          </Button>
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1080px] flex-col gap-3.5 px-6 pb-10 pt-6">
          {o?.level === "off" && tab !== "settings" && (
            <Notice tone="warning" title={t("pro.off")} actions={<Button size="compact" variant="neutral" onClick={() => setTab("settings")}>{t("pro.openSettings")}</Button>} />
          )}
          {o?.backfillNeeded && !bannerHidden && o.level !== "off" && (
            <BackfillCard
              banner
              onDismiss={() => {
                localStorage.setItem(BANNER_KEY, "hidden");
                setBannerHidden(true);
              }}
            />
          )}
          {o && nowSessions.length > 0 && <NowStrip now={{ sessions: nowSessions, notes: project === ALL ? o.now.notes : [] }} onOpenSession={onOpenSession} onOpenThread={setThread} />}
          <PageTabs<ProTab>
            aria-label={t("pro.title")}
            value={tab}
            onValueChange={setTab}
            trailing={showPicker ? <ProjectSelect options={projects} value={project} onChange={setProject} /> : undefined}
            items={TABS.map((k) => ({
              value: k,
              label: (
                <span className="flex items-center gap-1.5">
                  {t(`pro.tabs.${k}`)}
                  {counts[k] !== undefined && <span className="text-[11px] font-normal text-fg-3">{counts[k]}</span>}
                </span>
              ),
            }))}
          />
          {data.isLoading && tab !== "settings" ? (
            <div className="h-40 animate-pulse rounded-[12px] bg-subtle" />
          ) : tab === "needs" ? (
            <div className="flex flex-col gap-3">
              {needs.length ? (
                <ProjectSections items={needs} keyOf={cardKey} order={projects} render={(list) => <div className="flex flex-col gap-3">{list.map((c) => <CardView key={c.cardId} card={c} onAct={act} onOpenThread={setThread} />)}</div>} />
              ) : (
                <EmptyState title={t("pro.needs.empty")} hint={t("pro.needs.emptyHint")} />
              )}
            </div>
          ) : tab === "threads" ? (
            <ThreadList threads={threads} projects={projects} onOpen={setThread} />
          ) : tab === "ideas" ? (
            <ProjectSections items={ideas} keyOf={cardKey} order={projects} render={(list) => <IdeaGroups ideas={list} onAct={act} onOpenThread={setThread} />} />
          ) : tab === "brief" ? (
            <BriefPane onNavigate={onNavigate} onAsk={onAsk} />
          ) : (
            <ProactiveSettings />
          )}
        </div>
      </div>
      <ThreadSheet id={thread} onClose={() => setThread(null)} host={host} others={open.filter((x) => x.threadId !== thread)} />
    </>
  );
}

function NowStrip({ now, onOpenSession, onOpenThread }: { now: { sessions: NowSession[]; notes: string[] }; onOpenSession: (id: string) => void; onOpenThread: (id: string) => void }) {
  const { t } = useTranslation();
  const ago = useAgo();
  return (
    <section className="flex flex-col gap-1.5 rounded-[12px] border border-border bg-surface px-3.5 py-3" aria-label={t("pro.now.title")}>
      <div className="flex items-center justify-between gap-3">
        <span className="flex items-center gap-2 text-body font-semibold">
          <span className="h-1.5 w-1.5 rounded-full bg-success shadow-[0_0_0_3px_var(--success-soft)]" />
          {t("pro.now.title")}
        </span>
        <span className="truncate text-caption text-fg-3">{now.notes[0] ?? t("pro.now.hint")}</span>
      </div>
      {now.sessions.map((s) => (
        <button key={s.sessionId} type="button" className="flex min-w-0 items-center gap-2 rounded-[8px] px-1 py-0.5 text-start hover:bg-subtle" onClick={() => (s.threadId ? onOpenThread(s.threadId) : onOpenSession(s.sessionId))}>
          <AgentIcon agent={s.agent} size={14} />
          <span className="min-w-0 flex-1 truncate text-body">
            <b className="font-semibold">{s.agentName}</b>
            {s.project && <span className="text-fg-2"> · {s.project}</span>}
            <span className="text-fg-2"> · {s.threadTitle ?? s.what}</span>
          </span>
          <span className="shrink-0 text-caption text-fg-3">{ago(s.at)}</span>
        </button>
      ))}
    </section>
  );
}

type Filter = "all" | "active" | "long" | "done";

function ThreadList({ threads, projects, onOpen }: { threads: ProThread[]; projects: ProjectOption[]; onOpen: (id: string) => void }) {
  const { t } = useTranslation();
  const ago = useAgo();
  const [filter, setFilter] = useState<Filter>("all");
  const isOpen = (x: ProThread) => ["active", "waiting", "idle"].includes(x.status);
  const groups: Record<Filter, ProThread[]> = {
    all: threads.filter(isOpen),
    active: threads.filter((x) => isOpen(x) && x.horizon === "short"),
    long: threads.filter((x) => isOpen(x) && x.horizon === "long"),
    done: threads.filter((x) => !isOpen(x)),
  };
  const list = groups[filter];
  return (
    <div className="flex flex-col gap-3">
      <SegmentedControl<Filter>
        size="sm"
        className="self-start"
        aria-label={t("pro.tabs.threads")}
        value={filter}
        onValueChange={setFilter}
        items={(["all", "active", "long", "done"] as const).map((f) => ({ value: f, label: `${t(`pro.threads.filters.${f}`)} ${groups[f].length}` }))}
      />
      {list.length === 0 ? (
        <EmptyState title={t("pro.threads.empty")} hint={t("pro.threads.emptyHint")} />
      ) : (
        <ProjectSections
          items={list}
          keyOf={(x) => x.projectKey}
          order={projects}
          render={(rows) => (
            <div className="overflow-hidden rounded-[12px] border border-border bg-surface">
              {rows.map((x) => (
                <button key={x.threadId} type="button" onClick={() => onOpen(x.threadId)} className="grid w-full grid-cols-[1fr_auto] gap-x-4 gap-y-1 border-b border-border px-4 py-3 text-start last:border-b-0 hover:bg-subtle">
                  <span className="flex min-w-0 items-center gap-2 font-semibold">
                    <span className="truncate">{x.title}</span>
                    <ThreadStatus t={x} />
                  </span>
                  <span className="flex items-center justify-end gap-2 text-caption text-fg-3">
                    <AgentCounts agents={x.agents} />
                    <span>· {ago(x.closedAt ?? x.lastTouchedAt)}</span>
                  </span>
                  <span className="col-span-2 truncate text-body text-fg-2">{x.progress || x.last?.text || "—"}</span>
                  {(x.nextStep || x.blocker || x.openLoops > 0) && (
                    <span className="col-span-2 truncate text-[12.5px] text-fg-3">
                      {x.blocker ? `${t("pro.threads.blocker")}：${x.blocker}` : x.nextStep ? `${t("pro.threads.next")}：${x.nextStep}` : ""}
                      {x.openLoops > 0 && <span className="ms-2 text-action-text">{t("pro.threads.openLoops", { n: x.openLoops })}</span>}
                    </span>
                  )}
                </button>
              ))}
            </div>
          )}
        />
      )}
    </div>
  );
}

const IDEA_ICON: Partial<Record<CardKind, ReactNode>> = {
  repeat_work: <Repeat className="h-3.5 w-3.5" />,
  orphan: <Flag className="h-3.5 w-3.5" />,
  dream: <Moon className="h-3.5 w-3.5" />,
  skill: <Wrench className="h-3.5 w-3.5" />,
  doc_waiting: <FileText className="h-3.5 w-3.5" />,
};

function IdeaGroups({ ideas, onAct, onOpenThread }: { ideas: ProCard[]; onAct: (c: ProCard, a: CardAction) => void; onOpenThread: (id: string) => void }) {
  const { t } = useTranslation();
  if (!ideas.length) return <EmptyState icon={<Lightbulb className="h-5 w-5" strokeWidth={1.6} />} title={t("pro.ideas.empty")} hint={t("pro.ideas.emptyHint")} />;
  return (
    <div className="flex flex-col gap-4">
      {IDEA_KINDS.map((k) => {
        const list = ideas.filter((i) => i.kind === k);
        if (!list.length) return null;
        return (
          <section key={k} className="flex flex-col gap-2">
            <h3 className="m-0 flex items-center gap-1.5 text-caption font-medium text-fg-3">
              {IDEA_ICON[k] ?? <Lightbulb className="h-3.5 w-3.5" />}
              {t(`pro.kinds.${k}`)}
            </h3>
            <div className="grid gap-3 md:grid-cols-2">
              {list.map((c) => (
                <CardView key={c.cardId} card={c} onAct={onAct} onOpenThread={onOpenThread} />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

function BriefPane({ onNavigate, onAsk }: { onNavigate: (t: ChatTarget) => void; onAsk: (text: string) => void }) {
  const { t } = useTranslation();
  const refresh = useProRefresh();
  const { settings, save } = useProSettings();
  const q = useQuery({ queryKey: [...PRO_KEY, "briefs"], queryFn: () => proactiveApi.briefs(30), refetchInterval: (x) => (x.state.data?.job.running ? 2000 : false) });
  const [sel, setSel] = useState<string | null>(null);
  const [prompt, setPrompt] = useState<string | null>(null);
  const list = q.data?.briefs ?? [];
  const cur: BriefItem | undefined = list.find((b) => b.reportId === sel) ?? list[0];
  const job = q.data?.job;
  const finishedAt = job?.finishedAt;
  useEffect(() => {
    if (finishedAt) refresh();
  }, [finishedAt, refresh]);
  const openLink = (url: string) => {
    const target = parseMnemoLink(url);
    if (target) onNavigate(target);
    else void openSessionLink(url).catch((e) => toast.error(extractErrorMessage(e)));
  };
  const generate = async () => {
    try {
      await proactiveApi.generateBrief();
      setSel(null);
      await q.refetch();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  return (
    <div className="grid items-start gap-4 lg:grid-cols-[1fr_280px]">
      <article className="flex min-w-0 flex-col gap-3 rounded-[12px] border border-border bg-surface px-6 py-5">
        {cur ? (
          <>
            <div className="flex items-start justify-between gap-3">
              <div className="flex flex-col">
                <span className="text-[14px] font-semibold">{cur.title}</span>
                <span className="text-caption text-fg-3">
                  {t("pro.brief.meta", { time: new Date(cur.createdAt).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" }), tokens: ((cur.tokensIn ?? 0) + (cur.tokensOut ?? 0)).toLocaleString() })}
                  {cur.pushed && ` · ${t("pro.brief.pushed")}`}
                </span>
              </div>
              <Button size="compact" variant="neutral" onClick={() => onAsk(t("pro.brief.askAbout"))}>
                <MessageCircle className="h-3.5 w-3.5" />
                {t("pro.brief.continueInChat")}
              </Button>
            </div>
            <div className="text-body text-fg-1">
              <SessionMarkdown content={cur.content.replace(/^# .*\n+/, "")} onOpenLink={openLink} />
            </div>
          </>
        ) : (
          <EmptyState icon={<FileText className="h-5 w-5" strokeWidth={1.6} />} title={t("pro.brief.none")} hint={t("pro.brief.noneHint")} />
        )}
        {job?.error && <p className="m-0 text-caption text-danger-text">{t("pro.brief.failed", { error: job.error })}</p>}
      </article>
      <aside className="flex flex-col gap-3">
        <section className="flex flex-col gap-2 rounded-[12px] border border-border bg-surface px-4 py-3.5">
          <span className="text-body font-semibold">{t("pro.brief.promptTitle")}</span>
          <textarea
            rows={4}
            className={cn(fieldClass, "resize-y py-2 text-[12.5px] leading-5")}
            placeholder={t("pro.brief.promptPlaceholder")}
            value={prompt ?? settings?.briefPrompt ?? ""}
            onChange={(e) => setPrompt(e.target.value)}
            aria-label={t("pro.brief.promptTitle")}
          />
          <div className="flex items-center gap-2">
            <Button size="compact" variant="neutral" disabled={prompt === null || prompt === settings?.briefPrompt} onClick={() => void save({ briefPrompt: prompt ?? "" }).then(() => { setPrompt(null); toast.success(t("pro.settings.saved")); })}>
              {t("pro.brief.save")}
            </Button>
            <Button size="compact" variant="solid" disabled={job?.running} onClick={() => void generate()}>
              {job?.running && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {job?.running ? t("pro.brief.generating") : t("pro.brief.generate")}
            </Button>
          </div>
        </section>
        {list.length > 0 && (
          <section className="flex flex-col rounded-[12px] border border-border bg-surface p-1.5" aria-label={t("pro.brief.history")}>
            {list.map((b) => (
              <button key={b.reportId} type="button" onClick={() => setSel(b.reportId)} className={cn("flex items-center justify-between gap-2 rounded-[8px] px-2.5 py-2 text-start text-body text-fg-2 hover:bg-subtle hover:text-fg-1", cur?.reportId === b.reportId && "bg-subtle text-fg-1")}>
                <span className="truncate">{(b.title ?? "").replace(/^每日简报\s*|^Daily brief\s*/, "") || b.title}</span>
                <span className="shrink-0 text-caption text-fg-3">{new Date(b.createdAt).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}</span>
              </button>
            ))}
          </section>
        )}
      </aside>
    </div>
  );
}
