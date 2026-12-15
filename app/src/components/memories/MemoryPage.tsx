// 记忆页：Agent 原始记忆、全部记忆、Wiki 等分页，标题都是「记忆」。
//   全部记忆 —— 左侧树（项目 → 层 → 类型 → 条目，搜索、来源、状态和层筛选，见 AllMemoryTree），右侧详情：编辑、标注、恢复、取代；
//              人工新建；人工合成观察（08）。观察的详情：当前结论、演变、依据（摘录 + 来源）、证据数、新鲜度、改写记录
//   原生文件 —— 原来的 Agent 记忆文件阅读（在 App.tsx 里，带侧栏）
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Archive, ArchiveRestore, Brain, Check, FileText, Import, Layers, Loader2, Pencil, Plus, RotateCcw, Sparkles, ThumbsDown, ThumbsUp, X } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ImportBadge, MemoryImportDialog } from "@/components/memories/MemoryImportDialog";
import { agentLabel } from "@/components/memories/MemorySettings";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { TopBarTitle } from "@/components/shell/TopBar";
import { MismatchBadge, Pill } from "@/components/brain/common";
import { WikiView } from "@/components/wiki/WikiView";
import { brainApi } from "@/lib/api/brain";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input, fieldClass } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { MEMORY_KINDS, memoriesApi, type Activation, type MemoryDraft, type MemoryItem, type MemoryKind, type MemoryOwner, type ObservationDetail } from "@/lib/api/memories";
import { importedFrom } from "@/lib/memoryImport";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export type MemoryTab = "wiki" | "all" | "native";
const TABS: MemoryTab[] = ["native", "wiki", "all"];

export function MemoryTabs({ value, onChange }: { value: MemoryTab; onChange: (v: MemoryTab) => void }) {
  const { t } = useTranslation();
  return <SegmentedControl<MemoryTab> size="sm" aria-label={t("mem.page.title")} value={value} onValueChange={onChange} items={TABS.map((v) => ({ value: v, label: t(`mem.page.tabs.${v}`) }))} />;
}

/** 打开会话：evidence 里的 sessionId 是「Agent:会话 ID」的身份串 */
export interface SessionOpener {
  hasSession: (key: string) => boolean;
  sessionKeyOf: (identity: string) => string | undefined;
  onOpenSession: (key: string, messageIndex?: number) => void;
}

const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const todayStr = () => ymd(new Date());

export function MemoryPage({
  tab,
  onTabChange,
  opener,
  selected,
  onSelect,
}: {
  tab: Exclude<MemoryTab, "native">;
  onTabChange: (t: MemoryTab) => void;
  opener: SessionOpener;
  /** 全部记忆：左侧树里选中的条目（树在 App 的侧栏里，见 AllMemoryTree） */
  selected: string | null;
  onSelect: (id: string | null) => void;
}) {
  const { t } = useTranslation();
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [importing, setImporting] = useState(false);
  /** 合成观察：预先选好的依据 */
  const [synth, setSynth] = useState<MemoryItem[] | null>(null);
  if (tab === "wiki") return <WikiView tabs={<MemoryTabs value={tab} onChange={onTabChange} />} opener={opener} />;
  return (
    <>
      <TopBarTitle
        icon={<Brain className="h-4 w-4" strokeWidth={1.6} />}
        title={t("mem.page.title")}
        tabs={<MemoryTabs value={tab} onChange={onTabChange} />}
        actions={
          tab === "all" ? (
            <div className="flex items-center gap-1.5">
              <Button size="compact" variant="neutral" onClick={() => setImporting(true)}>
                <Import className="h-3.5 w-3.5" />
                {t("mem.import.button")}
              </Button>
              <Button size="compact" variant="neutral" onClick={() => setSynth([])}>
                <Sparkles className="h-3.5 w-3.5" />
                {t("eng.synth.button")}
              </Button>
              <Button size="compact" variant="solid" onClick={() => setEditor({ mode: "create" })}>
                <Plus className="h-3.5 w-3.5" />
                {t("mem.page.newMemory")}
              </Button>
            </div>
          ) : undefined
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto">
        {selected ? (
          <div className="mx-auto w-full max-w-[860px] px-2 py-2">
            <MemoryDetail
              key={selected}
              id={selected}
              opener={opener}
              onClose={() => onSelect(null)}
              onOpen={onSelect}
              onEdit={(item, supersede) => setEditor({ mode: supersede ? "supersede" : "edit", item })}
              onSynthesize={(item) => setSynth([item])}
            />
          </div>
        ) : (
          <div className="flex h-full items-center justify-center text-body text-fg-3">{t("mem.page.pick")}</div>
        )}
      </div>
      {editor && (
        <MemoryEditor
          state={editor}
          onClose={() => setEditor(null)}
          onSaved={(m) => {
            setEditor(null);
            onSelect(m.memoryId);
          }}
        />
      )}
      {synth && (
        <SynthesizeDialog
          initial={synth}
          onClose={() => setSynth(null)}
          onSaved={(m) => {
            setSynth(null);
            onSelect(m.memoryId);
          }}
        />
      )}
      {importing && (
        <MemoryImportDialog
          onClose={() => setImporting(false)}
          onImported={(first) => {
            setImporting(false);
            if (first) onSelect(first.memoryId);
          }}
        />
      )}
    </>
  );
}

// ─── 共用小件 ────────────────────────────────────────────────────────────────

const OWNER_STYLE: Record<MemoryOwner, string> = {
  mnemo: "bg-action/10 text-action-text",
  agent_native: "bg-subtle text-fg-2",
  human: "bg-success-soft text-success-text",
};

function Badge({ className, children }: { className?: string; children: ReactNode }) {
  return <span className={cn("inline-flex shrink-0 items-center rounded-[4px] px-1.5 text-[11px] leading-[18px]", className ?? "bg-subtle text-fg-2")}>{children}</span>;
}

function SourceBadge({ m }: { m: MemoryItem }) {
  const { t } = useTranslation();
  const from = importedFrom(m.writer);
  if (from)
    return (
      <HoverTip content={t("mem.import.badgeTip", { source: from })}>
        <span>
          <ImportBadge source={from} />
        </span>
      </HoverTip>
    );
  return (
    <HoverTip content={m.source ?? m.writer}>
      <span>
        <Badge className={OWNER_STYLE[m.owner]}>{t(`mem.owners.${m.owner}`)}</Badge>
      </span>
    </HoverTip>
  );
}

// ─── 详情 ────────────────────────────────────────────────────────────────────

export function MemoryDetail({
  id,
  opener,
  onClose,
  onOpen,
  onEdit,
  onSynthesize,
}: {
  id: string;
  opener: SessionOpener;
  onClose: () => void;
  onOpen: (id: string) => void;
  onEdit: (m: MemoryItem, supersede: boolean) => void;
  /** 08：用这条（和别的）合成观察；不传就不显示按钮（如 Wiki 侧栏） */
  onSynthesize?: (m: MemoryItem) => void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["memory", "get", id], queryFn: () => memoriesApi.get(id) });
  const [busy, setBusy] = useState(false);
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try {
      await fn();
      toast.success(ok);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
    }
  };
  if (q.isLoading) return <Loader2 className="mx-auto my-10 h-5 w-5 animate-spin text-fg-3" />;
  if (q.isError) return <div className="p-4"><Notice tone="danger" title={extractErrorMessage(q.error)} /></div>;
  if (!q.data) return <Loader2 className="mx-auto my-10 h-5 w-5 animate-spin text-fg-3" />;
  const { item: m, links, activation, observation, inObservations } = q.data;
  const native = m.owner === "agent_native";
  const archived = !!m.archivedAt;
  const isObs = m.layer === "observation";
  const meta: [string, ReactNode][] = [
    [t("mem.page.source"), <span key="s" className="flex items-center gap-1.5"><SourceBadge m={m} />{!importedFrom(m.writer) && m.source}</span>],
    [t("mem.page.kind"), t(`mem.kinds.${m.kind}`)],
    [t("eng.layer.label"), <HoverTip key="l" content={t("eng.layer.help")}><span className="cursor-help underline decoration-dotted underline-offset-2">{t(`eng.layer.${m.layer ?? "fact"}`)}</span></HoverTip>],
    [t("mem.page.occurredOn"), m.occurredOn],
    [t("mem.page.agent"), agentLabel(m.agent) || "—"],
    [t("mem.page.project"), m.projectDir ?? t("mem.page.global")],
    [t("mem.page.trust"), `${Math.round(m.trust * 100)}%${m.review === "pending" ? ` · ${t("mem.status.pending")}` : ""}`],
    ...(activation ? [[t("eng.act.label"), <ActivationValue key="a" a={activation} />] as [string, ReactNode]] : []),
    ...(m.validUntil ? [[t("eng.act.validUntil"), t("eng.act.validUntilValue", { date: m.validUntil })] as [string, ReactNode]] : []),
    [t("mem.page.updated"), new Date(m.updatedAt).toLocaleString()],
    ...(m.lastConfirmedAt ? [[t("mem.page.confirmed"), new Date(m.lastConfirmedAt).toLocaleString()] as [string, ReactNode]] : []),
    ...(m.nativePath ? [[t("mem.page.nativePath"), <span key="p" className="break-all font-mono">{m.nativePath}</span>] as [string, ReactNode]] : []),
  ];
  return (
    <div className="flex flex-col gap-4 p-4">
      <div className="flex items-start gap-2">
        <h2 className={cn("m-0 min-w-0 flex-1 text-section", m.status !== "active" && "line-through opacity-70")}>
          {m.title}
          {importedFrom(m.writer) && <ImportBadge source={importedFrom(m.writer)!} className="ms-2 align-middle" />}
        </h2>
        <Button variant="ghost" size="icon-compact" aria-label="close" onClick={onClose}>
          <X className="h-4 w-4" />
        </Button>
      </div>
      <p className="-mt-2 text-body text-fg-2">{m.description}</p>
      {archived && (
        <Notice tone="neutral" title={t("mem.page.archivedTitle")}>
          <div className="flex flex-col items-start gap-2">
            <span>{t("mem.page.archivedBody", { label: t(`mem.archiveReason.${m.archiveReason ?? "manual"}`, { date: new Date(m.archivedAt!).toLocaleDateString(), defaultValue: m.archiveReason ?? "" }) })}</span>
            <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(() => memoriesApi.unarchive(m.memoryId), t("mem.page.unarchivedDone"))}>
              <ArchiveRestore className="h-3.5 w-3.5" />
              {t("mem.page.unarchive")}
            </Button>
          </div>
        </Notice>
      )}
      {m.status !== "active" && <Notice tone="neutral" title={t(`mem.status.${m.status}`)} />}
      {m.stale && m.status === "active" && <Notice tone="warning" title={t("mem.page.stale")}>{m.stale}</Notice>}
      <VerifyInfo m={m} busy={busy} onSet={(v) => void act(() => brainApi.setVerify(m.memoryId, v), t("brain.verify.updated"))} onOpen={onOpen} />
      {native && <Notice tone="neutral" title={t("mem.page.nativeReadonly")} />}
      <div className="flex flex-wrap gap-1.5">
        {!native && m.status === "active" && (
          <Button size="compact" variant="neutral" disabled={busy} onClick={() => onEdit(m, false)}>
            <Pencil className="h-3.5 w-3.5" />
            {t("mem.page.edit")}
          </Button>
        )}
        {m.status === "active" && (
          <>
            <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(() => memoriesApi.annotate(m.memoryId, "accurate"), t("mem.page.annotated"))}>
              <ThumbsUp className="h-3.5 w-3.5" />
              {t("mem.page.confirm")}
            </Button>
            <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(() => memoriesApi.annotate(m.memoryId, "outdated"), t("mem.page.annotated"))}>
              {t("mem.page.markOutdated")}
            </Button>
            <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(() => memoriesApi.annotate(m.memoryId, "inaccurate"), t("mem.page.annotated"))}>
              <ThumbsDown className="h-3.5 w-3.5" />
              {t("mem.page.markWrong")}
            </Button>
            {!native && (
              <Button size="compact" variant="quiet" disabled={busy} onClick={() => onEdit(m, true)}>
                {t("mem.page.supersede")}
              </Button>
            )}
            {onSynthesize && !isObs && !archived && (
              <Button size="compact" variant="quiet" disabled={busy} onClick={() => onSynthesize(m)}>
                <Sparkles className="h-3.5 w-3.5" />
                {t("eng.synth.fromThis")}
              </Button>
            )}
          </>
        )}
        {!archived && !native && (
          <HoverTip content={t("mem.page.archiveHelp")}>
            <Button size="compact" variant="quiet" disabled={busy} onClick={() => void act(() => memoriesApi.archive(m.memoryId), t("mem.page.archivedDone"))}>
              <Archive className="h-3.5 w-3.5" />
              {t("mem.page.archive")}
            </Button>
          </HoverTip>
        )}
        {m.status !== "active" && !(native && m.status === "invalid") && (
          <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(() => memoriesApi.restore(m.memoryId), t("mem.page.restored"))}>
            <RotateCcw className="h-3.5 w-3.5" />
            {t("mem.page.restore")}
          </Button>
        )}
      </div>
      <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1.5 text-caption">
        {meta.map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="text-fg-3">{k}</dt>
            <dd className="min-w-0 text-fg-1">{v}</dd>
          </div>
        ))}
      </dl>
      {isObs && observation ? (
        <ObservationPanel o={observation} onOpen={onOpen} />
      ) : (
        m.body && (
          <div className="rounded-panel border border-border p-3">
            <SessionMarkdown content={m.body} projectDir={m.projectDir ?? undefined} />
          </div>
        )
      )}
      {!!inObservations?.length && (
        <Section title={t("eng.obs.inObservations")}>
          {inObservations.map((o) => (
            <LinkRow key={o.memoryId} m={o} onOpen={onOpen} />
          ))}
        </Section>
      )}
      {links.length > 0 && !isObs && (
        <Section title={t("mem.page.links")}>
          {links.map((l) => (
            <LinkRow key={l.memoryId} m={l} onOpen={onOpen} />
          ))}
        </Section>
      )}
      <Provenance id={m.memoryId} opener={opener} onOpen={onOpen} />
    </div>
  );
}

/** 溯源（同 MCP memory_explain）：结论、依据、可信度变化、取代链、记在哪、修改历史 */
function Provenance({ id, opener, onOpen }: { id: string; opener: SessionOpener; onOpen: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "mem.page.prov";
  const q = useQuery({ queryKey: ["memory", "explain", id], queryFn: () => memoriesApi.explain(id) });
  if (q.isLoading) return <Loader2 className="mx-auto h-4 w-4 animate-spin text-fg-3" />;
  if (q.isError) return <Notice tone="danger" title={extractErrorMessage(q.error)} />;
  if (!q.data) return null;
  const x = q.data;
  if (!x.found) return null;
  const c = x.confidence;
  const pct = (n: number) => `${Math.round(n * 100)}%`;
  const chain = [...(x.replaced ?? []).slice().reverse().map((b) => ({ ...b, at: "old" as const })), { id, at: "self" as const }, ...(x.replaced_by ?? []).map((b) => ({ ...b, at: "new" as const }))];
  const facts: [string, ReactNode][] = [
    [t(`${k}.writer`), x.writer],
    [t(`${k}.firstLearned`), x.first_learned],
    [t(`${k}.lastReinforced`), x.last_reinforced ?? t(`${k}.never`)],
    ...(c
      ? [[
          t(`${k}.confidence`),
          <span key="c">
            {c.now === c.started ? pct(c.now) : t(`${k}.confidenceChange`, { started: pct(c.started), now: pct(c.now) })}
            {c.confirmations + c.disputes > 0 && <span className="text-fg-3"> · {t(`${k}.annotations`, { ok: c.confirmations, bad: c.disputes })}</span>}
          </span>,
        ] as [string, ReactNode]]
      : []),
    [t(`${k}.verification`), x.verification?.status],
    ...(x.usage
      ? [[
          t(`${k}.usage`),
          <span key="u" className="flex flex-col">
            <span>
              {x.usage.recalled + x.usage.used + x.usage.adopted + (x.usage.corroborated ?? 0) === 0 ? t(`${k}.usageNever`) : t(`${k}.usageValue`, { recalled: x.usage.recalled, queries: x.usage.distinct_queries, used: x.usage.used, adopted: x.usage.adopted })}
              {!!x.usage.corroborated && ` · ${t("eng.act.corroborated", { count: x.usage.corroborated })}`}
            </span>
            {(x.usage.last_used || x.usage.last_recalled || x.usage.last_adopted) && (
              <span className="text-fg-3">{t(`${k}.usageLast`, { time: [x.usage.last_used, x.usage.last_recalled, x.usage.last_adopted].filter(Boolean).sort().pop() })}</span>
            )}
          </span>,
        ] as [string, ReactNode]]
      : []),
    ...((x.recorded_in ?? []).length ? [[t(`${k}.recordedIn`), <span key="r" className="flex flex-col break-all font-mono text-[11px]">{x.recorded_in!.map((r) => <span key={r}>{r}</span>)}</span>] as [string, ReactNode]] : []),
  ];
  return (
    <section aria-label={t(`${k}.title`)} className="flex flex-col gap-3 rounded-panel border border-border p-3">
      <div className="flex flex-col gap-0.5">
        <h3 className="m-0 text-caption font-semibold text-fg-2">{t(`${k}.title`)}</h3>
        <p className="m-0 text-body font-medium text-fg-1">{x.conclusion}</p>
        <p className="m-0 text-caption text-fg-3">{x.basis}</p>
      </div>
      <dl className="m-0 grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1 text-caption">
        {facts.map(([label, v]) => (
          <div key={label} className="contents">
            <dt className="text-fg-3">{label}</dt>
            <dd className="m-0 min-w-0 text-fg-1">{v}</dd>
          </div>
        ))}
      </dl>
      {(x.evidence ?? []).length > 0 && (
        <Section title={t(`${k}.evidence`, { count: x.evidence!.length })}>
          {x.evidence!.map((e, i) => {
            const key = e.session_id ? opener.sessionKeyOf(e.session_id) : undefined;
            return (
              <div key={i} className="flex items-start gap-2 text-caption">
                <FileText className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3" />
                <div className="min-w-0 flex-1">
                  {e.quote && <div className="text-fg-1">“{e.quote}”</div>}
                  <div className="flex flex-wrap gap-x-2 text-fg-3">
                    {e.time && <span className="tabular-nums">{e.time}</span>}
                    {e.session_title && <span className="min-w-0 truncate">{e.session_title}</span>}
                    {!e.quote && !e.session_title && <span className="font-mono">{e.segment_id || e.session_id}</span>}
                    {key && opener.hasSession(key) && (
                      <button type="button" className="text-action-text hover:underline" onClick={() => opener.onOpenSession(key, e.message_index ?? undefined)}>
                        {t("mem.page.openSession")}
                      </button>
                    )}
                  </div>
                </div>
              </div>
            );
          })}
        </Section>
      )}
      {chain.length > 1 && (
        <Section title={t(`${k}.chain`)}>
          <ol className="m-0 flex list-none flex-col gap-0.5 border-s border-border ps-3">
            {chain.map((b) =>
              b.at === "self" ? (
                <li key={b.id} className="text-caption font-medium text-fg-1">
                  {t(`${k}.thisOne`)}
                </li>
              ) : (
                <li key={b.id}>
                  <button type="button" onClick={() => onOpen(b.id)} className="flex w-full min-w-0 items-center gap-2 rounded-control px-1 py-0.5 text-start text-caption hover:bg-subtle">
                    <span className={cn("shrink-0 rounded-[4px] px-1 text-[10px]", b.at === "old" ? "bg-subtle text-fg-3" : "bg-action/10 text-action-text")}>{t(`${k}.${b.at === "old" ? "older" : "newer"}`)}</span>
                    <span className="tabular-nums text-fg-3">{b.date}</span>
                    <span className="min-w-0 truncate text-fg-1">{b.title}</span>
                    <span className="shrink-0 text-fg-3">{b.status}</span>
                  </button>
                </li>
              ),
            )}
          </ol>
        </Section>
      )}
      {(x.history ?? []).length > 0 && (
        <details className="group text-caption">
          <summary className="cursor-pointer list-none font-semibold text-fg-2 [&::-webkit-details-marker]:hidden">{t(`${k}.history`, { count: x.history!.length })}</summary>
          <ol className="m-0 mt-1.5 flex list-none flex-col gap-1 p-0">
            {x.history!.map((h, i) => (
              <li key={i} className="flex gap-2">
                <span className="shrink-0 tabular-nums text-fg-3">{h.time}</span>
                <span className="shrink-0 text-fg-1">{h.op}</span>
                <span className="min-w-0 text-fg-2">
                  {h.by}
                  {h.note ? <span className="text-fg-3"> · {h.note}</span> : null}
                </span>
              </li>
            ))}
          </ol>
        </details>
      )}
    </section>
  );
}

/** 离线 Dreaming 的代码实证结论：与事实不符（红）/ 已核验（绿）；人工可以改判或撤销 */
function VerifyInfo({ m, busy, onSet, onOpen }: { m: MemoryItem; busy: boolean; onSet: (v: "unverified" | "verified" | "fact_mismatch") => void; onOpen: (id: string) => void }) {
  const { t } = useTranslation();
  const status = m.verifyStatus ?? "unverified";
  const all = (m.verifyEvidence ?? []) as { ref?: string; replacement?: string; kind?: string; path?: string; line?: number; commit?: string; excerpt?: string; note?: string }[];
  const evidence = all.filter((e) => !e.replacement);
  const replacement = all.find((e) => e.replacement)?.replacement;
  const meta = [m.verifiedAt ? t("brain.verify.at", { time: new Date(m.verifiedAt).toLocaleString() }) : "", m.verifiedByDreamId ?? ""].filter(Boolean).join(" · ");
  const body = (
    <div className="flex flex-col gap-1.5">
      {m.verifyNote && <div className="whitespace-pre-wrap text-caption text-fg-1">{m.verifyNote}</div>}
      {evidence.length > 0 && (
        <ul className="m-0 flex list-none flex-col gap-1 p-0">
          {evidence.slice(0, 8).map((e, i) => (
            <li key={i} className="rounded-control bg-surface/70 px-2 py-1 font-mono text-[11px] text-fg-2">
              {[e.ref, e.kind, e.path && `${e.path}${e.line ? `:${e.line}` : ""}`, e.commit].filter(Boolean).join(" · ")}
              {(e.excerpt || e.note) && <div className="whitespace-pre-wrap font-sans text-fg-3">{e.excerpt || e.note}</div>}
            </li>
          ))}
        </ul>
      )}
      {replacement && (
        <button type="button" className="self-start text-caption text-action-text hover:underline" onClick={() => onOpen(replacement)}>
          {t("brain.verify.replacement", { id: replacement })}
        </button>
      )}
      {meta && <div className="text-caption text-fg-3">{meta}</div>}
      <div className="flex flex-wrap gap-1.5">
        {status !== "verified" && (
          <Button size="compact" variant="neutral" disabled={busy} onClick={() => onSet("verified")}>
            {t("brain.verify.markVerified")}
          </Button>
        )}
        {status !== "fact_mismatch" && (
          <Button size="compact" variant="neutral" disabled={busy} onClick={() => onSet("fact_mismatch")}>
            {t("brain.verify.markMismatch")}
          </Button>
        )}
        {status !== "unverified" && (
          <Button size="compact" variant="quiet" disabled={busy} onClick={() => onSet("unverified")}>
            {t("brain.verify.clear")}
          </Button>
        )}
      </div>
    </div>
  );
  if (status === "fact_mismatch")
    return (
      <Notice tone="danger" title={<span className="flex items-center gap-1.5"><MismatchBadge />{t("brain.verify.mismatchTitle")}</span>}>
        {body}
      </Notice>
    );
  if (status === "verified")
    return (
      <Notice tone="neutral" title={<span className="flex items-center gap-1.5"><Pill tone="success">{t("brain.verify.verified")}</Pill>{t("brain.verify.verifiedTitle")}</span>}>
        {body}
      </Notice>
    );
  // V0 规则核验 / V2 标的疑似过期：和上面的过期提示一致，不能落到「还没有离线核验」
  if (status === "stale")
    return (
      <Notice tone="warning" title={<span className="flex items-center gap-1.5"><Pill tone="warning">{t("brain.verify.stale")}</Pill>{t("brain.verify.staleTitle")}</span>}>
        {body}
        <div className="mt-1.5 text-caption text-fg-3">{t("brain.verify.staleHint")}</div>
      </Notice>
    );
  return (
    <details className="rounded-panel border border-border px-3 py-2 text-caption text-fg-2">
      <summary className="cursor-pointer select-none">{t("brain.verify.unverifiedTitle")}</summary>
      <div className="mt-2">{body}</div>
    </details>
  );
}

/** 08：活跃度（遗忘曲线的激活值和分档） */
function ActivationValue({ a }: { a: Activation }) {
  const { t } = useTranslation();
  return (
    <HoverTip content={<span className="block max-w-[300px]">{t("eng.act.tip")}</span>}>
      <span className={cn("cursor-help underline decoration-dotted underline-offset-2", a.tier === "cold" ? "text-warning-text" : a.tier === "cooling" ? "text-fg-2" : "text-fg-1")}>
        {t("eng.act.value", { tier: a.tierLabel, a: a.a.toFixed(2) })}
      </span>
    </HoverTip>
  );
}

/** 08：观察详情——当前结论、演变、依据（每条带摘录和来源）、证据数、新鲜度、改写记录 */
function ObservationPanel({ o, onOpen }: { o: ObservationDetail; onOpen: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "eng.obs";
  return (
    <section aria-label={t(`${k}.title`)} className="flex flex-col gap-3 rounded-panel border border-border bg-action-soft p-3">
      <div className="flex flex-col gap-1">
        <div className="flex items-center gap-1.5 text-caption font-semibold text-action-text">
          <Layers className="h-3.5 w-3.5" />
          {t(`${k}.conclusion`)}
          <span className="font-normal text-fg-3">· {t(`${k}.proofs`, { count: o.proofs })}</span>
          {o.refreshedAt && <span className="font-normal text-fg-3">· {t(`${k}.refreshed`, { time: new Date(o.refreshedAt).toLocaleString() })}</span>}
        </div>
        <p className="m-0 text-body font-medium text-fg-1">{o.conclusion}</p>
      </div>
      {o.pending > 0 && (
        <Notice tone="warning" title={t(`${k}.pending`, { count: o.pending })}>
          {t(`${k}.pendingHint`)}
        </Notice>
      )}
      {o.evolution && (
        <Section title={t(`${k}.evolution`)}>
          <div className="text-caption">
            <SessionMarkdown content={o.evolution} />
          </div>
        </Section>
      )}
      <Section title={t(`${k}.evidence`, { count: o.evidence.length })}>
        {o.evidence.length === 0 && <span className="text-caption text-fg-3">{t(`${k}.noEvidence`)}</span>}
        <ul className="m-0 flex list-none flex-col gap-1 p-0">
          {o.evidence.map((e) => (
            <li key={e.id}>
              <button type="button" onClick={() => onOpen(e.id)} className="flex w-full min-w-0 flex-col gap-0.5 rounded-control px-1.5 py-1 text-start text-caption hover:bg-subtle">
                <span className="flex min-w-0 items-center gap-1.5">
                  <Pill tone={e.stance === "support" ? "success" : e.stance === "weaken" ? "warning" : "neutral"}>{t(`${k}.stance.${e.stance}`)}</Pill>
                  {e.echo && (
                    <HoverTip content={t(`${k}.echoTip`)}>
                      <span>
                        <Pill>{t(`${k}.echo`)}</Pill>
                      </span>
                    </HoverTip>
                  )}
                  {e.occurredOn && <span className="shrink-0 tabular-nums text-fg-3">{e.occurredOn}</span>}
                  <span className={cn("min-w-0 flex-1 truncate text-fg-1", e.status && e.status !== "active" && "line-through opacity-70")}>{e.title ?? e.id}</span>
                  {e.status === "archived" && <span className="shrink-0 text-fg-3">{t(`${k}.archived`)}</span>}
                </span>
                {e.quote && <span className="ps-1 text-fg-2">“{e.quote}”</span>}
                {e.source && <span className="ps-1 text-fg-3">{e.source}</span>}
              </button>
            </li>
          ))}
        </ul>
      </Section>
      {o.rewrites.length > 0 && (
        <details className="text-caption">
          <summary className="cursor-pointer list-none font-semibold text-fg-2 [&::-webkit-details-marker]:hidden">{t(`${k}.rewrites`, { count: o.rewrites.length })}</summary>
          <ol className="m-0 mt-1.5 flex list-none flex-col gap-1.5 p-0">
            {o.rewrites.map((r, i) => (
              <li key={i} className="flex flex-col gap-0.5 border-s border-border ps-2">
                <span className="text-fg-3">
                  <span className="tabular-nums">{new Date(r.at).toLocaleString()}</span> · {r.actor}
                  {r.note ? ` · ${r.note}` : ""}
                </span>
                {r.conclusion && <span className="text-fg-1">{r.conclusion}</span>}
              </li>
            ))}
          </ol>
        </details>
      )}
    </section>
  );
}

/** 08：人工合成观察——选 ≥ 2 条同一空间的事实 / 经历，写下结论 */
function SynthesizeDialog({ initial, onClose, onSaved }: { initial: MemoryItem[]; onClose: () => void; onSaved: (m: MemoryItem) => void }) {
  const { t } = useTranslation();
  const k = "eng.synth";
  const queryClient = useQueryClient();
  const [picked, setPicked] = useState<MemoryItem[]>(initial);
  const [q, setQ] = useState("");
  const [query, setQuery] = useState("");
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const id = window.setTimeout(() => setQuery(q.trim()), 250);
    return () => window.clearTimeout(id);
  }, [q]);
  const space = picked[0]?.spaceId ?? undefined;
  const list = useQuery({
    queryKey: ["memory", "list", "synth", query, space ?? ""],
    queryFn: () => memoriesApi.list({ query: query || undefined, layers: ["fact", "experience"], status: "active", archived: "exclude", space, limit: 40 }),
  });
  const pickedIds = new Set(picked.map((m) => m.memoryId));
  const toggle = (m: MemoryItem) => setPicked((xs) => (pickedIds.has(m.memoryId) ? xs.filter((x) => x.memoryId !== m.memoryId) : [...xs, m]));
  const submit = async () => {
    setBusy(true);
    try {
      const o = await memoriesApi.synthesizeObservation([...pickedIds], title.trim(), text.trim());
      toast.success(t(`${k}.created`));
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      onSaved(o);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const candidates = (list.data?.items ?? []).filter((m) => m.layer !== "observation");
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent className="max-w-[680px]">
        <DialogHeader>
          <DialogTitle>{t(`${k}.title`)}</DialogTitle>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-6 py-1">
          <p className="m-0 text-caption text-fg-2">{t(`${k}.hint`)}</p>
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <span className="text-caption font-medium text-fg-2">{t(`${k}.picked`, { count: picked.length })}</span>
              {picked.length < 2 && <span className="text-caption text-warning-text">{t(`${k}.needTwo`)}</span>}
            </div>
            {picked.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {picked.map((m) => (
                  <span key={m.memoryId} className="inline-flex max-w-full items-center gap-1 rounded-full border border-border bg-subtle ps-2.5 text-caption leading-[22px]">
                    <span className="min-w-0 truncate">{m.title}</span>
                    <button type="button" aria-label={t(`${k}.remove`)} className="flex h-[22px] w-[22px] items-center justify-center rounded-full text-fg-3 hover:text-fg-1" onClick={() => toggle(m)}>
                      <X className="h-3 w-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>
          <Input value={q} placeholder={t(`${k}.search`)} aria-label={t(`${k}.search`)} onChange={(e) => setQ(e.target.value)} />
          <div className="max-h-[220px] min-h-[80px] overflow-y-auto rounded-panel border border-border">
            {list.isLoading ? (
              <Loader2 className="mx-auto my-6 h-4 w-4 animate-spin text-fg-3" />
            ) : candidates.length === 0 ? (
              <div className="px-3 py-4 text-caption text-fg-3">{t(`${k}.none`)}</div>
            ) : (
              candidates.map((m) => {
                const on = pickedIds.has(m.memoryId);
                return (
                  <button key={m.memoryId} type="button" aria-pressed={on} onClick={() => toggle(m)} className={cn("flex w-full min-w-0 items-center gap-2 border-b border-border px-3 py-1.5 text-start text-caption last:border-b-0 hover:bg-subtle", on && "bg-selected hover:bg-selected")}>
                    <span className={cn("flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] border", on ? "border-action bg-action text-action-fg" : "border-border-strong")}>{on && <Check className="h-3 w-3" />}</span>
                    <span className="shrink-0 tabular-nums text-fg-3">{m.occurredOn}</span>
                    <span className="min-w-0 flex-1 truncate text-fg-1">{m.title}</span>
                    <span className="shrink-0 text-fg-3">{t(`eng.layer.${m.layer ?? "fact"}`)}</span>
                  </button>
                );
              })
            )}
          </div>
          <Field label={t(`${k}.fieldTitle`)}>
            <Input value={title} placeholder={t(`${k}.titlePlaceholder`)} onChange={(e) => setTitle(e.target.value)} />
          </Field>
          <Field label={t(`${k}.fieldText`)}>
            <textarea className={cn(fieldClass, "min-h-[110px] py-2 text-body")} value={text} placeholder={t(`${k}.textPlaceholder`)} onChange={(e) => setText(e.target.value)} />
          </Field>
        </div>
        <DialogFooter>
          <Button variant="neutral" size="compact" onClick={onClose} disabled={busy}>
            {t("mem.models.cancel")}
          </Button>
          <Button variant="solid" size="compact" disabled={busy || picked.length < 2 || !title.trim() || !text.trim()} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.create`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="m-0 text-caption font-semibold text-fg-2">{title}</h3>
      {children}
    </section>
  );
}

function LinkRow({ m, onOpen }: { m: MemoryItem; onOpen: (id: string) => void }) {
  return (
    <button type="button" onClick={() => onOpen(m.memoryId)} className="flex min-w-0 items-center gap-2 rounded-control px-1 py-0.5 text-start text-caption hover:bg-subtle">
      <span className="tabular-nums text-fg-3">{m.occurredOn}</span>
      <span className="min-w-0 truncate text-fg-1">{m.title}</span>
    </button>
  );
}

// ─── 新建 / 编辑 / 取代 ──────────────────────────────────────────────────────

type EditorState = { mode: "create" } | { mode: "edit" | "supersede"; item: MemoryItem };

function MemoryEditor({ state, onClose, onSaved }: { state: EditorState; onClose: () => void; onSaved: (m: MemoryItem) => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const base = state.mode === "create" ? null : state.item;
  const [d, setD] = useState<MemoryDraft>(() => ({
    kind: base?.kind ?? "project",
    title: state.mode === "edit" ? (base?.title ?? "") : "",
    description: state.mode === "edit" ? (base?.description ?? "") : "",
    body: state.mode === "edit" ? (base?.body ?? "") : "",
    occurredOn: state.mode === "edit" ? (base?.occurredOn ?? todayStr()) : todayStr(),
    projectDir: base?.projectDir ?? "",
    agent: base?.agent ?? null,
  }));
  const [busy, setBusy] = useState(false);
  /** 后端检测到密钥时的类型（等用户确认） */
  const [secret, setSecret] = useState<string | null>(null);
  const set = (patch: Partial<MemoryDraft>) => setD((x) => ({ ...x, ...patch }));
  const title = state.mode === "create" ? t("mem.page.createTitle") : state.mode === "edit" ? t("mem.page.editTitle") : t("mem.page.supersedeTitle", { title: base?.title });
  const submit = async (allowSecrets = false) => {
    setBusy(true);
    try {
      const draft = { ...d, projectDir: d.projectDir?.trim() || null };
      const m =
        state.mode === "edit"
          ? await memoriesApi.update(state.item.memoryId, draft, undefined, allowSecrets)
          : await memoriesApi.create(draft, state.mode === "supersede" ? state.item.memoryId : undefined, allowSecrets);
      toast.success(state.mode === "edit" ? t("mem.page.saved") : t("mem.page.created"));
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      onSaved(m);
    } catch (e) {
      const msg = extractErrorMessage(e);
      if (msg.startsWith("SECRET_CONFIRM:")) setSecret(msg.slice("SECRET_CONFIRM:".length));
      else toast.error(msg);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent className="max-w-[620px]">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-6 py-1">
          <div className="grid grid-cols-2 gap-3">
            <Field label={t("mem.page.kind")}>
              <Select value={d.kind} onValueChange={(v) => set({ kind: v as MemoryKind })}>
                <SelectTrigger aria-label={t("mem.page.kind")}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {MEMORY_KINDS.map((k) => (
                    <SelectItem key={k} value={k}>
                      {t(`mem.kinds.${k}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field label={t("mem.page.occurredOn")}>
              <Input type="date" value={d.occurredOn} onChange={(e) => set({ occurredOn: e.target.value })} />
            </Field>
          </div>
          <Field label={t("mem.page.fieldTitle")}>
            <Input value={d.title} placeholder={t("mem.page.titlePlaceholder")} onChange={(e) => set({ title: e.target.value })} autoFocus />
          </Field>
          <Field label={t("mem.page.description")}>
            <Input value={d.description} placeholder={t("mem.page.descriptionPlaceholder")} onChange={(e) => set({ description: e.target.value })} />
          </Field>
          <Field label={t("mem.page.body")}>
            <textarea className={cn(fieldClass, "min-h-[160px] py-2 font-mono text-caption")} value={d.body} placeholder={t("mem.page.bodyPlaceholder")} onChange={(e) => set({ body: e.target.value })} />
          </Field>
          <Field label={t("mem.page.projectDir")}>
            <Input value={d.projectDir ?? ""} placeholder={t("mem.page.projectDirPlaceholder")} onChange={(e) => set({ projectDir: e.target.value })} />
          </Field>
        </div>
        <DialogFooter>
          <Button variant="neutral" size="compact" onClick={onClose} disabled={busy}>
            {t("mem.models.cancel")}
          </Button>
          <Button variant="solid" size="compact" disabled={busy || !d.title.trim() || !d.description.trim()} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t("mem.models.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
      <ConfirmDialog
        isOpen={secret !== null}
        title={t("mem.page.secretTitle")}
        message={t("mem.page.secretBody", { kinds: secret ?? "" })}
        confirmText={t("mem.page.secretOk")}
        zIndex="top"
        onConfirm={() => {
          setSecret(null);
          void submit(true);
        }}
        onCancel={() => setSecret(null)}
      />
    </Dialog>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1.5">
      <span className="text-caption font-medium text-fg-2">{label}</span>
      {children}
    </label>
  );
}
