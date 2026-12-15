// 身份与规则，放在「设置 → 身份」（头像面板点卡片打开的文档区也用这里的 CardEditor）：身份卡片概览（点卡片进编辑）、
// 空间规则编辑器、跨 Agent 受控投喂矩阵（默认全关，逐个开启；预览编译结果与 Diff；关闭时干净剥离受控块）。
// Dreaming 对契约文件的修改只以 Diff 提议出现，在「待确认提议」里人工批准后才落盘。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowLeft, CheckCircle2, Code2, Copy, Eye, FolderOpen, Loader2, MoreHorizontal, RefreshCw, Save, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { RichMarkdownContent, RichToolbar, richEditable, sceneFromRich, sceneToRich, useRichMarkdown } from "@/components/brain/RichMarkdown";
import { DiffView, Empty, Loading, MarkdownEditor, Pill, fmtTime } from "@/components/brain/common";
import { IdentityCardList, IdentityHero, PROPOSAL_KIND, useIdentityCards, type CardKey } from "@/components/profile/IdentityCards";
import { PROFILE_KINDS, ProposalList } from "@/components/dream/Proposals";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import type { AppId } from "@/lib/api";
import { brainApi, type DreamProposal, type ProfileCard, type ProfileTarget, type SyncMode } from "@/lib/api/brain";
import { sessionsApi } from "@/lib/api/sessions";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export type ProfileTab = "cards" | "space" | "sync" | "proposals";

let consumedFocus = 0;

/** 设置 → 身份。cards：身份卡片概览，点卡片进阅读 / 编辑；space：空间规则；sync：跨 Agent 同步；proposals：待确认提议 */
export function ProfileSettings({ tab, focusCard }: { tab: ProfileTab; focusCard?: { key: CardKey; edit?: boolean; nonce: number } }) {
  const { t } = useTranslation();
  const k = "brain.profile";
  const { cards, byKey, pendingOf, identity } = useIdentityCards();
  const [open, setOpen] = useState<{ key: CardKey; edit?: boolean } | null>(null);
  // 每次跳转请求只打开一次（切走分页再回来时回到概览）
  useEffect(() => {
    if (!focusCard || focusCard.nonce <= consumedFocus) return;
    consumedFocus = focusCard.nonce;
    setOpen({ key: focusCard.key, edit: focusCard.edit });
  }, [focusCard?.nonce]); // eslint-disable-line react-hooks/exhaustive-deps
  if (cards.isLoading) return <Loading />;
  if (cards.isError) return <Notice tone="danger" title={extractErrorMessage(cards.error)} />;
  if (!cards.data) return null;
  if (tab === "proposals") return <ProposalList kinds={PROFILE_KINDS} emptyHint={t(`${k}.proposalsHint`)} />;
  if (tab === "space") return <SpaceRules spaces={cards.data.spaces} />;
  if (tab === "sync") return <SyncMatrix />;
  if (open) {
    const pending = pendingOf(open.key);
    return (
      <div className="flex flex-col gap-3">
        <div>
          <Button size="compact" variant="ghost" onClick={() => setOpen(null)}>
            <ArrowLeft className="h-3.5 w-3.5" />
            {t(`${k}.identityCard.back`)}
          </Button>
        </div>
        {pending > 0 && <Notice tone="warning" title={t(`${k}.identityCard.pendingNotice`, { count: pending })} />}
        <CardEditor
          key={open.key}
          card={byKey.get(open.key)}
          title={t(`${k}.identityCard.cards.${open.key}`)}
          about={t(`${k}.about.${open.key}`)}
        />
        {pending > 0 && <ProposalList kinds={[PROPOSAL_KIND[open.key]]} emptyHint="" />}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-5">
      <section className="rounded-panel border border-border bg-surface p-4">
        <IdentityHero identity={identity} identityCard={byKey.get("identity")} onOpen={() => setOpen({ key: "identity" })} />
      </section>
      <IdentityCardList byKey={byKey} pendingOf={pendingOf} onOpen={(key) => setOpen({ key })} />
      <p className="m-0 text-caption text-fg-3">{t(`${k}.identityCard.footnote`)}</p>
    </div>
  );
}

/**
 * 身份文件的编辑：直接编辑排版后的内容（顶部常用样式），「…」里可切到源代码、复制、在 Finder 中显示。
 * page：设置页里的一节；doc：头像面板点档案后右侧的文档区（下方带待确认提议）。
 * 场景块注释在排版编辑里显示成 ⟪仅 coding⟫ / ⟪结束⟫ 标记行，保存时换回注释；有表格等富文本编辑会丢掉的内容时只能改源代码。
 */
export function CardEditor({
  card,
  about,
  title,
  variant = "page",
  onClose,
  proposalKind,
}: {
  card?: ProfileCard;
  about: string;
  title?: string;
  variant?: "page" | "doc";
  onClose?: () => void;
  /** doc 变体：正文下面列这份文件的待确认提议 */
  proposalKind?: DreamProposal["kind"];
}) {
  const { t } = useTranslation();
  const k = "brain.profile";
  const queryClient = useQueryClient();
  const content = card?.content ?? "";
  const richOk = richEditable(sceneToRich(content));
  const hasScenes = /<!--\s*mnemo:only/.test(content);
  const [source, setSource] = useState(!richOk);
  const [draft, setDraft] = useState(content);
  // 富文本模式下，初始内容转换后的样子才是「没改过」的基准
  const [base, setBase] = useState(content);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    setDraft(content);
    setBase(content);
    setSource(!richEditable(sceneToRich(content)));
  }, [card?.hash]); // eslint-disable-line react-hooks/exhaustive-deps
  const editor = useRichMarkdown({
    content: sceneToRich(draft),
    placeholder: t("brain.rich.placeholder"),
    resetKey: `${card?.hash ?? ""}:${source}`,
    enabled: !source,
    onChange: (md) => setDraft(sceneFromRich(md)),
    onReady: (rich) => {
      const md = sceneFromRich(rich);
      setBase((b) => (b === content ? md : b));
      setDraft((d) => (d === content ? md : d));
    },
  });
  const fileName = card?.rel.split("/").pop() ?? "";
  const dirty = !!card && draft !== base && draft !== content;
  const save = async () => {
    if (!card) return;
    setSaving(true);
    try {
      const body = draft.endsWith("\n") ? draft : `${draft}\n`;
      const r = await brainApi.saveProfileCard(card.key, body, card.hash);
      toast.success(r.resynced ? t(`${k}.savedSynced`, { count: r.resynced }) : t(`${k}.saved`));
      void queryClient.invalidateQueries({ queryKey: ["brain", "profile"] });
      void queryClient.invalidateQueries({ queryKey: ["brain", "proposals"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(draft);
      toast.success(t(`${k}.copied`));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const actions = card && (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.more`)}>
            <MoreHorizontal className="h-4 w-4" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-48">
          <DropdownMenuItem disabled={!source && !richOk} onSelect={() => richOk && setSource((v) => !v)}>
            <Code2 className="me-2 h-3.5 w-3.5" />
            {source ? t(`${k}.viewRich`) : t(`${k}.viewSource`)}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={() => void copy()}>
            <Copy className="me-2 h-3.5 w-3.5" />
            {t(`${k}.copy`)}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => void sessionsApi.revealPath(card.path)}>
            <FolderOpen className="me-2 h-3.5 w-3.5" />
            {t(`${k}.reveal`)}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Button size="compact" variant="solid" disabled={!dirty || saving} onClick={() => void save()}>
        {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
        {t(`${k}.save`)}
      </Button>
    </>
  );
  const toolbar = card && !source && <RichToolbar editor={editor} />;
  const body = !card ? (
    <Empty title={t(`${k}.missing`)} />
  ) : source ? (
    <div className="flex flex-col gap-2">
      {!richOk && <p className="m-0 text-caption text-fg-3">{t(`${k}.sourceOnly`)}</p>}
      <MarkdownEditor ariaLabel={t(`${k}.viewSource`)} value={draft} onChange={setDraft} rows={26} className={variant === "doc" ? "min-h-[520px]" : "min-h-[460px]"} />
    </div>
  ) : (
    <div className="flex flex-col gap-2">
      {hasScenes && <p className="m-0 text-caption text-fg-3">{t(`${k}.sceneHint`)}</p>}
      <RichMarkdownContent editor={editor} ariaLabel={title ?? fileName} />
    </div>
  );
  const aboutNote = (
    <aside className="border-s-2 border-border-strong ps-3 text-caption italic leading-relaxed text-fg-2">
      <span className="font-semibold not-italic text-fg-1">{t(`${k}.aboutTitle`)}</span> {about}
    </aside>
  );
  if (variant === "doc") {
    return (
      <section className="flex h-full min-h-0 flex-col" aria-label={title ?? fileName}>
        <header className="flex h-12 shrink-0 items-center gap-2 border-b border-border px-4">
          <h2 className="m-0 min-w-0 flex-1 truncate text-body font-semibold">
            {fileName || title}
            {title && <span className="ms-2 text-caption font-normal text-fg-3">{title}</span>}
          </h2>
          {toolbar}
          <div className="flex flex-1 items-center justify-end gap-1.5">
            {actions}
            {onClose && (
              <HoverTip content={t("brain.profile.panel.closeDoc")}>
                <Button size="icon-compact" variant="ghost" aria-label={t("brain.profile.panel.closeDoc")} onClick={onClose}>
                  <X className="h-4 w-4" />
                </Button>
              </HoverTip>
            )}
          </div>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto flex w-full max-w-[760px] flex-col gap-6 px-8 py-8">
            {aboutNote}
            {body}
            {proposalKind && <DocProposals kind={proposalKind} />}
          </div>
        </div>
      </section>
    );
  }
  return (
    <section className="flex flex-col gap-4 rounded-panel border border-border bg-surface">
      <div className="flex flex-wrap items-center gap-2 border-b border-border px-4 py-2.5">
        <h2 className="m-0 min-w-0 flex-1 truncate text-body font-semibold">
          {fileName || title}
          {title && <span className="ms-2 text-caption font-normal text-fg-3">{title}</span>}
        </h2>
        {toolbar}
        <div className="flex flex-1 items-center justify-end gap-1.5">{actions}</div>
      </div>
      <div className="flex flex-col gap-5 px-6 pb-6 pt-2">
        {aboutNote}
        {body}
      </div>
    </section>
  );
}

/** 文档区底部：这份文件的待确认提议（没有就不显示） */
function DocProposals({ kind }: { kind: DreamProposal["kind"] }) {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: ["brain", "proposals", "pending", ""], queryFn: () => brainApi.dreamProposals("pending"), staleTime: 10_000 });
  const n = (q.data ?? []).filter((p) => p.kind === kind).length;
  if (!n) return null;
  return (
    <section className="flex flex-col gap-2 border-t border-border pt-4">
      <h3 className="m-0 text-body font-semibold">{t("brain.profile.identityCard.pendingNotice", { count: n })}</h3>
      <ProposalList kinds={[kind]} emptyHint="" />
    </section>
  );
}

function SpaceRules({ spaces }: { spaces: ProfileCard[] }) {
  const { t } = useTranslation();
  const k = "brain.profile";
  const [sel, setSel] = useState(() => spaces[0]?.key ?? "");
  const card = spaces.find((s) => s.key === sel);
  if (!spaces.length) return <Empty title={t(`${k}.noSpaces`)} hint={t(`${k}.noSpacesHint`)} />;
  return (
    <div className="flex flex-col gap-3">
      <label className="flex items-center gap-2">
        <span className="text-caption font-medium text-fg-2">{t(`${k}.pickSpace`)}</span>
        <Select value={sel} onValueChange={setSel}>
          <SelectTrigger className="w-[280px]" aria-label={t(`${k}.pickSpace`)}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {spaces.map((s) => (
              <SelectItem key={s.key} value={s.key}>
                {s.space?.name ?? s.key}
                {s.exists ? "" : ` · ${t(`${k}.notCreated`)}`}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </label>
      {card && <CardEditor key={card.key} card={card} title={`${card.space?.name ?? ""} · ${card.rel}`} about={t(`${k}.about.space`, { dirs: card.space?.projectDirs.join("、") || "—" })} />}
    </div>
  );
}

// ─── 同步矩阵 ────────────────────────────────────────────────────────────────

function SyncMatrix() {
  const { t } = useTranslation();
  const k = "brain.profile";
  const q = useQuery({ queryKey: ["brain", "profile", "targets"], queryFn: brainApi.profileTargets });
  const [preview, setPreview] = useState<{ agent: string; mode: SyncMode; name: string } | null>(null);
  const groups = useMemo(() => {
    const list = q.data ?? [];
    return (["coding", "chat"] as const).map((c) => ({ c, items: list.filter((x) => x.def.category === c) }));
  }, [q.data]);
  return (
    <div className="flex flex-col gap-3 p-4">
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <h2 className="m-0 text-body font-semibold">{t(`${k}.syncTitle`)}</h2>
          <p className="m-0 mt-0.5 text-caption text-fg-3">{t(`${k}.syncDesc`)}</p>
        </div>
        <HoverTip content={t(`${k}.refresh`)}>
          <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.refresh`)} onClick={() => void q.refetch()}>
            <RefreshCw className={cn("h-4 w-4", q.isFetching && "animate-spin")} />
          </Button>
        </HoverTip>
      </div>
      <InjectProfileRow />
      {q.isLoading && <Loading />}
      {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
      {groups.map((g) =>
        g.items.length ? (
          <section key={g.c} className="flex flex-col gap-2">
            <h3 className="m-0 text-caption font-semibold text-fg-3">{t(`${k}.category.${g.c}`)}</h3>
            {g.items.map((x) => (
              <TargetRow key={x.def.agent} x={x} onPreview={(mode) => setPreview({ agent: x.def.agent, mode, name: x.def.name })} />
            ))}
          </section>
        ) : null,
      )}
      {preview && <PreviewDialog {...preview} onClose={() => setPreview(null)} />}
    </div>
  );
}

/** 新会话首轮注入四张卡片（全局，默认开）：没用文件方式同步的 Agent 都在首轮带上精简版；下面开了文件同步的不重复 */
function InjectProfileRow() {
  const { t } = useTranslation();
  const k = "brain.profile.injectProfile";
  const { memory, update } = useMemorySettings();
  const on = memory?.injectProfile ?? true;
  return (
    <div className="flex items-start gap-3 rounded-[10px] border border-border bg-surface px-3.5 py-3">
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium text-fg-1">{t(`${k}.title`)}</div>
        <p className="m-0 mt-0.5 text-caption text-fg-3">{t(`${k}.desc`)}</p>
      </div>
      <Switch aria-label={t(`${k}.title`)} checked={on} disabled={!memory} onCheckedChange={(v) => void update({ injectProfile: v }).catch((e) => toast.error(extractErrorMessage(e)))} />
    </div>
  );
}

function TargetRow({ x, onPreview }: { x: ProfileTarget; onPreview: (mode: SyncMode) => void }) {
  const { t } = useTranslation();
  const k = "brain.profile";
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const st = x.state;
  const known = x.def.agent in APP_DISPLAY_NAME;
  const configure = async (patch: Parameters<typeof brainApi.configureProfileTarget>[1]) => {
    setBusy(true);
    try {
      await brainApi.configureProfileTarget(x.def.agent, patch);
      toast.success(patch.enabled === false ? t(`${k}.disabled`, { name: x.def.name }) : t(`${k}.synced`, { name: x.def.name }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      void queryClient.invalidateQueries({ queryKey: ["brain", "profile", "targets"] });
    }
  };
  const status = !st.enabled ? null : st.lastError ? (
    <span className="flex items-center gap-1 text-danger-text"><AlertTriangle className="h-3 w-3" />{st.lastError}</span>
  ) : x.drift ? (
    <span className="flex items-center gap-1 text-warning-text"><AlertTriangle className="h-3 w-3" />{t(`${k}.drift`)}</span>
  ) : x.upToDate ? (
    <span className="flex items-center gap-1 text-success-text"><CheckCircle2 className="h-3 w-3" />{t(`${k}.upToDate`, { time: fmtTime(st.lastSyncedAt) })}</span>
  ) : (
    <span className="text-warning-text">{t(`${k}.outdated`)}</span>
  );
  return (
    <div className={cn("flex flex-col gap-2 rounded-panel border bg-surface p-3", st.enabled ? "border-border-strong" : "border-border")}>
      <div className="flex items-center gap-2">
        {known ? <AppGlyph app={x.def.agent as AppId} size={16} badgeClassName="bg-surface" /> : <span className="flex h-[18px] w-[18px] items-center justify-center rounded-[4px] bg-subtle text-[10px] font-semibold text-fg-2">{x.def.name.slice(0, 1)}</span>}
        <span className="min-w-0 flex-1 truncate text-body font-medium">{x.def.name}</span>
        {busy && <Loader2 className="h-3.5 w-3.5 animate-spin text-fg-3" />}
        <Switch
          aria-label={t(`${k}.enableAria`, { name: x.def.name })}
          checked={st.enabled}
          disabled={busy}
          onCheckedChange={(v) => (v ? setConfirm(true) : void configure({ enabled: false }))}
        />
      </div>
      <div className="flex items-center gap-2">
        <Select value={st.mode} onValueChange={(m) => void configure({ mode: m as SyncMode })} disabled={busy || x.def.modes.length < 2}>
          <SelectTrigger className="h-7 flex-1 text-caption" aria-label={t(`${k}.modeAria`)}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {x.def.modes.map((m) => (
              <SelectItem key={m} value={m}>
                {t(`${k}.modes.${m}`)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <HoverTip content={t(`${k}.preview`)}>
          <Button size="icon-compact" variant="neutral" aria-label={t(`${k}.preview`)} onClick={() => onPreview(st.mode)}>
            <Eye className="h-3.5 w-3.5" />
          </Button>
        </HoverTip>
      </div>
      {st.mode !== "hook_only" && <div className="truncate font-mono text-[11px] text-fg-3" title={x.path}>{x.path}{x.exists ? "" : ` · ${t(`${k}.willCreate`)}`}</div>}
      {x.def.projectFile && st.mode === "managed_block" && (
        <label className="flex items-center gap-2 text-caption text-fg-2">
          <Switch checked={st.projectRules} disabled={busy} onCheckedChange={(v) => void configure({ projectRules: v })} aria-label={t(`${k}.projectRules`, { file: x.def.projectFile })} />
          {t(`${k}.projectRules`, { file: x.def.projectFile })}
        </label>
      )}
      {status && <div className="text-caption">{status}</div>}
      <ConfirmDialog
        isOpen={confirm}
        variant="info"
        title={t(`${k}.enableTitle`, { name: x.def.name })}
        message={t(`${k}.enableBody.${st.mode}`, { path: x.path })}
        confirmText={t(`${k}.enableOk`)}
        onConfirm={() => {
          setConfirm(false);
          void configure({ enabled: true });
        }}
        onCancel={() => setConfirm(false)}
      />
    </div>
  );
}

function PreviewDialog({ agent, mode, name, onClose }: { agent: string; mode: SyncMode; name: string; onClose: () => void }) {
  const { t } = useTranslation();
  const k = "brain.profile";
  const q = useQuery({ queryKey: ["brain", "profile", "preview", agent, mode], queryFn: () => brainApi.previewProfileTarget(agent, mode, true) });
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[760px]">
        <DialogHeader className="border-b border-border pb-3">
          <DialogTitle>{t(`${k}.previewTitle`, { name, mode: t(`${k}.modes.${mode}`) })}</DialogTitle>
        </DialogHeader>
        <div className="flex max-h-[70vh] flex-col gap-4 overflow-y-auto px-6 py-4">
          {q.isLoading && <Loading />}
          {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
          {q.data?.inject && (
            <section className="flex flex-col gap-1.5">
              <h3 className="m-0 text-caption font-semibold text-fg-2">{t(`${k}.injectTitle`)}</h3>
              <pre className="m-0 whitespace-pre-wrap rounded-control border border-border bg-subtle p-3 font-mono text-[12px]">{q.data.inject}</pre>
            </section>
          )}
          {q.data?.files.map((f) => (
            <section key={f.path} className="flex flex-col gap-1.5">
              <h3 className="m-0 flex items-center gap-2 text-caption font-semibold text-fg-2">
                <span className="min-w-0 flex-1 truncate font-mono">{f.path}</span>
                {!f.exists && <Pill tone="action">{t(`${k}.newFile`)}</Pill>}
                {!f.changed && <Pill>{t(`${k}.unchanged`)}</Pill>}
              </h3>
              <DiffView lines={f.diff} />
            </section>
          ))}
          {q.data && !q.data.files.length && !q.data.inject && <Empty title={t(`${k}.nothing`)} />}
          {q.data?.compiled && (
            <details className="rounded-panel border border-border px-3 py-2">
              <summary className="cursor-pointer select-none text-caption text-fg-2">{t(`${k}.compiled`)}</summary>
              <pre className="m-0 mt-2 whitespace-pre-wrap font-mono text-[12px] text-fg-2">{q.data.compiled}</pre>
            </details>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
