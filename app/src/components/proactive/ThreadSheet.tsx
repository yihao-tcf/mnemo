// 事的详情（右侧抽屉）：一行状态、下一步、卡在哪；时间线（每格一次会话，点了跳到历史会话，标出得出结论的那一格）；
// 打开的问题；相关记忆；变化记录（能撤销）；按钮：在原 Agent 里继续、复制接力提示词、做完了 / 不做了 / 重新打开、合并、改标题。
import { useQuery } from "@tanstack/react-query";
import { Brain, Check, Copy, FileText, GitMerge, Pencil, Play, RotateCcw, Undo2, X } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Sheet, SheetBody, SheetContent, SheetFooter, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { proactiveApi, type ProEvent, type ProThread } from "@/lib/api/proactive";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { AgentIcon, agentLabel, Pill, PRO_KEY, useAgo, useProRefresh, type ProHost } from "./common";

const fmt = (ms: number) => new Date(ms).toLocaleString(undefined, { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" });

export function ThreadStatus({ t: th }: { t: ProThread }) {
  const { t } = useTranslation();
  return (
    <span className="flex items-center gap-1.5">
      <Pill tone={th.status === "waiting" ? "action" : th.status === "done" ? "success" : "neutral"}>{t(`pro.threads.status.${th.status}`)}</Pill>
      {th.horizon === "long" && th.status !== "done" && <Pill tone="route">{t("pro.threads.long", { n: th.days })}</Pill>}
    </span>
  );
}

export function AgentCounts({ agents }: { agents: Record<string, number> }) {
  const list = Object.entries(agents).sort((a, b) => b[1] - a[1]);
  return (
    <span className="flex items-center gap-1.5">
      {list.map(([a, n]) => (
        <span key={a} className="flex items-center gap-0.5 tabular-nums" title={agentLabel(a)}>
          <AgentIcon agent={a} size={12} />
          {list.length > 1 || n > 1 ? <span>×{n}</span> : null}
        </span>
      ))}
    </span>
  );
}

export function ThreadSheet({ id, onClose, host, others }: { id: string | null; onClose: () => void; host: ProHost; others: ProThread[] }) {
  const { t } = useTranslation();
  const ago = useAgo();
  const refresh = useProRefresh();
  const detail = useQuery({ queryKey: [...PRO_KEY, "thread", id], queryFn: () => proactiveApi.thread(id!), enabled: !!id });
  const d = detail.data;
  const th = d?.thread;
  const [renaming, setRenaming] = useState<string | null>(null);
  useEffect(() => setRenaming(null), [id]);

  const act = async (action: string, extra?: Record<string, unknown>, msg?: string) => {
    if (!th) return;
    try {
      const r = await proactiveApi.threadAct(th.threadId, action, extra);
      refresh();
      toast(msg ?? t("pro.toast.saved"), {
        duration: 5000,
        action: { label: t("pro.toast.undo"), onClick: () => void proactiveApi.undo(r.eventId).then(() => { toast.success(t("pro.toast.undone")); refresh(); }).catch((e) => toast.error(extractErrorMessage(e))) },
      });
      if (action === "merge") onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  const touches = (d?.events ?? []).filter((e) => e.kind === "touch" && !e.undone);
  const changes = (d?.events ?? []).filter((e) => e.kind !== "touch");
  const latest = touches.find((e) => e.sessionId);
  const openLoops = (d?.loops ?? []).filter((l) => l.status === "open");
  const closedLoops = (d?.loops ?? []).filter((l) => l.status !== "open");
  const open = th ? ["active", "waiting", "idle"].includes(th.status) : false;

  const resume = async () => {
    if (!latest?.sessionId) return;
    if (await host.onResume(latest.sessionId)) toast.success(t("pro.toast.resumed"));
    else {
      toast.info(t("pro.toast.noSession"));
      host.onOpenSession(latest.sessionId);
    }
  };
  const copyHandoff = async () => {
    if (!th) return;
    try {
      const h = await proactiveApi.handoff(th.threadId);
      await copyText(h.text);
      toast.success(t("pro.toast.copied"));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const undo = async (e: ProEvent) => {
    try {
      const r = await proactiveApi.undo(e.eventId);
      toast.success(t("pro.toast.undone"));
      refresh();
      // 撤销的是「开始跟踪」「移出去单独成一件事」：这件事已经删掉了
      if (r.removed && r.removed === th?.threadId) onClose();
    } catch (err) {
      toast.error(extractErrorMessage(err));
    }
  };

  return (
    <Sheet open={!!id} onOpenChange={(o) => !o && onClose()}>
      <SheetContent width={480} closeLabel={t("pro.drawer.close")} dismissOnOutsideClick aria-describedby={undefined}>
        <SheetHeader className="flex flex-col gap-2 pb-3">
          {th ? (
            <>
              <ThreadStatus t={th} />
              {renaming !== null ? (
                <form
                  className="flex items-center gap-1.5"
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (renaming.trim()) void act("rename", { title: renaming.trim() }, t("pro.toast.renamed"));
                    setRenaming(null);
                  }}
                >
                  <Input autoFocus value={renaming} onChange={(e) => setRenaming(e.target.value)} className="h-8" aria-label={t("pro.drawer.rename")} />
                  <Button size="compact" variant="solid" type="submit">{t("pro.drawer.save")}</Button>
                  <Button size="compact" variant="ghost" type="button" onClick={() => setRenaming(null)}>{t("pro.drawer.cancel")}</Button>
                </form>
              ) : (
                <SheetTitle className="text-[16px] font-semibold leading-6">{th.title}</SheetTitle>
              )}
              <div className="flex flex-wrap items-center gap-2 text-caption text-fg-3">
                <AgentCounts agents={th.agents} />
                <span>· {th.project || "—"}</span>
                <span>· {t("pro.threads.sessions", { n: th.sessions })}</span>
              </div>
            </>
          ) : (
            <SheetTitle className="h-6 w-48 animate-pulse rounded bg-subtle" />
          )}
        </SheetHeader>
        <SheetBody className="flex flex-col gap-5 border-t border-border">
          {th && (
            <>
              <dl className="m-0 grid grid-cols-[64px_1fr] gap-x-3 gap-y-1.5 text-[12.5px]">
                <dt className="text-fg-3">{t("pro.threads.progress")}</dt>
                <dd className="m-0 text-fg-1">{th.progress || "—"}</dd>
                <dt className="text-fg-3">{t("pro.threads.next")}</dt>
                <dd className="m-0 text-fg-1">{th.nextStep || "—"}</dd>
                <dt className="text-fg-3">{t("pro.threads.blocker")}</dt>
                <dd className="m-0 text-fg-1">{th.blocker || "—"}</dd>
                {th.docAnchor && (
                  <>
                    <dt className="text-fg-3">{t("pro.drawer.doc")}</dt>
                    <dd className="m-0 flex items-center gap-1 truncate text-fg-2"><FileText className="h-3.5 w-3.5 shrink-0" />{th.docAnchor.split("/").slice(-1)[0]}</dd>
                  </>
                )}
              </dl>
              {th.closeNote && !open && <div className="border-s-2 border-border-strong ps-2.5 text-[12.5px] text-fg-2">「{th.closeNote}」</div>}

              {openLoops.length > 0 && (
                <section className="flex flex-col gap-1.5">
                  <h3 className="m-0 text-body font-semibold">{t("pro.drawer.loops")}</h3>
                  {openLoops.map((l) => (
                    <div key={l.loopId} className="flex items-start gap-2 text-[12.5px]">
                      <Pill tone={l.kind === "ask" ? "action" : "warning"}>{t(`pro.kinds.${l.kind}`)}</Pill>
                      <span className="text-fg-1">{l.text}{l.dueOn ? `（${l.dueOn}）` : ""}</span>
                    </div>
                  ))}
                </section>
              )}

              <section className="flex flex-col gap-2">
                <h3 className="m-0 flex items-baseline gap-2 text-body font-semibold">
                  {t("pro.drawer.timeline")}
                  <span className="text-caption font-normal text-fg-3">{t("pro.drawer.timelineHint")}</span>
                </h3>
                <ol className="relative m-0 flex list-none flex-col gap-1 ps-[18px] before:absolute before:bottom-2 before:start-[7px] before:top-2 before:w-px before:bg-border">
                  {touches.map((e) => {
                    const hl = e.eventId === d?.conclusionEventId;
                    const [title, ...rest] = (e.text ?? "").split("：");
                    return (
                      <li key={e.eventId} className="group relative">
                        <span className={cn("absolute -start-[15px] top-[11px] h-[7px] w-[7px] rounded-full border-[1.5px] border-border-strong bg-app", hl && "border-action bg-action")} />
                        <button type="button" className="flex w-full flex-col gap-0.5 rounded-[8px] px-1.5 py-1 text-start hover:bg-subtle" onClick={() => e.sessionId && host.onOpenSession(e.sessionId)}>
                          <span className="flex items-center gap-1.5 text-[12.5px] font-semibold">
                            <AgentIcon agent={e.agent} size={12} />
                            {agentLabel(e.agent)}
                            <span className="font-normal text-fg-3">· {fmt(e.at)}</span>
                            {hl && <Pill tone="success">{t("pro.drawer.conclusion")}</Pill>}
                          </span>
                          <span className="text-[12.5px] text-fg-1">{title}</span>
                          {rest.length > 0 && <span className="text-[12.5px] text-fg-2">{rest.join("：")}</span>}
                        </button>
                        {open && e.sessionId && touches.length > 1 && (
                          <button
                            type="button"
                            title={t("pro.drawer.moveOutTip")}
                            className="absolute end-1 top-1 hidden rounded-control px-1.5 py-0.5 text-caption text-fg-3 hover:bg-selected hover:text-fg-1 group-hover:block"
                            onClick={() => void act("moveSession", { sessionId: e.sessionId }, t("pro.toast.moved"))}
                          >
                            {t("pro.drawer.moveOut")}
                          </button>
                        )}
                      </li>
                    );
                  })}
                </ol>
              </section>

              {(d?.memories.length ?? 0) > 0 && (
                <section className="flex flex-col gap-1">
                  <h3 className="m-0 text-body font-semibold">{t("pro.drawer.memories")}</h3>
                  {d!.memories.map((m) => (
                    <button key={m.memoryId} type="button" className="flex items-center gap-1.5 truncate rounded-control px-1 py-0.5 text-start text-[12.5px] text-action-text hover:bg-subtle" onClick={() => host.onNavigate({ page: "memory", tab: "all", memoryId: m.memoryId })}>
                      <Brain className="h-3.5 w-3.5 shrink-0" strokeWidth={1.7} />
                      <span className={cn("truncate", m.status !== "active" && "line-through opacity-70")}>{m.title}</span>
                    </button>
                  ))}
                </section>
              )}

              {closedLoops.length > 0 && (
                <section className="flex flex-col gap-1">
                  <h3 className="m-0 text-body font-semibold text-fg-2">{t("pro.drawer.loopResolved")}</h3>
                  {closedLoops.map((l) => (
                    <div key={l.loopId} className="text-[12.5px] text-fg-3 line-through decoration-fg-3/50">{l.text}</div>
                  ))}
                </section>
              )}

              {changes.length > 0 && (
                <section className="flex flex-col gap-1">
                  <h3 className="m-0 text-body font-semibold">{t("pro.drawer.changes")}</h3>
                  {changes.slice(0, 20).map((e) => (
                    <div key={e.eventId} className="flex items-start gap-2 text-[12px] text-fg-2">
                      <span className="shrink-0 tabular-nums text-fg-3">{fmt(e.at)}</span>
                      <span className="shrink-0 text-fg-3">{t(`pro.drawer.by.${e.actor}`, { defaultValue: e.actor })}</span>
                      <span className={cn("min-w-0 flex-1", e.undone && "line-through opacity-60")}>{e.text}</span>
                      {e.undoable && !e.undone && (
                        <button type="button" className="flex shrink-0 items-center gap-0.5 text-action-text hover:underline" onClick={() => void undo(e)}>
                          <Undo2 className="h-3 w-3" />
                          {t("pro.drawer.undo")}
                        </button>
                      )}
                      {e.undone && <span className="shrink-0 text-fg-3">{t("pro.drawer.undone")}</span>}
                    </div>
                  ))}
                </section>
              )}

              <p className="m-0 text-caption text-fg-3">
                {t("pro.drawer.maintained")} {th.userLocked.length > 0 && t("pro.drawer.locked")} {th.lastTouchedAt ? `· ${ago(th.lastTouchedAt)}` : ""}
              </p>
            </>
          )}
        </SheetBody>
        {th && (
          <SheetFooter className="flex-wrap justify-start">
            {latest?.sessionId && (
              <Button size="compact" variant="solid" onClick={() => void resume()}>
                <Play className="h-3.5 w-3.5" />
                {t("pro.drawer.resume")}
              </Button>
            )}
            <Button size="compact" variant="neutral" onClick={() => void copyHandoff()}>
              <Copy className="h-3.5 w-3.5" />
              {t("pro.drawer.copyHandoff")}
            </Button>
            {open ? (
              <>
                <Button size="compact" variant="neutral" onClick={() => void act("done", undefined, t("pro.toast.done"))}>
                  <Check className="h-3.5 w-3.5" />
                  {t("pro.drawer.done")}
                </Button>
                <Button size="compact" variant="neutral" onClick={() => void act("drop", undefined, t("pro.toast.drop"))}>
                  <X className="h-3.5 w-3.5" />
                  {t("pro.drawer.drop")}
                </Button>
              </>
            ) : (
              th.status !== "merged" && (
                <Button size="compact" variant="neutral" onClick={() => void act("reopen", undefined, t("pro.toast.reopened"))}>
                  <RotateCcw className="h-3.5 w-3.5" />
                  {t("pro.drawer.reopen")}
                </Button>
              )
            )}
            {open && others.length > 0 && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button size="compact" variant="ghost">
                    <GitMerge className="h-3.5 w-3.5" />
                    {t("pro.drawer.merge")}
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="max-h-[320px] w-72 overflow-y-auto">
                  <DropdownMenuLabel className="text-caption font-normal text-fg-3">{t("pro.drawer.mergeHint")}</DropdownMenuLabel>
                  {others.map((o) => (
                    <DropdownMenuItem key={o.threadId} onSelect={() => void act("merge", { into: o.threadId }, t("pro.toast.merged"))}>
                      <span className="truncate">{o.title}</span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
            <Button size="compact" variant="ghost" onClick={() => setRenaming(th.title)}>
              <Pencil className="h-3.5 w-3.5" />
              {t("pro.drawer.rename")}
            </Button>
          </SheetFooter>
        )}
      </SheetContent>
    </Sheet>
  );
}
