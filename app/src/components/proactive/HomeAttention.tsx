// 首页输入框下面（09 第十节第 2 小节）：最多 3 条注意力最大的——先取「需要你」按分数排的，不够用 55 分以上的建议补；
// 每条一行：类型、所属项目（工作区 / 文件夹，只标出来区分、不筛选）、标题、来源（哪个 Agent、什么时间）、一个主按钮；最后一行「主动 · 全部 N 项 →」。一条都没有就整块不显示。
import { useQuery } from "@tanstack/react-query";
import { ArrowRight } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { ChatTarget } from "@/lib/api/chat";
import { proactiveApi } from "@/lib/api/proactive";
import { actionLabel, AgentIcon, KindTag, PRO_KEY, useAgo, useCardAction, type ProHost } from "./common";
import { ProjectTag } from "./projects";

export function HomeAttention({ onNavigate, onOpenSession, onResume }: { onNavigate: (t: ChatTarget) => void; onOpenSession: (id: string) => void; onResume: (id: string) => Promise<boolean> }) {
  const { t } = useTranslation();
  const ago = useAgo();
  const q = useQuery({ queryKey: [...PRO_KEY, "home"], queryFn: proactiveApi.home, refetchInterval: 60_000 });
  const host = useMemo<ProHost>(
    () => ({ onNavigate, onOpenSession, onResume, onOpenThread: (id) => onNavigate({ page: "proactive", thread: id }) }),
    [onNavigate, onOpenSession, onResume],
  );
  const act = useCardAction(host);
  const items = q.data?.items ?? [];
  if (!items.length) return null;
  // 几条来自不同项目时，没有项目的那条也标「不属于某个项目」，免得看着像跟上一条同一个项目
  const mixed = new Set(items.map((c) => c.source.projectKey ?? "")).size > 1;
  return (
    <section aria-label={t("pro.title")} className="flex flex-col gap-1 rounded-[14px] border border-border bg-surface p-2">
      {items.map((c) => {
        const primary = c.actions?.[0];
        return (
          <div key={c.cardId} className="flex min-w-0 items-center gap-2.5 rounded-[10px] px-2.5 py-1.5 hover:bg-subtle">
            <KindTag kind={c.kind} />
            {(c.source.project || mixed) && <ProjectTag label={c.source.project} />}
            <button type="button" className="min-w-0 flex-1 truncate text-start text-body text-fg-1" onClick={() => (c.threadId ? host.onOpenThread(c.threadId) : onNavigate({ page: "proactive", proTab: c.grp === "idea" ? "ideas" : "needs" }))}>
              {c.title}
            </button>
            <span className="hidden shrink-0 items-center gap-1.5 text-caption text-fg-3 sm:flex">
              {c.source.agent && <AgentIcon agent={c.source.agent} size={12} />}
              {[c.source.agentName, ago(c.source.at)].filter(Boolean).join(" · ")}
            </span>
            {primary && (
              <Button size="compact" variant="neutral" onClick={() => void act(c, primary)}>
                {actionLabel(t, c.kind, primary)}
              </Button>
            )}
          </div>
        );
      })}
      <div className="flex justify-end px-2.5 pt-0.5">
        <button type="button" className="flex items-center gap-1 text-caption text-action-text hover:underline" onClick={() => onNavigate({ page: "proactive" })}>
          {t("pro.home.all", { n: q.data?.total ?? items.length })}
          <ArrowRight className="h-3 w-3" />
        </button>
      </div>
    </section>
  );
}
