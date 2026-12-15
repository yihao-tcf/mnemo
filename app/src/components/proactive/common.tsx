// 主动层的公共部件：Agent 图标、类型标签、相对时间、卡片，以及卡片按钮的处理（主动页、首页共用）。
import { useQueryClient } from "@tanstack/react-query";
import { ArrowRight, Check, Copy, Eye, FileText, Plus, Reply, Sparkles } from "lucide-react";
import { useCallback, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import type { AppId } from "@/lib/api";
import type { ChatTarget } from "@/lib/api/chat";
import { proactiveApi, type CardAction, type CardKind, type ProCard } from "@/lib/api/proactive";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

/** 主动层的查询都挂在这个前缀下，动作之后一起刷新 */
export const PRO_KEY = ["proactive"] as const;

export function useProRefresh() {
  const qc = useQueryClient();
  return useCallback(() => {
    void qc.invalidateQueries({ queryKey: PRO_KEY });
  }, [qc]);
}

/** Agent 图标：认识的用品牌图标，不认识的用首字母 */
export function AgentIcon({ agent, size = 14, className }: { agent?: string | null; size?: number; className?: string }) {
  if (!agent) return null;
  if (agent in APP_DISPLAY_NAME) return <AppGlyph app={agent as AppId} size={size} badgeClassName="bg-surface" className={className} />;
  return (
    <span aria-hidden="true" className={cn("inline-flex shrink-0 items-center justify-center rounded-[5px] bg-subtle text-[10px] font-semibold uppercase text-fg-2", className)} style={{ width: size + 2, height: size + 2 }}>
      {agent.slice(0, 1)}
    </span>
  );
}

export const agentLabel = (agent?: string | null) => (agent ? ((APP_DISPLAY_NAME as Record<string, string>)[agent] ?? agent) : "");

const KIND_TONE: Record<string, string> = {
  ask: "bg-action-soft text-action-text",
  promise: "bg-warning-soft text-warning-text",
  looks_done: "bg-success-soft text-success-text",
  basis_changed: "bg-danger-soft text-danger-text",
  stalled: "bg-route-soft text-route-text",
  learned: "bg-stack-soft text-stack-text",
  dream: "bg-stack-soft text-stack-text",
  skill: "bg-stack-soft text-stack-text",
};

export function KindTag({ kind, className }: { kind: CardKind | string; className?: string }) {
  const { t } = useTranslation();
  return (
    <span className={cn("inline-flex h-5 shrink-0 items-center rounded-[6px] px-1.5 text-[11.5px] font-medium", KIND_TONE[kind] ?? "bg-direct-soft text-direct-text", className)}>
      {t(`pro.kinds.${kind}`, { defaultValue: kind })}
    </span>
  );
}

export function Pill({ children, tone = "neutral" }: { children: ReactNode; tone?: "neutral" | "action" | "route" | "success" | "warning" }) {
  const cls = {
    neutral: "bg-subtle text-fg-2",
    action: "bg-action-soft text-action-text",
    route: "bg-route-soft text-route-text",
    success: "bg-success-soft text-success-text",
    warning: "bg-warning-soft text-warning-text",
  }[tone];
  return <span className={cn("inline-flex h-5 shrink-0 items-center rounded-[6px] px-1.5 text-[11.5px] font-medium", cls)}>{children}</span>;
}

/** 相对时间：刚刚 / N 分钟前 / N 小时前 / N 天前 */
export function useAgo() {
  const { t } = useTranslation();
  return useCallback(
    (ms?: number | null) => {
      if (!ms) return "";
      const d = Date.now() - ms;
      if (d < 60_000) return t("pro.ago.justNow");
      if (d < 3_600_000) return t("pro.ago.minutes", { n: Math.floor(d / 60_000) });
      if (d < 86_400_000) return t("pro.ago.hours", { n: Math.floor(d / 3_600_000) });
      return t("pro.ago.days", { n: Math.floor(d / 86_400_000) });
    },
    [t],
  );
}

/** 卡片按钮在主动页 / 首页能做的跳转 */
export interface ProHost {
  onNavigate: (t: ChatTarget) => void;
  /** 打开历史会话里的某段（会话 ID 是 `<agent>:<id>`） */
  onOpenSession: (sessionId: string) => void;
  /** 在原 Agent 里继续（恢复命令）；找不到会话时返回 false */
  onResume: (sessionId: string) => Promise<boolean>;
  /** 打开事的详情 */
  onOpenThread: (threadId: string) => void;
}

/** 按钮文案：有的类型同一个动作说法不一样 */
export function actionLabel(t: (k: string, o?: Record<string, unknown>) => string, kind: string, a: CardAction): string {
  if (kind === "looks_done" && a === "done") return t("pro.actions.doneConfirm");
  if (kind === "looks_done" && a === "keep") return t("pro.actions.notYet");
  if (kind === "learned" && a === "dismiss") return t("pro.actions.dismissToday");
  return t(`pro.actions.${a}`);
}

const ICONS: Partial<Record<CardAction, typeof Check>> = {
  answer: Reply,
  done: Check,
  view: Eye,
  open: ArrowRight,
  handoff: Copy,
  track: Plus,
  rule: FileText,
  skill: FileText,
  review: ArrowRight,
};

/** 卡片按钮的处理：先跳转 / 复制，再告诉后端；能撤销的弹带「撤销」的提示 */
export function useCardAction(host: ProHost) {
  const { t } = useTranslation();
  const refresh = useProRefresh();
  return useCallback(
    async (card: ProCard, action: CardAction) => {
      try {
        if (action === "answer") {
          // 没能在原 Agent 里打开那段会话（没有恢复命令 / 没有会话）：只帮你跳过去看，卡片留着——你还没回答
          const sid = card.source.sessionId;
          if (!sid) {
            if (card.threadId) host.onOpenThread(card.threadId);
            return;
          }
          if (!(await host.onResume(sid))) {
            toast.info(t("pro.toast.noSession"));
            host.onOpenSession(sid);
            return;
          }
        } else if ((action === "view" || action === "open") && card.threadId) {
          host.onOpenThread(card.threadId);
        } else if (action === "view" && card.source.sessionId) {
          host.onOpenSession(card.source.sessionId);
        } else if (action === "review") {
          host.onNavigate({ page: "memory", tab: "all" });
        } else if (action === "handoff" && card.threadId) {
          const h = await proactiveApi.handoff(card.threadId);
          await copyText(h.text);
          toast.success(t("pro.toast.copied"));
        }
        const r = await proactiveApi.cardAct(card.cardId, action);
        refresh();
        if (action === "track" && r.threadId) {
          toast.success(t("pro.toast.track"));
          host.onOpenThread(r.threadId);
          return;
        }
        if (action === "rule" || action === "skill") {
          toast(t("pro.toast.proposal"), { action: { label: t("pro.actions.open"), onClick: () => host.onNavigate({ page: "dream" }) }, duration: 6000 });
          return;
        }
        const undoable: Partial<Record<CardAction, string>> = { dismiss: "dismiss", mute: "mute", done: "done", keep: "keep", drop: "drop", nope: "nope" };
        const msg = undoable[action];
        if (msg) {
          toast(t(`pro.toast.${msg}`), {
            duration: 5000,
            action: {
              label: t("pro.toast.undo"),
              onClick: () =>
                void proactiveApi
                  .undo(r.eventId)
                  .then(() => {
                    toast.success(t("pro.toast.undone"));
                    refresh();
                  })
                  .catch((e) => toast.error(extractErrorMessage(e))),
            },
          });
        } else if (action === "more") {
          toast.success(t("pro.toast.more"));
        }
      } catch (e) {
        toast.error(extractErrorMessage(e));
      }
    },
    [host, refresh, t],
  );
}

/** 一张卡片：类型、来源、分数、标题、原话 / 理由、按钮（第一个是主按钮，「别再提醒这类」「不感兴趣」靠右） */
export function CardView({ card, onAct, onOpenThread, compact }: { card: ProCard; onAct: (c: ProCard, a: CardAction) => void; onOpenThread?: (id: string) => void; compact?: boolean }) {
  const { t } = useTranslation();
  const ago = useAgo();
  const actions = card.actions ?? [];
  const idea = card.grp === "idea";
  const isRight = (a: CardAction) => a === "mute" || a === "nope";
  const right = actions.filter(isRight);
  const left = actions.filter((a) => !isRight(a));
  const src = card.source;
  return (
    <article className={cn("flex flex-col gap-2 rounded-[12px] border border-border bg-surface px-4 py-3.5", compact && "px-3.5 py-3")} aria-label={card.title}>
      <div className="flex min-w-0 items-center gap-2">
        <KindTag kind={card.kind} />
        <span className="flex min-w-0 items-center gap-1.5 text-caption text-fg-3">
          {src.agent && <AgentIcon agent={src.agent} size={13} />}
          <span className="truncate">{[src.agentName, src.project, ago(src.at)].filter(Boolean).join(" · ")}</span>
        </span>
        <span className="ms-auto shrink-0 text-[11px] tabular-nums text-fg-3">{t("pro.needs.score", { n: card.score })}</span>
      </div>
      <div className="text-[13.5px] font-semibold leading-5 text-fg-1">{card.title}</div>
      {card.quote ? (
        <div className="border-s-2 border-border-strong ps-2.5 text-[12.5px] text-fg-2">「{card.quote}」</div>
      ) : card.reason ? (
        <div className="text-[12.5px] leading-5 text-fg-2">{card.reason}</div>
      ) : null}
      {card.quote && card.reason && !card.reason.includes(card.quote.slice(0, 16)) && <div className="text-caption text-fg-3">{card.reason}</div>}
      {actions.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
          {left.map((a, i) => {
            const Icon = ICONS[a];
            const label = actionLabel(t, card.kind, a);
            return (
              <Button key={a} size="compact" variant={i === 0 ? "solid" : "neutral"} onClick={() => onAct(card, a)}>
                {i === 0 && Icon && <Icon className="h-3.5 w-3.5" />}
                {i === 0 && idea ? t("pro.actions.doPrefix", { label }) : label}
              </Button>
            );
          })}
          <span className="flex-1" />
          {card.threadId && onOpenThread && !idea && card.kind !== "learned" && (
            <button type="button" className="text-caption text-action-text hover:underline" onClick={() => onOpenThread(card.threadId!)}>
              {t("pro.needs.inThread")}
            </button>
          )}
          {right.map((a) => (
            <Button key={a} size="compact" variant="ghost" onClick={() => onAct(card, a)}>
              {actionLabel(t, card.kind, a)}
            </Button>
          ))}
        </div>
      )}
    </article>
  );
}

export function EmptyState({ icon, title, hint }: { icon?: ReactNode; title: string; hint?: string }) {
  return (
    <div className="flex flex-col items-center gap-2 rounded-[12px] border border-dashed border-border-strong px-6 py-12 text-center">
      <span className="text-fg-3">{icon ?? <Sparkles className="h-5 w-5" strokeWidth={1.6} />}</span>
      <p className="m-0 text-body font-medium text-fg-1">{title}</p>
      {hint && <p className="m-0 max-w-[460px] text-caption text-fg-3">{hint}</p>}
    </div>
  );
}
