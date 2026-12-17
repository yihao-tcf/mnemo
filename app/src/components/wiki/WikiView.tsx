// 双链 Wiki：左侧按空间 → 文件夹分组的页面目录树，中间 Markdown 阅读 / 编辑（底部反向链接、出链、证据记忆），
// 右上角切换节点关系图谱。页面本体是 vault/spaces/<space>/wiki/[<folder>/]<slug>.md，Obsidian 直接能开。
// 正文里的 [[页面]] 渲染成双链、[来源: m_xxx] 渲染成证据胶囊（点开记忆详情）。
// 08 问题页：每页回答一个问题（页头可填可改）；有新知识还没并入时列表亮点、页头提示，可「立即生成」；
// 能挪文件夹、看历史版本（差异、恢复）；按问题和正文搜页；人工段落的修改提议在页内确认。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { BookMarked, Brain, FilePlus2, Folder, History, Link2, Loader2, Maximize, Moon, Network, PenLine, Save, Sparkles, Trash2, UserPen, BookOpenText, ListTree, ZoomIn, ZoomOut } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { DiffView, Empty, Loading, MarkdownEditor, Pill, fmtTime } from "@/components/brain/common";
import { ProposalList } from "@/components/dream/Proposals";
import { Checkbox } from "@/components/ui/checkbox";
import { MemoryDetail, type SessionOpener } from "@/components/memories/MemoryPage";
import { SessionMarkdown, openSessionLink } from "@/components/sessions/reader/SessionMarkdown";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { brainApi, type SpaceOverview, type WikiGraph, type WikiPage } from "@/lib/api/brain";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

type View = "page" | "graph";
const SEL_KEY = "mnemo.wiki.page";

/** 摘要是纯文本：去掉 [来源: …] 标注和 [[ ]] 括号 */
const stripCitations = (s: string) =>
  s
    .replace(/\s*\[(?:来源|source|sources)\s*[:：][^\]\n]*\]/gi, "")
    .replace(/\[\[([^\]|\n]+)(?:\|([^\]\n]+))?\]\]/g, (_, title: string, alias?: string) => (alias ?? title).trim());

/** [[标题]] / [[标题|别名]] → 内部链接；[来源: m_a, m_b] → 证据胶囊。代码块里的不动 */
export function linkifyWiki(body: string): string {
  const parts = body.split(/(```[\s\S]*?```)/g);
  return parts
    .map((p, i) =>
      i % 2
        ? p
        : p
            .replace(/\[\[([^\]|\n]+)(?:\|([^\]\n]+))?\]\]/g, (_, title: string, alias?: string) => `[${(alias ?? title).trim()}](mnemo:wiki/${encodeURIComponent(title.trim())})`)
            .replace(/\[(?:来源|source|sources)\s*[:：]\s*([^\]\n]+)\]/gi, (_, ids: string) =>
              ids
                .split(/[,，\s]+/)
                .filter((x) => /^m_[0-9a-zA-Z]+$/.test(x))
                .map((id) => `[↗${id}](mnemo:memory/${id})`)
                .join(" "),
            ),
    )
    .join("");
}

export function WikiView({ tabs, opener }: { tabs: ReactNode; opener: SessionOpener }) {
  const { t } = useTranslation();
  const k = "brain.wiki";
  const queryClient = useQueryClient();
  const [view, setView] = useState<View>("page");
  const [space, setSpace] = useState<string>("_");
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState<string | null>(() => localStorage.getItem(SEL_KEY));
  const [creating, setCreating] = useState(false);
  const spaces = useQuery({ queryKey: ["brain", "spaces"], queryFn: brainApi.spaces });
  const spaceNames = useMemo(() => new Map((spaces.data ?? []).map((s) => [s.spaceId, s.name])), [spaces.data]);
  const pages = useQuery({ queryKey: ["brain", "wiki", "pages"], queryFn: () => brainApi.wikiPages() });
  // Wiki 检查（规则，毫秒级）：有问题的页在列表上亮点
  const issues = useQuery({ queryKey: ["brain", "wiki", "check"], queryFn: () => brainApi.wikiCheck() });
  const all = pages.data ?? [];
  // 08：按问题和正文搜页（后端），和标题 / 问题的本地匹配取并集
  const [phraseQ, setPhraseQ] = useState("");
  useEffect(() => {
    const id = window.setTimeout(() => setPhraseQ(filter.trim()), 300);
    return () => window.clearTimeout(id);
  }, [filter]);
  const searched = useQuery({
    queryKey: ["brain", "wiki", "search", phraseQ, space],
    queryFn: () => brainApi.searchWikiPages(phraseQ, space === "_" ? undefined : space),
    enabled: phraseQ.length >= 2,
  });
  const select = (id: string | null) => {
    setSelected(id);
    if (id) localStorage.setItem(SEL_KEY, id);
    else localStorage.removeItem(SEL_KEY);
    setView("page");
  };
  useEffect(() => {
    if (!pages.data) return;
    if (!selected || !pages.data.some((p) => p.pageId === selected)) setSelected(pages.data[0]?.pageId ?? null);
  }, [pages.data]); // eslint-disable-line react-hooks/exhaustive-deps

  const groups = useMemo(() => {
    const phrase = filter.trim().toLowerCase();
    const hitIds = new Set(phrase.length >= 2 ? (searched.data ?? []).map((h) => h.pageId) : []);
    const bySpace = new Map<string, WikiPage[]>();
    for (const p of all) {
      if (space !== "_" && p.spaceId !== space) continue;
      if (phrase && !hitIds.has(p.pageId) && ![p.title, p.summary, p.question, p.folder, ...p.tags].filter(Boolean).join(" ").toLowerCase().includes(phrase)) continue;
      bySpace.set(p.spaceId, [...(bySpace.get(p.spaceId) ?? []), p]);
    }
    const names = new Map((spaces.data ?? []).map((s) => [s.spaceId, s.name]));
    return [...bySpace.entries()]
      .map(([id, list]) => {
        const sorted = list.sort((a, b) => a.title.localeCompare(b.title));
        // 文件夹只是归类：没放文件夹的在前，再按文件夹名
        const folders = new Map<string, WikiPage[]>();
        for (const p of sorted) folders.set(p.folder ?? "", [...(folders.get(p.folder ?? "") ?? []), p]);
        const ordered = [...folders.entries()].sort((a, b) => (a[0] === "" ? -1 : b[0] === "" ? 1 : a[0].localeCompare(b[0])));
        return { id, name: names.get(id) ?? id, count: list.length, folders: ordered };
      })
      .sort((a, b) => a.name.localeCompare(b.name));
  }, [all, space, filter, spaces.data, searched.data]);

  const openTitle = (title: string, fromSpace?: string) => {
    const lower = title.toLowerCase();
    const hit = all.find((p) => p.title.toLowerCase() === lower && (!fromSpace || p.spaceId === fromSpace)) ?? all.find((p) => p.title.toLowerCase() === lower);
    if (hit) select(hit.pageId);
    else toast.info(t(`${k}.ghost`, { title }));
  };

  return (
    <>
      <TopBarTitle
        icon={<Brain className="h-4 w-4" strokeWidth={1.6} />}
        title={t("mem.page.title")}
        tabs={tabs}
        actions={
          <>
            <SegmentedControl<View>
              size="sm"
              aria-label={t(`${k}.viewAria`)}
              value={view}
              onValueChange={setView}
              items={[
                { value: "page", label: t(`${k}.viewPage`), icon: ListTree },
                { value: "graph", label: t(`${k}.viewGraph`), icon: Network },
              ]}
            />
            <Button size="compact" variant="solid" onClick={() => setCreating(true)} disabled={!spaces.data?.length}>
              <FilePlus2 className="h-3.5 w-3.5" />
              {t("eng.wiki.newTitle")}
            </Button>
          </>
        }
      />
      <div className="flex min-h-0 flex-1">
        <aside className="flex w-[248px] shrink-0 flex-col gap-2 border-e border-border bg-surface/50 p-3">
          <Select value={space} onValueChange={setSpace}>
            <SelectTrigger aria-label={t(`${k}.space`)}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="_">{t(`${k}.allSpaces`)}</SelectItem>
              {(spaces.data ?? []).map((s) => (
                <SelectItem key={s.spaceId} value={s.spaceId}>
                  {s.name}（{s.wikiPages}）
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <SearchField value={filter} onValueChange={setFilter} busy={searched.isFetching} clearLabel={t("mem.models.clear")} placeholder={t(`${k}.filter`)} aria-label={t(`${k}.filter`)} />
          <nav aria-label={t(`${k}.tree`)} className="min-h-0 flex-1 overflow-y-auto">
            {pages.isLoading && <Loading />}
            {!pages.isLoading && groups.length === 0 && <div className="px-1 py-4 text-caption text-fg-3">{all.length ? t(`${k}.noMatch`) : t(`${k}.emptyTree`)}</div>}
            {groups.map((g) => (
              <div key={g.id} className="mb-2">
                <div className="flex items-center gap-1 px-1 py-1 text-caption font-semibold text-fg-3">
                  <span className="min-w-0 flex-1 truncate">{g.name}</span>
                  <span className="tabular-nums">{g.count}</span>
                </div>
                {g.folders.map(([folder, list]) => (
                  <div key={folder || "_root"} className={cn(folder && "mt-0.5")}>
                    {folder && (
                      <div className="flex items-center gap-1.5 px-2 py-0.5 text-caption text-fg-3">
                        <Folder className="h-3.5 w-3.5 shrink-0" strokeWidth={1.6} />
                        <span className="min-w-0 flex-1 truncate">{folder}</span>
                        <span className="tabular-nums">{list.length}</span>
                      </div>
                    )}
                    {list.map((p) => (
                      <PageRow key={p.pageId} p={p} folder={!!folder} active={selected === p.pageId && view === "page"} issues={issues.data?.[p.pageId]} onSelect={() => select(p.pageId)} />
                    ))}
                  </div>
                ))}
              </div>
            ))}
          </nav>
        </aside>
        <div className="min-w-0 flex-1">
          {view === "graph" ? (
            <GraphView spaceId={space === "_" ? undefined : space} names={spaceNames} selected={selected} onOpen={select} onGhost={(title) => openTitle(title)} />
          ) : selected ? (
            <PageView key={selected} id={selected} opener={opener} onOpenTitle={openTitle} onDeleted={() => {
              void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
              select(null);
            }} />
          ) : (
            <Empty icon={<BookMarked className="h-6 w-6" />} title={t(`${k}.empty`)} hint={t(`${k}.emptyHint`)} />
          )}
        </div>
      </div>
      {creating && (
        <CreateDialog
          spaces={spaces.data ?? []}
          folders={[...new Set(all.map((p) => p.folder).filter((f): f is string => !!f))]}
          defaultSpace={space === "_" ? undefined : space}
          onClose={() => setCreating(false)}
          onCreated={(p) => {
            setCreating(false);
            void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
            void queryClient.invalidateQueries({ queryKey: ["brain", "spaces"] });
            select(p.pageId);
          }}
        />
      )}
    </>
  );
}

/** 目录里的一页：问题页的问题放在悬浮提示里；有新知识没并入亮蓝点，Wiki 检查有问题亮黄 / 红点 */
function PageRow({ p, folder, active, issues, onSelect }: { p: WikiPage; folder: boolean; active: boolean; issues?: import("@/lib/api/brain").WikiIssue[]; onSelect: () => void }) {
  const { t } = useTranslation();
  const k = "brain.wiki";
  const row = (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "page" : undefined}
      className={cn("flex w-full items-center gap-1.5 rounded-control px-2 py-1 text-start text-body text-fg-1 hover:bg-subtle", folder && "ps-5", active && "bg-selected hover:bg-selected")}
    >
      <BookOpenText className="h-3.5 w-3.5 shrink-0 text-fg-3" />
      <span className="min-w-0 flex-1 truncate">{p.title}</span>
      {p.humanEdited && <UserPen className="h-3 w-3 shrink-0 text-success-text" aria-label={t(`${k}.humanEdited`)} />}
      {!!p.pending && <span className="h-2 w-2 shrink-0 rounded-full bg-action" role="img" aria-label={t("eng.wiki.staleDot", { count: p.pending })} />}
      {issues && (
        <span
          className={cn("h-2 w-2 shrink-0 rounded-full", issues.some((i) => i.kind === "all_evidence_invalid" || i.kind === "invalid_evidence") ? "bg-danger" : "bg-warning")}
          role="img"
          aria-label={t(`${k}.check.dot`, { count: issues.length })}
        />
      )}
    </button>
  );
  if (!p.question && !p.pending) return row;
  return (
    <HoverTip
      side="right"
      variant="card"
      content={
        <span className="flex max-w-[300px] flex-col gap-0.5">
          <span className="font-medium">{p.title}</span>
          {p.question && <span className="opacity-80">{t("eng.wiki.question")}{p.question}</span>}
          {!!p.pending && <span className="opacity-80">{t("eng.wiki.staleDot", { count: p.pending })}</span>}
        </span>
      }
    >
      {row}
    </HoverTip>
  );
}

type Mode = "read" | "edit";

function PageView({ id, opener, onOpenTitle, onDeleted }: { id: string; opener: SessionOpener; onOpenTitle: (title: string, space?: string) => void; onDeleted: () => void }) {
  const { t } = useTranslation();
  const k = "brain.wiki";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "wiki", "page", id], queryFn: () => brainApi.wikiPage(id) });
  const [mode, setMode] = useState<Mode>("read");
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [memory, setMemory] = useState<string | null>(null);
  const [history, setHistory] = useState(false);
  const [generating, setGenerating] = useState(false);
  const folders = useQuery({ queryKey: ["brain", "wiki", "folders"], queryFn: brainApi.wikiFolders, staleTime: Infinity });
  const pageList = useQuery({ queryKey: ["brain", "wiki", "pages"], queryFn: () => brainApi.wikiPages() });
  const v = q.data;
  // 页面头部已经有标题：正文开头和标题相同的一级标题不再重复显示
  const content = useMemo(() => {
    if (!v) return "";
    const body = v.body
      .replace(/^\s*#\s+(.+)\n+/, (all, h: string) => (h.trim() === v.page.title.trim() ? "" : all))
      // 人工页里 Dreaming 区块的边界注释只给编辑看，阅读时去掉（阅读器不渲染 HTML，会原样显示出来）
      .replace(/^[ \t]*<!-- mnemo:dream:(?:start|end) -->[ \t]*$/gm, "");
    return linkifyWiki(body);
  }, [v]);
  if (q.isLoading) return <Loading />;
  if (q.isError || !v) return <div className="p-6"><Notice tone="danger" title={extractErrorMessage(q.error)} /></div>;
  const p = v.page;
  const onLink = (url: string) => {
    const wiki = /^mnemo:wiki\/(.+)$/i.exec(url);
    if (wiki) return onOpenTitle(decodeURIComponent(wiki[1]), p.spaceId);
    const mem = /^mnemo:memory\/(.+)$/i.exec(url);
    if (mem) return setMemory(mem[1]);
    openSessionLink(url).catch((e: unknown) => toast.error(extractErrorMessage(e)));
  };
  const generate = async () => {
    setGenerating(true);
    try {
      await brainApi.generateWikiPage(id);
      toast.success(t("eng.wiki.generating"));
      void queryClient.invalidateQueries({ queryKey: ["brain", "dream"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setGenerating(false);
    }
  };
  const move = async (folder: string | null) => {
    try {
      await brainApi.moveWikiPage(id, folder);
      toast.success(folder ? t("eng.wiki.moved", { folder }) : t("eng.wiki.movedRoot"));
      void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const knownFolders = [...new Set([...(folders.data ?? []), ...(pageList.data ?? []).map((x) => x.folder).filter((f): f is string => !!f)])];
  const save = async () => {
    setSaving(true);
    try {
      await brainApi.saveWikiPage(id, draft, v.hash);
      toast.success(t(`${k}.saved`));
      setMode("read");
      void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };
  return (
    <div className="flex h-full min-h-0">
      <div className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[820px] flex-col gap-4 px-6 py-5">
          <header className="flex flex-col gap-2">
            <div className="flex items-start gap-2">
              <h1 className="m-0 min-w-0 flex-1 text-title font-semibold">{p.title}</h1>
              <SegmentedControl<Mode>
                size="sm"
                aria-label={t(`${k}.mode`)}
                value={mode}
                onValueChange={(m) => {
                  if (m === "edit") setDraft(v.content);
                  setMode(m);
                }}
                items={[
                  { value: "read", label: t(`${k}.read`) },
                  { value: "edit", label: t(`${k}.edit`), icon: PenLine },
                ]}
              />
              {mode === "edit" ? (
                <Button size="compact" variant="solid" disabled={saving || draft === v.content} onClick={() => void save()}>
                  {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
                  {t(`${k}.save`)}
                </Button>
              ) : (
                <>
                  <HoverTip content={p.question ? t("eng.wiki.generate") : t("eng.wiki.needQuestion")}>
                    <span>
                      <Button size="compact" variant="neutral" disabled={!p.question || generating} onClick={() => void generate()}>
                        {generating ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
                        {t("eng.wiki.generate")}
                      </Button>
                    </span>
                  </HoverTip>
                  <HoverTip content={t("eng.wiki.history")}>
                    <Button size="icon-compact" variant="ghost" aria-label={t("eng.wiki.history")} onClick={() => setHistory(true)}>
                      <History className="h-4 w-4" />
                    </Button>
                  </HoverTip>
                  <HoverTip content={t(`${k}.delete`)}>
                    <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.delete`)} onClick={() => setDeleting(true)}>
                      <Trash2 className="h-4 w-4" />
                    </Button>
                  </HoverTip>
                </>
              )}
            </div>
            <QuestionRow id={id} question={p.question ?? null} />
            <div className="flex flex-wrap items-center gap-1.5 text-caption text-fg-3">
              {p.humanEdited ? <Pill tone="success"><UserPen className="h-3 w-3" />{t(`${k}.humanEdited`)}</Pill> : <Pill tone="action"><Moon className="h-3 w-3" />{t(`${k}.byDream`)}</Pill>}
              {p.tags.map((tag) => (
                <Pill key={tag}>#{tag}</Pill>
              ))}
              <FolderSelect value={p.folder ?? null} folders={knownFolders} onChange={(f) => void move(f)} />
              <span>{t(`${k}.updatedAt`, { time: fmtTime(p.updatedAt) })}</span>
              {p.lastDreamId && <span className="font-mono">{p.lastDreamId}</span>}
              {v.contentSource && v.contentSource !== "local" && <Pill>{v.contentSource === "OpenViking" ? "OpenViking" : t(v.contentSource === "missing" ? "mnemo.retrieval.vikingMissing" : v.contentSource === "offline" ? "mnemo.retrieval.vikingOffline" : "mnemo.retrieval.vikingLocal")}</Pill>}
              <span className="min-w-0 truncate font-mono" title={v.path}>{v.path}</span>
            </div>
            {p.summary && mode === "read" && <p className="m-0 text-body text-fg-2">{stripCitations(p.summary)}</p>}
            {!!v.pending && (
              <Notice tone="neutral" title={t("eng.wiki.stale", { count: v.pending })}>
                <div className="flex flex-wrap items-center gap-2">
                  <span>{t("eng.wiki.staleHint")}</span>
                  {p.question && (
                    <Button size="compact" variant="neutral" disabled={generating} onClick={() => void generate()}>
                      {generating ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
                      {t("eng.wiki.generate")}
                    </Button>
                  )}
                </div>
              </Notice>
            )}
            <PageProposals target={p.filePath} />
            {!!v.issues?.length && (
              <Notice tone={v.issues.some((i) => i.kind === "all_evidence_invalid" || i.kind === "invalid_evidence") ? "warning" : "neutral"} title={t(`${k}.check.title`, { count: v.issues.length })}>
                <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
                  {v.issues.map((i, n) => (
                    <li key={n}>
                      <span className="font-medium">{t(`${k}.check.kinds.${i.kind}`)}</span>
                      <span className="text-fg-2">：{i.detail}</span>
                    </li>
                  ))}
                </ul>
                <div className="mt-1 text-caption text-fg-3">{t(`${k}.check.hint`)}</div>
              </Notice>
            )}
          </header>
          {mode === "edit" ? (
            <>
              <Notice tone="neutral" title={t(`${k}.editHint`)} />
              <MarkdownEditor ariaLabel={t(`${k}.edit`)} value={draft} onChange={setDraft} rows={28} className="min-h-[480px]" />
            </>
          ) : (
            <SessionMarkdown content={content} onOpenLink={onLink} className="text-body" />
          )}
          {mode === "read" && (
            <footer className="mt-2 grid gap-3 border-t border-border pt-4 md:grid-cols-2">
              <LinkList title={t(`${k}.backlinks`)} empty={t(`${k}.noBacklinks`)}>
                {v.backlinks.map((b) => (
                  <LinkChip key={b.pageId} onClick={() => onOpenTitle(b.title, b.spaceId)}>
                    {b.title}
                  </LinkChip>
                ))}
              </LinkList>
              <LinkList title={t(`${k}.outlinks`)} empty={t(`${k}.noOutlinks`)}>
                {v.outlinks.map((o) => (
                  <LinkChip key={o.title} ghost={!o.pageId} onClick={() => onOpenTitle(o.title, p.spaceId)}>
                    {o.title}
                  </LinkChip>
                ))}
              </LinkList>
              <div className="md:col-span-2">
                <LinkList title={t(`${k}.evidence`, { count: v.evidence.length })} empty={t(`${k}.noEvidence`)}>
                  {v.evidence.map((m) => (
                    <button key={m.memoryId} type="button" onClick={() => setMemory(m.memoryId)} className="flex w-full items-center gap-2 rounded-control px-2 py-1 text-start hover:bg-subtle">
                      <span className="font-mono text-[11px] text-fg-3">{m.memoryId}</span>
                      <span className={cn("min-w-0 flex-1 truncate text-body", m.status !== "active" && "line-through opacity-60")}>{m.title}</span>
                      {m.verifyStatus === "fact_mismatch" && <Pill tone="danger">{t("brain.verify.mismatchShort")}</Pill>}
                      {m.verifyStatus === "verified" && <Pill tone="success">{t("brain.verify.verified")}</Pill>}
                    </button>
                  ))}
                </LinkList>
              </div>
            </footer>
          )}
        </div>
      </div>
      {memory && (
        <aside className="w-[380px] shrink-0 overflow-y-auto border-s border-border bg-surface">
          <MemoryDetail id={memory} opener={opener} onClose={() => setMemory(null)} onOpen={setMemory} onEdit={() => toast.info(t("brain.daily.editInMemory"))} />
        </aside>
      )}
      {history && <HistoryDialog id={id} onClose={() => setHistory(false)} />}
      <ConfirmDialog
        isOpen={deleting}
        title={t(`${k}.deleteTitle`)}
        message={t(`${k}.deleteBody`, { title: p.title })}
        confirmText={t(`${k}.delete`)}
        onConfirm={() => {
          setDeleting(false);
          brainApi
            .deleteWikiPage(id)
            .then(() => {
              toast.success(t(`${k}.deleted`));
              onDeleted();
            })
            .catch((e) => toast.error(extractErrorMessage(e)));
        }}
        onCancel={() => setDeleting(false)}
      />
    </div>
  );
}

/** 页头的问题：有就显示、可改；没有就给「填写问题」 */
function QuestionRow({ id, question }: { id: string; question: string | null }) {
  const { t } = useTranslation();
  const k = "eng.wiki";
  const queryClient = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(question ?? "");
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    try {
      await brainApi.setWikiQuestion(id, draft.trim());
      toast.success(t(`${k}.questionSaved`));
      setEditing(false);
      void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  if (editing)
    return (
      <div className="flex items-center gap-1.5">
        <Input
          autoFocus
          className="min-w-0 flex-1"
          aria-label={t(`${k}.questionLabel`)}
          value={draft}
          maxLength={200}
          placeholder={t(`${k}.questionPlaceholder`)}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) void save();
            if (e.key === "Escape") setEditing(false);
          }}
        />
        <Button size="compact" variant="solid" disabled={busy} onClick={() => void save()}>
          {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
          {t("brain.wiki.save")}
        </Button>
        <Button size="compact" variant="quiet" disabled={busy} onClick={() => setEditing(false)}>
          {t("mem.models.cancel")}
        </Button>
      </div>
    );
  return (
    <div className="flex min-w-0 items-center gap-1.5 text-body">
      {question ? (
        <span className="min-w-0 flex-1 text-fg-1">
          <span className="text-fg-3">{t(`${k}.question`)}</span>
          {question}
        </span>
      ) : (
        <span className="min-w-0 flex-1 text-fg-3">{t(`${k}.noQuestion`)}</span>
      )}
      <Button
        size="compact"
        variant="quiet"
        onClick={() => {
          setDraft(question ?? "");
          setEditing(true);
        }}
      >
        <PenLine className="h-3.5 w-3.5" />
        {question ? t(`${k}.editQuestion`) : t(`${k}.setQuestion`)}
      </Button>
    </div>
  );
}

const ROOT = "__root__";
const CUSTOM = "__custom__";

/** 文件夹（只是归类，挪了链接和 ID 都不变）：默认几个 + 已有的 + 自己填 */
function FolderSelect({ value, folders, onChange }: { value: string | null; folders: string[]; onChange: (f: string | null) => void }) {
  const { t } = useTranslation();
  const k = "eng.wiki";
  const [custom, setCustom] = useState<string | null>(null);
  // Enter / Esc 之后输入框卸载时还会补一次 blur，用它挡住重复保存
  const done = useRef(false);
  const commit = () => {
    if (done.current || custom === null) return;
    done.current = true;
    const name = custom.trim();
    if (name && name !== value) onChange(name);
    setCustom(null);
  };
  const all = [...new Set([...folders, ...(value ? [value] : [])])];
  if (custom !== null)
    return (
      <span className="inline-flex items-center gap-1">
        <Input
          autoFocus
          className="h-6 w-[120px] text-caption"
          aria-label={t(`${k}.folderPlaceholder`)}
          placeholder={t(`${k}.folderPlaceholder`)}
          value={custom}
          onChange={(e) => setCustom(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) commit();
            if (e.key === "Escape") {
              done.current = true;
              setCustom(null);
            }
          }}
          // 点到别处也按已填的内容保存，免得输了名字一失焦就丢
          onBlur={commit}
        />
      </span>
    );
  return (
    <Select
      value={value ?? ROOT}
      onValueChange={(v) => {
        if (v === CUSTOM) {
          done.current = false;
          setCustom("");
        }
        else if ((v === ROOT ? null : v) !== value) onChange(v === ROOT ? null : v);
      }}
    >
      <SelectTrigger className="h-6 w-auto min-w-0 gap-1 px-2 text-caption" aria-label={t(`${k}.move`)}>
        <Folder className="h-3 w-3 shrink-0" />
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={ROOT}>{t(`${k}.rootFolder`)}</SelectItem>
        {all.map((f) => (
          <SelectItem key={f} value={f}>
            {f}
          </SelectItem>
        ))}
        <SelectItem value={CUSTOM}>{t(`${k}.customFolder`)}</SelectItem>
      </SelectContent>
    </Select>
  );
}

/** 这页待确认的修改提议（人工段落的修改；补问题现在直接写上，wiki_question 只剩历史记录） */
function PageProposals({ target }: { target: string }) {
  const { t } = useTranslation();
  const q = useQuery({ queryKey: ["brain", "proposals", "pending", ""], queryFn: () => brainApi.dreamProposals("pending") });
  const n = (q.data ?? []).filter((p) => p.target === target && (p.kind === "wiki_edit" || p.kind === "wiki_question")).length;
  if (!n) return null;
  return (
    <details className="rounded-panel border border-border bg-warning-soft px-3 py-2">
      <summary className="cursor-pointer select-none text-caption font-medium text-warning-text">{t("eng.wiki.pendingProposals", { count: n })}</summary>
      <div className="mt-2">
        <ProposalList kinds={["wiki_edit", "wiki_question"]} target={target} emptyHint="" />
      </div>
    </details>
  );
}

/** 页面历史：最近 20 版，看和当前的差异、恢复到某一版（当前内容会另存一版） */
function HistoryDialog({ id, onClose }: { id: string; onClose: () => void }) {
  const { t } = useTranslation();
  const k = "eng.wiki";
  const queryClient = useQueryClient();
  const list = useQuery({ queryKey: ["brain", "wiki", "versions", id], queryFn: () => brainApi.wikiVersions(id) });
  const [pick, setPick] = useState<number | null>(null);
  const [confirm, setConfirm] = useState(false);
  const cur = pick ?? list.data?.[0]?.version ?? null;
  const detail = useQuery({ queryKey: ["brain", "wiki", "version", id, cur], queryFn: () => brainApi.wikiVersion(id, cur!), enabled: cur !== null });
  const restore = async () => {
    if (cur === null) return;
    try {
      await brainApi.restoreWikiVersion(id, cur);
      toast.success(t(`${k}.restored`, { v: cur }));
      void queryClient.invalidateQueries({ queryKey: ["brain", "wiki"] });
      onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const by = (s: string) =>
    s === "human" ? t(`${k}.byHuman`) : s === "earlier" ? t(`${k}.byEarlier`) : s.startsWith("dream:") ? `${t(`${k}.byDream`)} ${s.slice(6)}` : s;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[860px]">
        <DialogHeader>
          <DialogTitle>{t(`${k}.history`)}</DialogTitle>
        </DialogHeader>
        <div className="flex min-h-[360px] gap-3 px-6 py-1">
          {list.isLoading ? (
            <Loading />
          ) : !list.data?.length ? (
            <div className="py-6 text-caption text-fg-3">{t(`${k}.historyEmpty`)}</div>
          ) : (
            <>
              <ol className="m-0 flex w-[210px] shrink-0 list-none flex-col gap-0.5 overflow-y-auto p-0">
                {list.data.map((v) => (
                  <li key={v.version}>
                    <button
                      type="button"
                      aria-current={cur === v.version ? "true" : undefined}
                      onClick={() => setPick(v.version)}
                      className={cn("flex w-full flex-col rounded-control px-2 py-1 text-start text-caption hover:bg-subtle", cur === v.version && "bg-selected hover:bg-selected")}
                    >
                      <span className="font-medium text-fg-1">{t(`${k}.version`, { v: v.version })}</span>
                      <span className="text-fg-3">
                        {fmtTime(v.createdAt)} · {by(v.by)}
                      </span>
                    </button>
                  </li>
                ))}
              </ol>
              <div className="flex min-w-0 flex-1 flex-col gap-2">
                <span className="text-caption text-fg-3">{t(`${k}.diffHint`)}</span>
                {detail.isLoading ? <Loading /> : detail.data ? <DiffView lines={detail.data.diff} maxHeight="max-h-[460px]" /> : null}
              </div>
            </>
          )}
        </div>
        <DialogFooter>
          <Button size="compact" variant="neutral" onClick={onClose}>
            {t(`${k}.close`)}
          </Button>
          <Button size="compact" variant="solid" disabled={cur === null || !list.data?.length} onClick={() => setConfirm(true)}>
            <History className="h-3.5 w-3.5" />
            {t(`${k}.restore`)}
          </Button>
        </DialogFooter>
        <ConfirmDialog
          isOpen={confirm}
          title={t(`${k}.restore`)}
          message={t(`${k}.restoreConfirm`, { v: cur })}
          confirmText={t(`${k}.restore`)}
          zIndex="top"
          onConfirm={() => {
            setConfirm(false);
            void restore();
          }}
          onCancel={() => setConfirm(false)}
        />
      </DialogContent>
    </Dialog>
  );
}

function LinkList({ title, empty, children }: { title: string; empty: string; children: ReactNode[] }) {
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="m-0 flex items-center gap-1.5 text-caption font-semibold text-fg-3">
        <Link2 className="h-3.5 w-3.5" />
        {title}
      </h3>
      {children.length ? <div className="flex flex-wrap gap-1.5">{children}</div> : <span className="text-caption text-fg-3">{empty}</span>}
    </section>
  );
}

function LinkChip({ children, onClick, ghost }: { children: ReactNode; onClick: () => void; ghost?: boolean }) {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onClick}
      title={ghost ? t("brain.wiki.ghostTip") : undefined}
      className={cn("rounded-full border px-2.5 text-caption leading-[22px] transition-colors hover:border-border-strong hover:bg-subtle", ghost ? "border-dashed border-border text-fg-3" : "border-border text-fg-1")}
    >
      {children}
    </button>
  );
}

function CreateDialog({ spaces, folders, defaultSpace, onClose, onCreated }: { spaces: SpaceOverview[]; folders: string[]; defaultSpace?: string; onClose: () => void; onCreated: (p: WikiPage) => void }) {
  const { t } = useTranslation();
  const k = "brain.wiki";
  const e = "eng.wiki";
  const defaults = useQuery({ queryKey: ["brain", "wiki", "folders"], queryFn: brainApi.wikiFolders, staleTime: Infinity });
  const [space, setSpace] = useState(defaultSpace ?? spaces[0]?.spaceId ?? "");
  const [title, setTitle] = useState("");
  const [question, setQuestion] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [now, setNow] = useState(false);
  const [sourceFile, setSourceFile] = useState<File>();
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (!title.trim() || !space || busy) return;
    setBusy(true);
    try {
      let body: string | undefined;
      if (sourceFile) {
        try {
          if (sourceFile.size > 1024 * 1024 || !/\.(md|markdown|txt)$/i.test(sourceFile.name)) throw new Error();
          body = new TextDecoder("utf-8", { fatal: true }).decode(await sourceFile.arrayBuffer());
          if (!body.trim() || body.includes("\0")) throw new Error();
        } catch {
          toast.error(t("mnemo.retrieval.vikingFileError"));
          return;
        }
      }
      const p = await brainApi.createWikiPage(space, title.trim(), { question: question.trim() || undefined, folder: folder ?? undefined, body });
      toast.success(t(`${k}.created`));
      if (!sourceFile && now && question.trim()) {
        await brainApi
          .generateWikiPage(p.pageId)
          .then(() => toast.success(t(`${e}.generating`)))
          .catch((err) => toast.error(extractErrorMessage(err)));
      }
      onCreated(p);
    } catch (err) {
      toast.error(extractErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  const field = (label: string, child: ReactNode) => (
    <label className="flex flex-col gap-1.5">
      <span className="text-caption font-medium text-fg-2">{label}</span>
      {child}
    </label>
  );
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[500px]">
        <DialogHeader>
          <DialogTitle>{t(`${e}.newTitle`)}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-6 py-2">
          <p className="m-0 text-caption text-fg-2">{t(`${e}.newHint`)}</p>
          {field(
            t(`${k}.space`),
            <Select value={space} onValueChange={setSpace}>
              <SelectTrigger aria-label={t(`${k}.space`)}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {spaces.map((s) => (
                  <SelectItem key={s.spaceId} value={s.spaceId}>
                    {s.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>,
          )}
          {field(t(`${e}.nameLabel`), <Input autoFocus value={title} onChange={(ev) => setTitle(ev.target.value)} placeholder={t(`${e}.namePlaceholder`)} />)}
          {field(t("mnemo.retrieval.vikingImport"), <Input type="file" accept=".md,.markdown,.txt" disabled={busy} onChange={(ev) => {
            const file = ev.target.files?.[0];
            setSourceFile(file);
            if (file) {
              setNow(false);
              if (!title.trim() || title === sourceFile?.name.replace(/\.[^.]+$/, "")) setTitle(file.name.replace(/\.[^.]+$/, ""));
            }
          }} />)}
          {field(
            t(`${e}.questionLabel`),
            <Input value={question} maxLength={200} onChange={(ev) => setQuestion(ev.target.value)} onKeyDown={(ev) => ev.key === "Enter" && !ev.nativeEvent.isComposing && void submit()} placeholder={t(`${e}.questionPlaceholder`)} />,
          )}
          <div className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-fg-2">{t(`${e}.folder`)}</span>
            <div>
              <FolderSelect value={folder} folders={[...new Set([...(defaults.data ?? []), ...folders])]} onChange={setFolder} />
            </div>
          </div>
          <label className="flex items-center gap-2 text-body">
            <Checkbox checked={now} disabled={!!sourceFile || !question.trim()} onCheckedChange={(v) => setNow(v === true)} />
            {t(`${e}.generateNow`)}
          </label>
        </div>
        <DialogFooter>
          <Button size="compact" variant="neutral" onClick={onClose}>
            {t("mem.models.cancel")}
          </Button>
          <Button size="compact" variant="solid" disabled={busy || !title.trim() || !space} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.create`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ─── 图谱 ────────────────────────────────────────────────────────────────────
// 布局：按空间分组，组内力导向（不夹边界），再按「节点 + 标签」矩形去重叠，最后把各组像货架一样排开。
// 坐标是世界坐标，画面用 {缩放, 平移} 换算到屏幕；标签固定 11px，按链接数优先、放不下的先隐藏，放大后逐渐都露出来。

const FONT = 11;
const LABEL_MAX = 18;
const HEADER_FONT = 12;
const GROUP_PAD = 18;
const GROUP_GAP = 72;
const MIN_SCALE = 0.08;
const MAX_SCALE = 4;

interface LNode {
  id: string;
  title: string;
  label: string;
  /** 标签宽度（11px 字号下的估算） */
  lw: number;
  ghost: boolean;
  degree: number;
  space: string;
  r: number;
  x: number;
  y: number;
}
interface LGroup {
  space: string;
  name: string;
  x: number;
  y: number;
  w: number;
  h: number;
}
interface GraphLayout {
  nodes: LNode[];
  byId: Map<string, LNode>;
  groups: LGroup[];
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}
interface Viewport {
  s: number;
  tx: number;
  ty: number;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const labelOf = (t: string) => (t.length > LABEL_MAX ? `${t.slice(0, LABEL_MAX - 1)}…` : t);
/** 估算文字宽度：中日韩全角按 1em，其余按 0.6em */
const textWidth = (s: string, font: number) => {
  let w = 0;
  for (const ch of s) w += /[⺀-￯]/.test(ch) ? font : font * 0.6;
  return w;
};
const fitText = (s: string, font: number, max: number) => {
  if (textWidth(s, font) <= max) return s;
  let out = "";
  for (const ch of s) {
    if (textWidth(`${out}${ch}…`, font) > max) break;
    out += ch;
  }
  return out ? `${out}…` : "";
};
const radiusOf = (degree: number) => 5 + Math.min(10, degree * 1.5);
// 节点占位矩形（圆点 + 下方标签），中心在 (x, y + BOX_DY)
const BOX_DY = 7;
const boxHW = (p: LNode) => Math.max(p.r, p.lw / 2) + 6;
const boxHH = (p: LNode) => p.r + 11 + 3;

/** 组内布局：葵花序螺旋起步（结果可复现），Fruchterman-Reingold 迭代，再去掉矩形重叠 */
function layoutGroup(nodes: LNode[], edges: [number, number][]) {
  const n = nodes.length;
  nodes.forEach((p, i) => {
    const a = i * 2.39996;
    const rr = 40 * Math.sqrt(i + 0.5);
    p.x = rr * Math.cos(a);
    p.y = rr * Math.sin(a);
  });
  if (n > 1) {
    const k = 70;
    const gravity = 0.9;
    const iters = 320;
    const fx = new Float64Array(n);
    const fy = new Float64Array(n);
    for (let it = 0; it < iters; it++) {
      fx.fill(0);
      fy.fill(0);
      for (let i = 0; i < n; i++)
        for (let j = i + 1; j < n; j++) {
          let dx = nodes[i].x - nodes[j].x;
          let dy = nodes[i].y - nodes[j].y;
          if (Math.abs(dx) + Math.abs(dy) < 0.01) {
            dx = (i - j) * 0.1;
            dy = 0.1;
          }
          const d = Math.max(1, Math.hypot(dx, dy));
          const f = (k * k) / d;
          fx[i] += (dx / d) * f;
          fy[i] += (dy / d) * f;
          fx[j] -= (dx / d) * f;
          fy[j] -= (dy / d) * f;
        }
      for (const [i, j] of edges) {
        const dx = nodes[i].x - nodes[j].x;
        const dy = nodes[i].y - nodes[j].y;
        const d = Math.max(1, Math.hypot(dx, dy));
        const f = (d * d) / k;
        fx[i] -= (dx / d) * f;
        fy[i] -= (dy / d) * f;
        fx[j] += (dx / d) * f;
        fy[j] += (dy / d) * f;
      }
      const temp = k * 1.5 * (1 - it / iters) + 0.5;
      for (let i = 0; i < n; i++) {
        // 线性向心力：孤立节点不会被推远，也不需要夹在画布边界里
        fx[i] -= nodes[i].x * gravity;
        fy[i] -= nodes[i].y * gravity;
        const len = Math.max(0.01, Math.hypot(fx[i], fy[i]));
        const step = Math.min(len, temp);
        nodes[i].x += (fx[i] / len) * step;
        nodes[i].y += (fy[i] / len) * step;
      }
    }
    // 标签是横向的长条：先横向拉开一些，去重叠时挪得更少
    for (const p of nodes) p.x *= 1.7;
  }
  // 去重叠：两两矩形相交就沿重叠较小的方向各让一半，直到没有重叠
  for (let pass = 0; pass < 500; pass++) {
    let moved = false;
    for (let i = 0; i < n; i++)
      for (let j = i + 1; j < n; j++) {
        const a = nodes[i];
        const b = nodes[j];
        const dx = a.x - b.x;
        const dy = a.y - b.y;
        const ox = boxHW(a) + boxHW(b) - Math.abs(dx);
        const oy = boxHH(a) + boxHH(b) - Math.abs(dy);
        if (ox <= 0 || oy <= 0) continue;
        moved = true;
        if (ox < oy) {
          const s = (dx === 0 ? (i < j ? 1 : -1) : Math.sign(dx)) * (ox / 2 + 0.5);
          a.x += s;
          b.x -= s;
        } else {
          const s = (dy === 0 ? (i < j ? 1 : -1) : Math.sign(dy)) * (oy / 2 + 0.5);
          a.y += s;
          b.y -= s;
        }
      }
    if (!moved) break;
  }
}

function layoutGraph(g: WikiGraph, names: Map<string, string>): GraphLayout {
  const byId = new Map<string, LNode>();
  for (const n of g.nodes) {
    const label = labelOf(n.title);
    byId.set(n.id, { id: n.id, title: n.title, label, lw: textWidth(label, FONT), ghost: n.ghost, degree: n.degree, space: n.spaceId ?? "", r: radiusOf(n.degree), x: 0, y: 0 });
  }
  // 未建页面没有空间：跟着第一个链接它的页面走
  for (const e of g.edges) {
    const a = byId.get(e.from);
    const b = byId.get(e.to);
    if (!a || !b) continue;
    if (!a.space && b.space) a.space = b.space;
    if (!b.space && a.space) b.space = a.space;
  }
  const bySpace = new Map<string, LNode[]>();
  for (const p of byId.values()) bySpace.set(p.space, [...(bySpace.get(p.space) ?? []), p]);

  const groups: (LGroup & { members: LNode[] })[] = [];
  for (const [space, list] of bySpace) {
    // 链接多的排前面，螺旋起步时落在中间
    list.sort((a, b) => b.degree - a.degree || a.title.localeCompare(b.title));
    const idx = new Map(list.map((p, i) => [p.id, i]));
    const edges: [number, number][] = [];
    for (const e of g.edges) {
      const i = idx.get(e.from);
      const j = idx.get(e.to);
      if (i !== undefined && j !== undefined && i !== j) edges.push([i, j]);
    }
    layoutGroup(list, edges);
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const p of list) {
      minX = Math.min(minX, p.x - boxHW(p));
      maxX = Math.max(maxX, p.x + boxHW(p));
      minY = Math.min(minY, p.y + BOX_DY - boxHH(p));
      maxY = Math.max(maxY, p.y + BOX_DY + boxHH(p));
    }
    const name = names.get(space) ?? space;
    const w = Math.max(maxX - minX + GROUP_PAD * 2, textWidth(name, HEADER_FONT) + 8);
    const h = maxY - minY + GROUP_PAD * 2;
    const ox = (w - (maxX - minX)) / 2 - minX;
    for (const p of list) {
      p.x += ox;
      p.y += GROUP_PAD - minY;
    }
    groups.push({ space, name, x: 0, y: 0, w, h, members: list });
  }

  // 货架式排布：高的组先放，每行宽度按总面积取一个偏宽的比例
  groups.sort((a, b) => b.h - a.h || b.members.length - a.members.length);
  const area = groups.reduce((s, g) => s + (g.w + GROUP_GAP) * (g.h + GROUP_GAP), 0);
  const rowW = Math.max(Math.max(...groups.map((g) => g.w)), Math.sqrt(area * 1.6));
  let x = 0;
  let y = 0;
  let rowH = 0;
  for (const gr of groups) {
    if (x > 0 && x + gr.w > rowW) {
      x = 0;
      y += rowH + GROUP_GAP;
      rowH = 0;
    }
    gr.x = x;
    gr.y = y;
    for (const p of gr.members) {
      p.x += x;
      p.y += y;
    }
    x += gr.w + GROUP_GAP;
    rowH = Math.max(rowH, gr.h);
  }
  const minX = Math.min(...groups.map((g) => g.x));
  const minY = Math.min(...groups.map((g) => g.y));
  const maxX = Math.max(...groups.map((g) => g.x + g.w));
  const maxY = Math.max(...groups.map((g) => g.y + g.h));
  return { nodes: [...byId.values()], byId, groups: groups.map(({ members: _m, ...g }) => g), minX, minY, maxX, maxY };
}

function fitView(L: GraphLayout, w: number, h: number): Viewport {
  const margin = 28;
  const head = L.groups.length > 1 ? 22 : 0; // 组名写在组框上方
  const bw = Math.max(1, L.maxX - L.minX);
  const bh = Math.max(1, L.maxY - L.minY);
  const s = clamp(Math.min((w - margin * 2) / bw, (h - margin * 2 - head) / bh), MIN_SCALE, 1.2);
  return { s, tx: w / 2 - (L.minX + bw / 2) * s, ty: (h + head) / 2 - (L.minY + bh / 2) * s };
}

function GraphView({ spaceId, names, selected, onOpen, onGhost }: { spaceId?: string; names: Map<string, string>; selected: string | null; onOpen: (id: string) => void; onGhost: (title: string) => void }) {
  const { t } = useTranslation();
  const k = "brain.wiki";
  const q = useQuery({ queryKey: ["brain", "wiki", "graph", spaceId ?? ""], queryFn: () => brainApi.wikiGraph(spaceId) });
  const [hover, setHover] = useState<string | null>(null);
  const L = useMemo(() => (q.data?.nodes.length ? layoutGraph(q.data, names) : null), [q.data, names]);

  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [svg, setSvg] = useState<SVGSVGElement | null>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [vp, setVp] = useState<Viewport | null>(null);
  const fittedFor = useRef<GraphLayout | null>(null);
  const drag = useRef<{ id: number; x: number; y: number; tx: number; ty: number; moved: boolean } | null>(null);
  const dragged = useRef(false);
  const [panning, setPanning] = useState(false);

  useEffect(() => {
    if (!wrap) return;
    const ro = new ResizeObserver(([entry]) => setSize({ w: entry.contentRect.width, h: entry.contentRect.height }));
    ro.observe(wrap);
    return () => ro.disconnect();
  }, [wrap]);

  // 换了数据（切空间、刷新）就重新适应窗口；之后窗口变化保留用户的缩放和位置
  useEffect(() => {
    if (L && size.w > 0 && size.h > 0 && fittedFor.current !== L) {
      fittedFor.current = L;
      setVp(fitView(L, size.w, size.h));
    }
  }, [L, size]);

  const zoomAt = useCallback((mx: number, my: number, factor: number) => {
    setVp((v) => {
      if (!v) return v;
      const s = clamp(v.s * factor, MIN_SCALE, MAX_SCALE);
      const f = s / v.s;
      return { s, tx: mx - (mx - v.tx) * f, ty: my - (my - v.ty) * f };
    });
  }, []);

  // 滚轮 / 触控板（双指滑动、捏合）都以指针为中心缩放；要 passive: false 才能拦住页面滚动
  useEffect(() => {
    if (!svg) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const rect = svg.getBoundingClientRect();
      const dy = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaMode === 2 ? e.deltaY * rect.height : e.deltaY;
      zoomAt(e.clientX - rect.left, e.clientY - rect.top, Math.exp(-dy * (e.ctrlKey ? 0.01 : 0.002)));
    };
    svg.addEventListener("wheel", onWheel, { passive: false });
    return () => svg.removeEventListener("wheel", onWheel);
  }, [svg, zoomAt]);

  const order = useMemo(() => (L ? [...L.nodes].sort((a, b) => Number(a.ghost) - Number(b.ghost) || b.degree - a.degree || a.title.localeCompare(b.title)) : []), [L]);
  const near = useMemo(() => {
    const s = new Set<string>();
    if (hover && q.data) for (const e of q.data.edges) if (e.from === hover || e.to === hover) s.add(e.from === hover ? e.to : e.from);
    return s;
  }, [hover, q.data]);

  // 标签按优先级放：悬停的、选中的、悬停的邻居、链接多的；和已放的标签相交就先不显示
  const shown = useMemo(() => {
    const out = new Set<string>();
    if (!L || !vp) return out;
    const boxes: [number, number, number, number][] = [];
    const rs = (p: LNode) => p.r * Math.min(1.6, Math.sqrt(vp.s));
    const prio = [hover, selected, ...near].filter((id): id is string => !!id && L.byId.has(id)).map((id) => L.byId.get(id)!);
    // 别的节点的圆点也算障碍：标签不压住圆点中心（边缘被标签底色盖住一点不影响阅读）
    const dots = L.nodes.map((p) => ({ id: p.id, x: p.x * vp.s + vp.tx, y: p.y * vp.s + vp.ty, r: rs(p) * 0.5 }));
    const hit = (b: [number, number, number, number], self: string) => dots.some((d) => d.id !== self && d.x + d.r > b[0] && d.x - d.r < b[2] && d.y + d.r > b[1] && d.y - d.r < b[3]);
    for (const p of [...prio, ...order]) {
      if (out.has(p.id)) continue;
      const sx = p.x * vp.s + vp.tx;
      const sy = p.y * vp.s + vp.ty;
      const b: [number, number, number, number] = [sx - p.lw / 2 - 3, sy + rs(p) + 1, sx + p.lw / 2 + 3, sy + rs(p) + 16];
      if (b[2] < 0 || b[0] > size.w || b[3] < 0 || b[1] > size.h) continue;
      if (p.id !== hover && (boxes.some((o) => b[0] < o[2] && b[2] > o[0] && b[1] < o[3] && b[3] > o[1]) || hit(b, p.id))) continue;
      boxes.push(b);
      out.add(p.id);
    }
    return out;
  }, [L, vp, size, hover, selected, near, order]);

  if (q.isLoading) return <Loading />;
  if (q.isError) return <div className="p-6"><Notice tone="danger" title={extractErrorMessage(q.error)} /></div>;
  const g = q.data!;
  if (!g.nodes.length || !L) return <Empty icon={<Network className="h-6 w-6" />} title={t(`${k}.graphEmpty`)} />;

  const v = vp ?? { s: 1, tx: 0, ty: 0 };
  const X = (x: number) => x * v.s + v.tx;
  const Y = (y: number) => y * v.s + v.ty;
  const rs = (p: LNode) => p.r * Math.min(1.6, Math.sqrt(v.s));
  const open = (n: LNode) => (n.ghost ? onGhost(n.title) : onOpen(n.id));
  const zoomCenter = (factor: number) => zoomAt(size.w / 2, size.h / 2, factor);

  const onPointerDown = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (e.button !== 0 || !vp) return;
    drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, tx: vp.tx, ty: vp.ty, moved: false };
    dragged.current = false;
  };
  const onPointerMove = (e: ReactPointerEvent<SVGSVGElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    const dx = e.clientX - d.x;
    const dy = e.clientY - d.y;
    if (!d.moved) {
      if (Math.hypot(dx, dy) < 4) return;
      // 真的开始拖了才捕获指针，否则节点上的点击会被吞掉
      d.moved = true;
      dragged.current = true;
      setPanning(true);
      e.currentTarget.setPointerCapture(e.pointerId);
    }
    setVp((cur) => (cur ? { ...cur, tx: d.tx + dx, ty: d.ty + dy } : cur));
  };
  const onPointerUp = (e: ReactPointerEvent<SVGSVGElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    if (d.moved && e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
    drag.current = null;
    setPanning(false);
  };

  const multi = L.groups.length > 1;
  return (
    <div className="flex h-full flex-col">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-5 pt-3 text-caption text-fg-3">
        <span>{t(`${k}.graphStats`, { nodes: g.nodes.filter((n) => !n.ghost).length, edges: g.edges.length, ghosts: g.nodes.filter((n) => n.ghost).length })}</span>
        <span className="flex items-center gap-1"><span className="inline-block h-2.5 w-2.5 rounded-full bg-action" />{t(`${k}.legendPage`)}</span>
        <span className="flex items-center gap-1"><span className="inline-block h-2.5 w-2.5 rounded-full border border-dashed border-fg-3" />{t(`${k}.legendGhost`)}</span>
        <span className="ms-auto">{t(`${k}.graphHint`)}</span>
      </div>
      <div ref={setWrap} className="relative min-h-0 flex-1 overflow-hidden">
        <svg
          ref={setSvg}
          width={size.w}
          height={size.h}
          className={cn("absolute inset-0 touch-none select-none", panning ? "cursor-grabbing" : "cursor-grab")}
          role="img"
          aria-label={t(`${k}.viewGraph`)}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
        >
          {vp && (
            <>
              {multi &&
                L.groups.map((gr) => {
                  const x = X(gr.x);
                  const y = Y(gr.y);
                  const w = gr.w * v.s;
                  const title = fitText(gr.name, HEADER_FONT, w + GROUP_GAP * v.s - 12);
                  return (
                    <g key={gr.space || "_"}>
                      <rect x={x} y={y} width={w} height={gr.h * v.s} rx={10} className="fill-subtle/60 stroke-border" strokeWidth={1} />
                      {title && (
                        <text x={x + 2} y={y - 7} className="fill-fg-3 text-[12px] font-semibold">
                          <title>{gr.name}</title>
                          {title}
                        </text>
                      )}
                    </g>
                  );
                })}
              {g.edges.map((e, i) => {
                const a = L.byId.get(e.from);
                const b = L.byId.get(e.to);
                if (!a || !b) return null;
                const lit = hover && (e.from === hover || e.to === hover);
                const cross = a.space !== b.space;
                return (
                  <line
                    key={i}
                    x1={X(a.x)}
                    y1={Y(a.y)}
                    x2={X(b.x)}
                    y2={Y(b.y)}
                    stroke="currentColor"
                    className={lit ? "text-action" : "text-border-strong"}
                    strokeWidth={lit ? 1.6 : 1}
                    strokeOpacity={lit ? 1 : hover ? 0.25 : cross ? 0.45 : 1}
                    strokeDasharray={cross && !lit ? "4 3" : undefined}
                  />
                );
              })}
              {L.nodes.map((n) => {
                const dim = hover && hover !== n.id && !near.has(n.id);
                return (
                  <g
                    key={n.id}
                    transform={`translate(${X(n.x)},${Y(n.y)})`}
                    className={cn("cursor-pointer transition-opacity", dim && "opacity-30")}
                    onMouseEnter={() => setHover(n.id)}
                    onMouseLeave={() => setHover(null)}
                    onClick={() => {
                      if (dragged.current) return;
                      open(n);
                    }}
                    role="button"
                    tabIndex={0}
                    aria-label={n.title}
                    onKeyDown={(e) => e.key === "Enter" && open(n)}
                  >
                    <title>{n.title}</title>
                    <circle r={rs(n)} className={n.ghost ? "fill-surface stroke-fg-3" : selected === n.id ? "fill-warning stroke-warning" : "fill-action stroke-action"} strokeDasharray={n.ghost ? "3 2" : undefined} strokeWidth={1.2} />
                  </g>
                );
              })}
              {L.nodes.map((n) => {
                if (!shown.has(n.id)) return null;
                const dim = hover && hover !== n.id && !near.has(n.id);
                return (
                  <text
                    key={n.id}
                    x={X(n.x)}
                    y={Y(n.y) + rs(n) + 13}
                    textAnchor="middle"
                    className={cn("pointer-events-none stroke-surface text-[11px] transition-opacity", n.ghost ? "fill-fg-3" : "fill-fg-1", hover === n.id && "font-semibold", dim && "opacity-30")}
                    strokeWidth={3}
                    strokeLinejoin="round"
                    style={{ paintOrder: "stroke" }}
                  >
                    {n.label}
                  </text>
                );
              })}
            </>
          )}
        </svg>
        <div className="absolute bottom-3 end-3 flex items-center gap-0.5 rounded-lg border border-border bg-surface p-1 shadow-v7-md">
          <HoverTip content={t(`${k}.zoomOut`)}>
            <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.zoomOut`)} onClick={() => zoomCenter(1 / 1.25)} disabled={!vp || vp.s <= MIN_SCALE}>
              <ZoomOut className="h-4 w-4" strokeWidth={1.6} />
            </Button>
          </HoverTip>
          <span className="w-11 text-center text-caption tabular-nums text-fg-2" aria-live="polite">{Math.round(v.s * 100)}%</span>
          <HoverTip content={t(`${k}.zoomIn`)}>
            <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.zoomIn`)} onClick={() => zoomCenter(1.25)} disabled={!vp || vp.s >= MAX_SCALE}>
              <ZoomIn className="h-4 w-4" strokeWidth={1.6} />
            </Button>
          </HoverTip>
          <HoverTip content={t(`${k}.fitView`)}>
            <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.fitView`)} onClick={() => size.w > 0 && setVp(fitView(L, size.w, size.h))}>
              <Maximize className="h-4 w-4" strokeWidth={1.6} />
            </Button>
          </HoverTip>
        </div>
      </div>
    </div>
  );
}
