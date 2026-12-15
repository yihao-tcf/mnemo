// 首页 / 工作台：
//   顶部只有一个输入框：输入后进入「对话」页并发出这条消息；输入框下面是主动层注意力最大的几条（没有就不显示，09）
//   数字卡片：会话、项目、有效记忆（近 7 天新增）、待复核、与事实不符、Wiki 页面
//   用量统计：用量页的嵌入模式（components/usage/UsageDashboard）
//   各 Agent 会话数、会话最多的项目：横向条形
//   最近的会话：点击直接打开
// 配色：单系列用一种蓝（#2a78d6 / 深色 #3987e5，已按明暗背景校验对比度），文字只用文字色。
import { useQuery } from "@tanstack/react-query";
import { ArrowRight } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { BAR } from "./ColumnChart";
import { ChatInput } from "@/components/chat/ChatPage";
import { memoriesApi } from "@/lib/api/memories";
import { UsagePage } from "@/components/usage/UsagePage";
import { useTranslation } from "react-i18next";
import { locate, treeTitle } from "@/components/sessions/SessionTree";
import {
  formatRelativeTime,
  getSessionKey,
  isSessionAppId,
  SESSION_APP_IDS,
  sessionAppOf,
  type SessionAppId,
} from "@/components/sessions/utils";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { TopBarTitle } from "@/components/shell/TopBar";
import { cn } from "@/lib/utils";
import type { SessionMeta, WorkspaceInfo } from "@/types";
import { LayoutDashboard } from "lucide-react";

const compact = (n: number) => (n >= 10_000 ? `${(n / 1000).toFixed(1)}K` : n.toLocaleString());

interface Props {
  sessions: SessionMeta[];
  workspaces: Record<string, WorkspaceInfo>;
  loading: boolean;
  onOpenSession: (key: string) => void;
  onOpenHistory: () => void;
  onOpenAllMemories: () => void;
  /** 顶部输入框：进入「对话」并发出这条消息 */
  onAsk: (text: string) => void;
  /** 输入框下面：主动层注意力最大的几条（HomeAttention） */
  attention?: ReactNode;
}

export function Dashboard({ sessions, workspaces, loading, onOpenSession, onOpenHistory, onOpenAllMemories, onAsk, attention }: Props) {
  const { t } = useTranslation();
  const [ask, setAsk] = useState("");
  const mem = useQuery({ queryKey: ["memory", "status"], queryFn: memoriesApi.status, refetchInterval: 60_000 });
  const m = mem.data?.stats;
  const submit = () => {
    if (ask.trim()) onAsk(ask.trim());
  };

  const stats = useMemo(() => {
    const last = (s: SessionMeta) => s.lastActiveAt ?? s.createdAt ?? 0;
    const projects = new Map<string, { name: string; hint: string; count: number; latest?: SessionMeta }>();
    for (const s of sessions) {
      const loc = locate(s, workspaces);
      const p = projects.get(loc.projectId) ?? { name: loc.projectName, hint: loc.projectHint, count: 0 };
      p.count += 1;
      if (!p.latest || last(s) > last(p.latest)) p.latest = s;
      projects.set(loc.projectId, p);
    }
    const topProjects = [...projects.values()].sort((a, b) => b.count - a.count).slice(0, 8);

    // 只列出有会话的 Agent，避免一长串 0
    const byAgent = SESSION_APP_IDS.map((app) => ({ app, count: sessions.filter((s) => sessionAppOf(s) === app).length })).filter(
      (a) => a.count > 0,
    );
    const recent = [...sessions].sort((a, b) => last(b) - last(a)).slice(0, 8);

    return {
      total: sessions.length,
      projects: projects.size,
      topProjects,
      byAgent,
      recent,
    };
  }, [sessions, workspaces]);

  return (
    <>
      <TopBarTitle icon={<LayoutDashboard className="h-4 w-4" strokeWidth={1.6} />} title={t("mnemo.dashboard.title")} sub={t("mnemo.dashboard.subtitle")} />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1080px] flex-col gap-5 px-6 pb-10 pt-6">
          <ChatInput
            value={ask}
            onChange={setAsk}
            onSend={submit}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                submit();
              }
            }}
            placeholder={t("work.chat.homePlaceholder")}
          />
          {attention}
          {!loading && !sessions.length ? (
            <p className="py-20 text-center text-body text-fg-3">{t("mnemo.dashboard.empty")}</p>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-6">
                <StatTile label={t("mnemo.dashboard.sessions")} value={stats.total} />
                <StatTile label={t("mnemo.dashboard.projects")} value={stats.projects} />
                <StatTile label={t("mnemo.dashboard.memories")} value={m?.active} delta={m ? t("mnemo.dashboard.memAdded", { n: m.added7 ?? 0 }) : undefined} onClick={onOpenAllMemories} />
                <StatTile label={t("mnemo.dashboard.pendingReview")} value={m?.pending} onClick={onOpenAllMemories} />
                <StatTile label={t("mnemo.dashboard.mismatches")} value={m?.mismatches} onClick={onOpenAllMemories} />
                <StatTile label={t("mnemo.dashboard.wikiPages")} value={m?.wikiPages} delta={m ? t("mnemo.dashboard.notesDays", { n: m.notes ?? 0 }) : undefined} />
              </div>

              <UsagePage embedded />

              <div className="grid gap-5 lg:grid-cols-2">
                <Card title={t("mnemo.dashboard.byAgent")}>
                  <HBars
                    rows={stats.byAgent.map(({ app, count }) => ({
                      key: app,
                      label: (
                        <span className="flex items-center gap-2">
                          <AppGlyph app={app} size={14} badgeClassName="bg-app" />
                          {APP_DISPLAY_NAME[app]}
                        </span>
                      ),
                      title: APP_DISPLAY_NAME[app],
                      value: count,
                    }))}
                  />
                </Card>
                <Card title={t("mnemo.dashboard.topProjects")}>
                  <HBars
                    rows={stats.topProjects.map((p) => ({
                      key: p.hint || p.name,
                      label: p.name,
                      title: p.hint || p.name,
                      value: p.count,
                      onClick: p.latest ? () => onOpenSession(getSessionKey(p.latest!)) : undefined,
                    }))}
                  />
                </Card>
              </div>

              <Card
                title={t("mnemo.dashboard.recent")}
                action={
                  <button type="button" onClick={onOpenHistory} className="flex items-center gap-1 text-caption text-fg-2 hover:text-fg-1">
                    {t("mnemo.dashboard.viewAll")}
                    <ArrowRight className="h-3.5 w-3.5" strokeWidth={1.6} />
                  </button>
                }
              >
                <ul className="-mx-2 flex flex-col">
                  {stats.recent.map((s) => {
                    const loc = locate(s, workspaces);
                    const last = s.lastActiveAt ?? s.createdAt;
                    return (
                      <li key={getSessionKey(s)}>
                        <button
                          type="button"
                          onClick={() => onOpenSession(getSessionKey(s))}
                          className="flex w-full items-center gap-3 rounded-control px-2 py-2 text-start transition-colors hover:bg-subtle"
                        >
                          {isSessionAppId(sessionAppOf(s)) && <AppGlyph app={sessionAppOf(s) as SessionAppId} size={16} badgeClassName="bg-app" />}
                          <span className="min-w-0 flex-1 truncate text-body text-fg-1">{treeTitle(s)}</span>
                          <span className="max-w-[30%] shrink-0 truncate text-caption text-fg-3">{loc.projectName}</span>
                          <span className="w-[72px] shrink-0 text-end text-caption tabular-nums text-fg-3">
                            {last ? formatRelativeTime(last, t) : ""}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </Card>
            </>
          )}
        </div>
      </div>
    </>
  );
}

function Card({ title, sub, action, children }: { title: string; sub?: string; action?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="rounded-panel border border-border bg-surface p-4">
      <header className="mb-3 flex items-baseline gap-2">
        <h2 className="m-0 text-body font-semibold text-fg-1">{title}</h2>
        {sub && <span className="text-caption text-fg-3">{sub}</span>}
        <div className="ms-auto">{action}</div>
      </header>
      {children}
    </section>
  );
}

function StatTile({ label, value, delta, onClick }: { label: string; value?: number; delta?: string; onClick?: () => void }) {
  const body = (
    <>
      <div className="text-caption text-fg-2">{label}</div>
      <div className="mt-1 text-[24px] font-semibold leading-8 tabular-nums text-fg-1">{value === undefined ? "—" : compact(value)}</div>
      {delta && <div className="mt-0.5 text-caption tabular-nums text-fg-3">{delta}</div>}
    </>
  );
  const cls = "rounded-panel border border-border bg-surface px-4 py-3 text-start";
  return onClick ? (
    <button type="button" onClick={onClick} className={cn(cls, "transition-colors hover:bg-subtle")}>
      {body}
    </button>
  ) : (
    <div className={cls}>{body}</div>
  );
}

/** 单系列横向条形：数值在条的末端，标签在左 */
function HBars({
  rows,
}: {
  rows: { key: string; label: React.ReactNode; title: string; value: number; onClick?: () => void }[];
}) {
  const max = Math.max(1, ...rows.map((r) => r.value));
  return (
    <ul className="flex flex-col gap-1.5">
      {rows.map((r) => {
        const content = (
          <>
            <span className="w-[38%] shrink-0 truncate text-start text-body text-fg-1" title={r.title}>
              {r.label}
            </span>
            <span className="flex min-w-0 flex-1 items-center gap-2">
              <span className={cn("h-3 rounded-e-[4px]", BAR)} style={{ width: `${(r.value / max) * 85}%`, minWidth: r.value ? 3 : 0 }} />
              <span className="shrink-0 text-caption tabular-nums text-fg-2">{r.value.toLocaleString()}</span>
            </span>
          </>
        );
        return (
          <li key={r.key}>
            {r.onClick ? (
              <button type="button" onClick={r.onClick} title={r.title} className="flex w-full items-center gap-3 rounded-control px-1 py-1 transition-colors hover:bg-subtle">
                {content}
              </button>
            ) : (
              <div className="flex items-center gap-3 px-1 py-1">{content}</div>
            )}
          </li>
        );
      })}
    </ul>
  );
}
