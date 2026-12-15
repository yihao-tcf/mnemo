// 身份面板：点左侧栏最上面的头像，从右侧展开。
//   头部：居中头像（点了打开身份名片，右下角铅笔换头像）、名字、气质、本机状态，下面是只有图标的两个页签（动态 / 身份）；
//   动态：一次对话一条（做了什么 + 一句结果；还没整理的用原话）、Agent 查记忆的搜索、从对话里记下的关键信息；
//         「后台」里是智忆自己做的事。默认今天、可前后翻天，点一条跳到对应页面；
//   身份：四份档案的四宫格（图标、名称、最近更新时间，有待确认提议时带数字）+「用 AI 完善」菜单（去对话里说、从现有 Agent 生成，都要确认后才写）。
//         点一份档案后面板挪到左边、右边打开这份文件编辑（下方带待确认提议）。
// 空间规则、跨 Agent 同步、全部待确认提议仍在「设置 → 身份」。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Archive, Bookmark, Check, ChevronLeft, ChevronRight, FileBarChart, FileText, IdCard, List, Loader2, MessageCircle, Moon, NotebookPen, PenLine, Plug, RefreshCcw, Search, Settings2, Sparkles, Wand2, X, Zap } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Empty, Loading } from "@/components/brain/common";
import { CardEditor } from "@/components/profile/ProfilePage";
import { IdentityCardGrid, IdentityHero, PROPOSAL_KIND, useIdentityCards, type CardKey } from "@/components/profile/IdentityCards";
import { ProposalById } from "@/components/dream/Proposals";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { brainApi, type BackgroundEvent, type FeedItem } from "@/lib/api/brain";
import { parseMnemoLink, type ChatTarget } from "@/lib/api/chat";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

type Tab = "activity" | "identity";
const TAB_KEY = "mnemo.profile.tab";

const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const shiftDay = (date: string, n: number) => {
  const [y, m, d] = date.split("-").map(Number);
  return ymd(new Date(y, m - 1, d + n));
};

export interface ProfileDoc {
  key: CardKey;
  edit?: boolean;
}

interface Props {
  open: boolean;
  onClose: () => void;
  /** 打开笔记日历的某一天 */
  onOpenDaily: (date: string) => void;
  /** 打开「设置 → 身份」 */
  onOpenSettings: () => void;
  /** 后台活动里的链接（mnemo:go/… / mnemo:memory/…） */
  onNavigate: (t: ChatTarget) => void;
  /** 打开对话，输入框里预填一句（不直接发） */
  onDraftChat: (text: string) => void;
}

export function ProfilePanel({ open, onClose, onOpenDaily, onOpenSettings, onNavigate, onDraftChat }: Props) {
  const { t } = useTranslation();
  const [doc, setDoc] = useState<ProfileDoc | null>(null);
  const { byKey } = useIdentityCards();
  useEffect(() => {
    if (!open) setDoc(null);
  }, [open]);
  // Esc：先关文档，再关面板（输入框里按 Esc 不处理）
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const el = e.target as HTMLElement | null;
      if (el?.closest("input, textarea, [contenteditable=true], [role=dialog]")) return;
      if (doc) setDoc(null);
      else onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, doc, onClose]);
  if (!open) return null;
  const panel = <PanelBody onClose={onClose} onOpenDaily={onOpenDaily} onOpenSettings={onOpenSettings} onNavigate={onNavigate} onDraftChat={onDraftChat} active={doc?.key} onOpenDoc={setDoc} floating={!!doc} />;
  if (!doc) {
    return (
      <aside id="profile-panel" aria-label={t("brain.profile.panel.aria")} className="mb-2 me-2 flex w-[340px] shrink-0 flex-col overflow-hidden rounded-[10px] border border-border bg-app shadow-v7-sm">
        {panel}
      </aside>
    );
  }
  // 打开文档：盖住内容区，面板浮在左边，右边是文档
  return (
    <div className="absolute inset-y-0 end-0 start-[60px] z-30 flex gap-3 bg-sidebar pb-2 pe-2">
      <aside id="profile-panel" aria-label={t("brain.profile.panel.aria")} className="flex w-[340px] shrink-0 flex-col overflow-hidden rounded-[14px] border border-border bg-app shadow-v7-md">
        {panel}
      </aside>
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-[10px] border border-border bg-app shadow-v7-sm">
        <CardEditor
          key={doc.key}
          variant="doc"
          card={byKey.get(doc.key)}
          title={t(`brain.profile.identityCard.cards.${doc.key}`)}
          about={t(`brain.profile.about.${doc.key}`)}
          proposalKind={PROPOSAL_KIND[doc.key]}
          onClose={() => setDoc(null)}
        />
      </div>
    </div>
  );
}

function PanelBody({
  onClose,
  onOpenDaily,
  onOpenSettings,
  onNavigate,
  onDraftChat,
  onOpenDoc,
  active,
  floating,
}: Omit<Props, "open"> & { onOpenDoc: (d: ProfileDoc) => void; active?: CardKey; floating: boolean }) {
  const { t } = useTranslation();
  const k = "brain.profile.panel";
  const { byKey, pendingOf, identity, cards } = useIdentityCards();
  const [tab, setTabState] = useState<Tab>(() => (localStorage.getItem(TAB_KEY) === "identity" ? "identity" : "activity"));
  const [boot, setBoot] = useState(false);
  const setTab = (v: Tab) => {
    localStorage.setItem(TAB_KEY, v);
    setTabState(v);
  };
  // 打开了文档时，面板停在「身份」
  const shown: Tab = floating ? "identity" : tab;
  return (
    <>
      <div className="relative shrink-0 px-4 pb-3 pt-5">
        <HoverTip content={t(`${k}.close`)}>
          <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.close`)} className="absolute end-2.5 top-2.5" onClick={onClose}>
            <X className="h-4 w-4" />
          </Button>
        </HoverTip>
        <IdentityHero identity={identity} identityCard={byKey.get("identity")} onOpen={() => onOpenDoc({ key: "identity" })} className="px-6">
          <div className="mt-1.5 flex items-center gap-1.5 text-caption text-fg-3">
            <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-success" />
            {t(`${k}.status`)}
          </div>
        </IdentityHero>
      </div>
      <div className="shrink-0 px-4 pb-3">
        <SegmentedControl<Tab>
          size="sm"
          aria-label={t(`${k}.aria`)}
          value={shown}
          onValueChange={setTab}
          className="w-full [&>button]:flex-1"
          items={[
            { value: "activity", label: <span className="sr-only">{t(`${k}.tabs.activity`)}</span>, icon: List },
            { value: "identity", label: <span className="sr-only">{t(`${k}.tabs.identity`)}</span>, icon: IdCard },
          ]}
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-4">
        {shown === "activity" ? (
          <Activity onOpenDaily={onOpenDaily} onNavigate={onNavigate} />
        ) : cards.isError ? (
          <Notice tone="danger" title={extractErrorMessage(cards.error)} />
        ) : cards.isLoading ? (
          <Loading />
        ) : (
          <div className="flex flex-col gap-3">
            <IdentityCardGrid byKey={byKey} pendingOf={pendingOf} active={active} onOpen={(key) => onOpenDoc({ key })} />
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  className="flex items-center justify-center gap-1.5 rounded-[12px] border border-dashed border-border-strong px-3 py-2.5 text-body text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 data-[state=open]:bg-subtle"
                >
                  <Sparkles className="h-4 w-4" strokeWidth={1.7} />
                  {t(`${k}.ai.title`)}
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="w-[var(--radix-dropdown-menu-trigger-width)]">
                <AiItem icon={MessageCircle} title={t(`${k}.ai.chat`)} hint={t(`${k}.ai.chatHint`)} onSelect={() => onDraftChat(t(`${k}.ai.chatDraft`))} />
                <AiItem icon={Wand2} title={t(`${k}.ai.boot`)} hint={t(`${k}.ai.bootHint`)} onSelect={() => setBoot(true)} />
              </DropdownMenuContent>
            </DropdownMenu>
            <button type="button" onClick={onOpenSettings} className="flex items-center gap-1.5 self-start rounded-control px-1 py-0.5 text-caption text-fg-2 hover:text-fg-1">
              <Settings2 className="h-3.5 w-3.5" strokeWidth={1.6} />
              {t(`${k}.manage`)}
            </button>
          </div>
        )}
      </div>
      <BootstrapDialog open={boot} onOpenChange={setBoot} />
    </>
  );
}

function AiItem({ icon: Icon, title, hint, onSelect }: { icon: typeof MessageCircle; title: string; hint: string; onSelect: () => void }) {
  return (
    <DropdownMenuItem onSelect={onSelect} className="items-start gap-2.5 py-2">
      <Icon className="mt-0.5 h-4 w-4 shrink-0 text-fg-3" strokeWidth={1.7} />
      <span className="min-w-0 flex-1">
        <span className="block text-body font-medium text-fg-1">{title}</span>
        <span className="mt-0.5 block text-caption text-fg-3">{hint}</span>
      </span>
    </DropdownMenuItem>
  );
}

/** 从现有 Agent 生成：先看会读哪些材料 → 后台生成 → 逐张预览 Diff，采纳后才写进卡片 */
function BootstrapDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (v: boolean) => void }) {
  const { t } = useTranslation();
  const k = "brain.profile.panel.boot";
  const queryClient = useQueryClient();
  const preview = useQuery({ queryKey: ["brain", "profile", "bootPreview"], queryFn: brainApi.profileBootstrapPreview, enabled: open, staleTime: 0 });
  const status = useQuery({
    queryKey: ["brain", "profile", "bootStatus"],
    queryFn: brainApi.profileBootstrapStatus,
    enabled: open,
    refetchInterval: (q) => (open && q.state.data?.status === "running" ? 1500 : false),
  });
  const [busy, setBusy] = useState(false);
  const st = status.data;
  const ids = st?.status === "done" ? (st.proposals ?? []) : [];
  // 生成完刷新卡片和提议
  useEffect(() => {
    if (st?.status === "done" || st?.status === "failed") void queryClient.invalidateQueries({ queryKey: ["brain", "proposals"] });
  }, [st?.status, st?.finishedAt]); // eslint-disable-line react-hooks/exhaustive-deps
  const start = async () => {
    setBusy(true);
    try {
      const r = await brainApi.profileBootstrap();
      queryClient.setQueryData(["brain", "profile", "bootStatus"], r);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const approveAll = async () => {
    setBusy(true);
    let ok = 0;
    try {
      for (const id of ids) {
        try {
          await brainApi.resolveProposal(id, true);
          ok += 1;
        } catch {
          /* 已处理过的跳过 */
        }
      }
      toast.success(t(`${k}.approvedAll`, { count: ok }));
      void queryClient.invalidateQueries({ queryKey: ["brain"] });
    } finally {
      setBusy(false);
    }
  };
  const files = preview.data?.files ?? [];
  const nothing = preview.isSuccess && !files.length && !preview.data.memories;
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[86vh] max-w-[720px] flex-col">
        <DialogHeader className="flex-row items-center justify-between gap-3 pe-4">
          <DialogTitle>{t(`${k}.title`)}</DialogTitle>
          <Button variant="ghost" size="icon-compact" aria-label={t("common.close")} onClick={() => onOpenChange(false)}>
            <X className="h-4 w-4" />
          </Button>
        </DialogHeader>
        <div className="min-h-0 flex-auto overflow-y-auto px-6 pb-6">
          {st?.status === "running" ? (
            <div className="flex flex-col items-center gap-3 py-14 text-center">
              <Loader2 className="h-7 w-7 animate-spin text-action-text" />
              <p className="m-0 text-body text-fg-2">{t(`${k}.running`)}</p>
            </div>
          ) : st?.status === "done" ? (
            <div className="flex flex-col gap-3">
              <Notice tone={ids.length ? "direct" : "neutral"} title={ids.length ? t(`${k}.doneTitle`, { count: ids.length }) : t(`${k}.noChange`)}>
                {st.sources?.length ? t(`${k}.used`, { sources: st.sources.join("、") }) : null}
              </Notice>
              {ids.map((id) => (
                <ProposalById key={id} id={id} />
              ))}
              <div className="flex items-center justify-end gap-2 pt-1">
                <Button size="compact" variant="quiet" disabled={busy} onClick={() => void start()}>
                  <RefreshCcw className="h-3.5 w-3.5" />
                  {t(`${k}.again`)}
                </Button>
                {ids.length > 1 && (
                  <Button size="compact" variant="solid" disabled={busy} onClick={() => void approveAll()}>
                    {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
                    {t(`${k}.approveAll`)}
                  </Button>
                )}
              </div>
            </div>
          ) : (
            <div className="flex flex-col gap-3">
              <p className="m-0 text-body text-fg-2">{t(`${k}.intro`)}</p>
              {st?.status === "failed" && <Notice tone="danger" title={t(`${k}.failed`)}>{st.error}</Notice>}
              {preview.isLoading ? (
                <Loading />
              ) : preview.isError ? (
                <Notice tone="danger" title={extractErrorMessage(preview.error)} />
              ) : nothing ? (
                <Notice tone="warning" title={t(`${k}.nothing`)} />
              ) : (
                <div className="flex flex-col overflow-hidden rounded-[12px] border border-border">
                  {files.map((f, i) => (
                    <div key={f.path} className={cn("flex items-center gap-2 px-3 py-2", i > 0 && "border-t border-border")} title={f.path}>
                      <FileText className="h-3.5 w-3.5 shrink-0 text-fg-3" />
                      <span className="min-w-0 flex-1 truncate text-body">{f.label}</span>
                      <span className="shrink-0 text-caption tabular-nums text-fg-3">{t(`${k}.chars`, { count: f.chars })}</span>
                    </div>
                  ))}
                  <div className={cn("flex items-center gap-2 px-3 py-2", files.length > 0 && "border-t border-border")}>
                    <Sparkles className="h-3.5 w-3.5 shrink-0 text-fg-3" />
                    <span className="min-w-0 flex-1 text-body">{t(`${k}.memories`)}</span>
                    <span className="shrink-0 text-caption tabular-nums text-fg-3">{t(`${k}.memoryCount`, { count: preview.data?.memories ?? 0 })}</span>
                  </div>
                </div>
              )}
              <p className="m-0 text-caption text-fg-3">{t(`${k}.safety`, { model: preview.data?.model ?? t(`${k}.noModel`) })}</p>
              <div className="flex justify-end">
                <Button variant="solid" disabled={busy || nothing || !preview.data?.model} onClick={() => void start()}>
                  {busy ? <Loader2 className="h-4 w-4 animate-spin" /> : <Wand2 className="h-4 w-4" />}
                  {t(`${k}.start`)}
                </Button>
              </div>
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

const FEED_ICON: Record<FeedItem["kind"], typeof MessageCircle> = { chat: MessageCircle, search: Search, memory: Bookmark };
const BG_ICON: Record<BackgroundEvent["kind"], typeof MessageCircle> = { daily: NotebookPen, dream: Moon, write: PenLine, native: FileText, recall: Zap, mcp: Plug, report: FileBarChart, hygiene: Archive, memory: PenLine, proactive: Sparkles };
/** 「全部」里不再列的后台事件：搜索和记下已经一条条列出来了 */
const COVERED_BG: BackgroundEvent["kind"][] = ["write", "mcp"];
type Show = "all" | "chats" | "background";
const SHOW_KEY = "mnemo.profile.activityShow";

interface Row {
  key: string;
  time: number;
  icon: typeof MessageCircle;
  /** 后台事件用虚线圈，和自己的动态区分开 */
  background: boolean;
  tone?: string;
  title: string;
  detail?: string;
  detailTone?: string;
  meta: string[];
  tag?: string;
  link?: string | null;
}

const hhmm = (ms: number) => {
  const d = new Date(ms);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
};

/** 动态：对话、搜索、记下的关键信息，以及后台事件；新的在上 */
function Activity({ onOpenDaily, onNavigate }: { onOpenDaily: (date: string) => void; onNavigate: (t: ChatTarget) => void }) {
  const { t } = useTranslation();
  const k = "brain.profile.panel";
  const today = ymd(new Date());
  const [date, setDate] = useState(today);
  const [show, setShowState] = useState<Show>(() => {
    const v = localStorage.getItem(SHOW_KEY);
    return v === "chats" || v === "background" ? v : "all";
  });
  const setShow = (v: Show) => {
    localStorage.setItem(SHOW_KEY, v);
    setShowState(v);
  };
  const feed = useQuery({ queryKey: ["brain", "feed", date], queryFn: () => brainApi.feed(date), staleTime: 15_000, refetchOnWindowFocus: true, enabled: show !== "background" });
  const bg = useQuery({ queryKey: ["brain", "background", date], queryFn: () => brainApi.background(date), staleTime: 15_000, refetchOnWindowFocus: true, enabled: show !== "chats" });
  const mine: Row[] =
    show === "background"
      ? []
      : (feed.data ?? [])
          .filter((f) => show === "all" || f.kind === "chat")
          .map((f, i) => ({
            key: `f-${f.kind}-${f.time}-${i}`,
            time: f.time,
            icon: FEED_ICON[f.kind] ?? Sparkles,
            background: false,
            tone: f.kind === "memory" ? "bg-action-soft text-action-text" : f.kind === "search" ? "bg-route-soft text-route-text" : "bg-subtle text-fg-2",
            title: f.title,
            detail: f.detail,
            detailTone: f.status === "warning" ? "text-warning-text" : undefined,
            meta: [f.agentName ?? "", f.project ?? ""].filter(Boolean),
            tag: f.raw ? t(`${k}.raw`) : undefined,
            link: f.link,
          }));
  const events: Row[] =
    show === "chats"
      ? []
      : (bg.data ?? [])
          .filter((e) => show === "background" || !COVERED_BG.includes(e.kind))
          .map((e, i) => ({
            key: `bg-${e.kind}-${e.time}-${i}`,
            time: e.time,
            icon: BG_ICON[e.kind] ?? Sparkles,
            background: true,
            tone: e.status === "failed" ? "text-danger-text" : e.status === "warning" ? "text-warning-text" : "text-fg-3",
            title: e.title,
            detail: e.detail,
            detailTone: e.status === "failed" ? "text-danger-text" : undefined,
            meta: [t(`${k}.bgKinds.${e.kind}`)],
            tag: e.status === "running" ? t(`${k}.running`) : undefined,
            link: e.link,
          }));
  const rows = [...mine, ...events].sort((a, b) => b.time - a.time);
  const loading = (show !== "background" && feed.isLoading) || (show !== "chats" && bg.isLoading);
  const error = (show !== "background" && feed.error) || (show !== "chats" && bg.error);
  const label = date === today ? t(`${k}.today`) : date === shiftDay(today, -1) ? t(`${k}.yesterday`) : date;
  const openLink = (link?: string | null) => {
    const target = link ? parseMnemoLink(link) : null;
    if (target) onNavigate(target);
    else onOpenDaily(date);
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-1">
        <HoverTip content={t(`${k}.prevDay`)}>
          <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.prevDay`)} onClick={() => setDate(shiftDay(date, -1))}>
            <ChevronLeft className="h-4 w-4" />
          </Button>
        </HoverTip>
        <span className="min-w-0 flex-1 text-center text-body font-medium tabular-nums" aria-live="polite">{label}</span>
        <HoverTip content={t(`${k}.nextDay`)}>
          <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.nextDay`)} disabled={date >= today} onClick={() => setDate(shiftDay(date, 1))}>
            <ChevronRight className="h-4 w-4" />
          </Button>
        </HoverTip>
      </div>
      <SegmentedControl<Show>
        size="sm"
        aria-label={t(`${k}.show.aria`)}
        value={show}
        onValueChange={setShow}
        className="w-full [&>button]:flex-1"
        items={(["all", "chats", "background"] as const).map((v) => ({ value: v, label: t(`${k}.show.${v}`) }))}
      />
      {loading ? (
        <Loading />
      ) : error ? (
        <Notice tone="danger" title={extractErrorMessage(error)} />
      ) : !rows.length ? (
        <Empty title={t(`${k}.activityEmpty`)} hint={t(show === "background" ? `${k}.backgroundEmptyHint` : show === "chats" ? `${k}.chatsEmptyHint` : `${k}.activityEmptyHint`)} />
      ) : (
        <ul className="m-0 flex list-none flex-col p-0">
          {rows.map((r) => {
            const Icon = r.icon;
            return (
              <li key={r.key}>
                <button type="button" onClick={() => openLink(r.link)} className="flex w-full items-start gap-3 rounded-control px-1.5 py-2.5 text-start transition-colors hover:bg-subtle">
                  <span
                    aria-hidden="true"
                    className={cn(
                      "mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center",
                      r.background ? "rounded-full border border-dashed border-border-strong" : "rounded-[10px]",
                      r.tone,
                    )}
                  >
                    <Icon className="h-4 w-4" strokeWidth={1.7} />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-body font-medium text-fg-1 [overflow-wrap:anywhere]">{r.title}</span>
                    {r.detail && <span className={cn("mt-0.5 line-clamp-2 text-caption", r.detailTone ?? "text-fg-2")}>{r.detail}</span>}
                    <span className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-3">
                      <span className="shrink-0 tabular-nums">{hhmm(r.time)}</span>
                      {r.meta.map((m) => (
                        <span key={m} className="min-w-0 truncate">
                          {m}
                        </span>
                      ))}
                      {r.tag && <span className="shrink-0 rounded-full bg-subtle px-1.5 text-[10px] leading-4 text-fg-3">{r.tag}</span>}
                    </span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      <button type="button" onClick={() => onOpenDaily(date)} className="self-center rounded-control px-2 py-1 text-caption text-fg-2 hover:text-fg-1">
        {t(`${k}.openDaily`)}
      </button>
    </div>
  );
}
