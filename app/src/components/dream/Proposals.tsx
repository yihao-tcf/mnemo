// Dreaming 生成的待确认提议：USER / SOUL / AGENTS / IDENTITY 的 Diff 提议，
// 来源正面冲突时的 memory_conflict 裁决项，观察整合对人工记录的 memory_edit 修改建议，
// 以及问题页对人工 Wiki 段落的 wiki_edit 修改、给旧页补问题的 wiki_question（08；2026-12-11 起补问题直接写上，这类只剩历史记录）。
// 智忆绝不直接改写契约文件和人工记录：这里批准后才落盘。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, FileDiff, Loader2, PenLine, Scale, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { DiffView, Empty, Loading, MarkdownEditor, Pill, fmtTime } from "@/components/brain/common";
import { agentLabel } from "@/components/memories/MemorySettings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { brainApi, type DreamProposal } from "@/lib/api/brain";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export const PROFILE_KINDS: DreamProposal["kind"][] = ["user_md", "identity_md", "soul_md", "agents_md"];

export function ProposalList({
  kinds,
  status = "pending",
  dreamId,
  target,
  emptyHint,
  onOpenMemory,
}: {
  kinds?: DreamProposal["kind"][];
  status?: string;
  dreamId?: string;
  /** 只看改某个文件的（如某页 Wiki 的 rel 路径） */
  target?: string;
  emptyHint?: string;
  onOpenMemory?: (id: string) => void;
}) {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: ["brain", "proposals", status, dreamId ?? ""], queryFn: () => brainApi.dreamProposals(status === "all" ? undefined : status, dreamId) });
  const list = (q.data ?? []).filter((p) => (!kinds || kinds.includes(p.kind)) && (!target || p.target === target));
  if (q.isLoading) return <Loading />;
  if (q.isError) return <Notice tone="danger" title={extractErrorMessage(q.error)} />;
  if (!list.length) return <Empty icon={<Scale className="h-6 w-6" />} title={t("brain.proposals.empty")} hint={emptyHint} />;
  return (
    <div className="flex flex-col gap-3">
      {list.map((p) => (
        <ProposalCard key={p.id} p={p} onOpenMemory={onOpenMemory} />
      ))}
    </div>
  );
}

/** 对话里生成的提议：按 ID 显示（处理过的也显示结果） */
export function ProposalById({ id }: { id: string }) {
  const q = useQuery({ queryKey: ["brain", "proposals", "all", ""], queryFn: () => brainApi.dreamProposals(undefined), staleTime: 5_000 });
  const p = (q.data ?? []).find((x) => x.id === id);
  if (q.isLoading) return <Loading />;
  if (!p) return null;
  return <ProposalCard p={p} />;
}

export function ProposalCard({ p, onOpenMemory }: { p: DreamProposal; onOpenMemory?: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.proposals";
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(p.body.after ?? "");
  const [choice, setChoice] = useState<number | null>(null);
  /** 拒绝时可写原因：进否决账本，Dreaming 以后不再提同样的修改 */
  const [rejecting, setRejecting] = useState(false);
  const [note, setNote] = useState("");
  const pending = p.status === "pending";
  const resolve = async (approve: boolean, opts?: { content?: string; choice?: number; note?: string }) => {
    setBusy(true);
    try {
      const r = await brainApi.resolveProposal(p.id, approve, opts);
      toast.success(r.message);
      void queryClient.invalidateQueries({ queryKey: ["brain"] });
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const conflict = p.kind === "memory_conflict";
  return (
    <article className={cn("flex flex-col gap-2.5 rounded-panel border bg-surface p-3.5", pending ? "border-border" : "border-border opacity-70")}>
      <header className="flex items-start gap-2">
        {conflict ? <Scale className="mt-0.5 h-4 w-4 shrink-0 text-warning-text" /> : <FileDiff className="mt-0.5 h-4 w-4 shrink-0 text-action-text" />}
        <div className="min-w-0 flex-1">
          <div className="text-body font-semibold">{p.title}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-caption text-fg-3">
            <Pill tone={conflict ? "warning" : "action"}>{t(`${k}.kinds.${p.kind}`)}</Pill>
            {p.kind === "memory_edit" && onOpenMemory ? (
              <button type="button" className="font-mono text-action-text hover:underline" onClick={() => onOpenMemory(p.target)}>
                {p.target}
              </button>
            ) : (
              !conflict && <span className="font-mono">{p.target}</span>
            )}
            <span>{fmtTime(p.createdAt)}</span>
            {p.dreamId === "chat" || p.dreamId === "bootstrap" ? <span>{t(`${k}.source.${p.dreamId}`)}</span> : <span className="font-mono">{p.dreamId}</span>}
            {!pending && <Pill tone={p.status === "approved" ? "success" : "neutral"}>{t(`${k}.status.${p.status}`)}</Pill>}
          </div>
        </div>
      </header>
      {p.reason && <p className="m-0 whitespace-pre-wrap text-body text-fg-2">{p.reason}</p>}
      {p.kind === "wiki_delete" && p.body.mergedInto && <p className="m-0 text-caption text-fg-3">{t(`${k}.mergedInto`, { title: p.body.mergedInto })}</p>}
      {p.status === "rejected" && p.resolveNote && <p className="m-0 text-caption text-fg-3">{t(`${k}.rejectedBecause`, { note: p.resolveNote })}</p>}
      {conflict ? (
        <div className="flex flex-col gap-2">
          {p.body.conflictPoint && (
            <div className="rounded-control border border-warning/30 bg-warning-soft/50 px-2.5 py-1.5 text-caption text-fg-2">
              <span className="font-medium text-warning-text">{t(`${k}.conflictPoint`)}：</span>
              {p.body.conflictPoint}
            </div>
          )}
          {(p.body.memories ?? []).map((m) => (
            <button key={m.id} type="button" onClick={() => onOpenMemory?.(m.id)} className="flex flex-col gap-1 rounded-control border border-border px-2.5 py-2 text-start hover:bg-subtle">
              <div className="flex w-full items-center gap-2">
                <span className="font-mono text-[11px] text-fg-3">{m.id}</span>
                <span className="min-w-0 flex-1 truncate text-body font-medium">{m.title}</span>
                {m.date && <span className="text-caption tabular-nums text-fg-3">{m.date}</span>}
                <Pill>{t(`mem.owners.${m.owner}`, { defaultValue: m.owner })}</Pill>
                {m.agent && <span className="text-caption text-fg-3">{agentLabel(m.agent)}</span>}
              </div>
              {m.description && <p className="m-0 line-clamp-2 text-caption text-fg-2">{m.description}</p>}
            </button>
          ))}
          {pending && (
            <fieldset className="m-0 flex flex-col gap-1 border-0 p-0">
              <legend className="mb-1 text-caption font-medium text-fg-2">{t(`${k}.pickOne`)}</legend>
              {(p.body.options ?? []).map((o, i) => (
                <label key={i} className="flex cursor-pointer items-center gap-2 rounded-control px-2 py-1 text-body hover:bg-subtle">
                  <input type="radio" name={`choice-${p.id}`} checked={choice === i} onChange={() => setChoice(i)} className="accent-[var(--action-bg)]" />
                  <span>{o.label}</span>
                  {p.body.recommendedId && o.action === "keep" && o.id === p.body.recommendedId && <Pill tone="action">{t(`${k}.recommended`)}</Pill>}
                </label>
              ))}
            </fieldset>
          )}
        </div>
      ) : editing ? (
        <MarkdownEditor ariaLabel={t(`${k}.editAria`)} value={draft} onChange={setDraft} rows={16} />
      ) : (
        <DiffView lines={p.body.diff ?? []} />
      )}
      {pending && (
        <footer className="flex flex-wrap items-center gap-1.5">
          {conflict ? (
            <Button size="compact" variant="solid" disabled={busy || choice === null} onClick={() => choice !== null && void resolve(true, { choice })}>
              {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
              {t(`${k}.decide`)}
            </Button>
          ) : (
            <>
              <Button size="compact" variant="solid" disabled={busy} onClick={() => void resolve(true, editing ? { content: draft } : undefined)}>
                {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
                {editing ? t(`${k}.approveEdited`) : p.kind === "wiki_delete" ? t(`${k}.approveDelete`) : t(`${k}.approve`)}
              </Button>
              {/* 删除整页没有「先改再采纳」 */}
              {p.kind !== "wiki_delete" && (
                <Button size="compact" variant="neutral" disabled={busy} onClick={() => setEditing((v) => !v)}>
                  <PenLine className="h-3.5 w-3.5" />
                  {editing ? t(`${k}.showDiff`) : t(`${k}.editFirst`)}
                </Button>
              )}
            </>
          )}
          <Button size="compact" variant="quiet" disabled={busy} aria-expanded={rejecting} onClick={() => setRejecting((v) => !v)}>
            <X className="h-3.5 w-3.5" />
            {t(`${k}.reject`)}
          </Button>
        </footer>
      )}
      {pending && rejecting && (
        <div className="flex flex-wrap items-center gap-1.5">
          <Input
            className="min-w-[240px] flex-1"
            aria-label={t(`${k}.rejectReason`)}
            placeholder={t(`${k}.rejectReasonPlaceholder`)}
            value={note}
            maxLength={200}
            autoFocus
            onChange={(e) => setNote(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) void resolve(false, { note: note.trim() || undefined });
            }}
          />
          <Button size="compact" variant="neutral" disabled={busy} onClick={() => void resolve(false, { note: note.trim() || undefined })}>
            {t(`${k}.confirmReject`)}
          </Button>
        </div>
      )}
    </article>
  );
}
