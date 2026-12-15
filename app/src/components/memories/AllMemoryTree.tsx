// 「记忆 → 全部记忆」的左侧树（样式同「Agent 原始记忆」的文件树）：项目（或全局）→ 层（事实 / 经历 / 观察，08）→ 类型 → 记忆条目。
// 顶部是搜索、来源、状态和层筛选；选中的条目在右侧内容区显示详情（MemoryPage）。
import { useQuery } from "@tanstack/react-query";
import { Box, Globe, Hourglass, Import, Layers } from "lucide-react";
import { forwardRef, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { agentLabel } from "@/components/memories/MemorySettings";
import { Branch, GroupRow, INDENT, PAD, rowBase } from "@/components/sessions/SessionTree";
import { highlightText } from "@/components/sessions/utils";
import { HoverTip } from "@/components/ui/hover-tip";
import { SearchField } from "@/components/ui/search-field";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { MEMORY_KINDS, MEMORY_LAYERS, memoriesApi, type ListFilter, type MemoryItem, type MemoryLayer, type MemoryOwner } from "@/lib/api/memories";
import { importedFrom } from "@/lib/memoryImport";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

/** 状态筛选：有效 / 待复核 / 已失效 / 全部，外加按核验结果、使用情况（05）、已归档（05） */
type StatusFilter = "active" | "pending" | "inactive" | "all" | "fact_mismatch" | "stale" | "verified" | "never_used" | "recalled_unused" | "archived";

export function useAllMemories(enabled: boolean) {
  const [q, setQ] = useState("");
  const [query, setQuery] = useState("");
  const [owner, setOwner] = useState<MemoryOwner | "_" | "imported">("_");
  const [status, setStatus] = useState<StatusFilter>("active");
  const [layer, setLayer] = useState<MemoryLayer | "_">("_");
  useEffect(() => {
    const id = window.setTimeout(() => setQuery(q.trim()), 250);
    return () => window.clearTimeout(id);
  }, [q]);
  const verify = status === "fact_mismatch" || status === "stale" || status === "verified" ? status : undefined;
  const usage = status === "never_used" || status === "recalled_unused" ? status : undefined;
  const filter: ListFilter = {
    query: query || undefined,
    owners: owner === "_" || owner === "imported" ? [] : [owner],
    imported: owner === "imported" || undefined,
    kinds: [],
    status: status === "inactive" || status === "archived" ? "all" : status === "pending" || status === "all" ? status : "active",
    verify,
    usage,
    archived: status === "archived" ? "only" : status === "all" ? "include" : "exclude",
    layers: layer === "_" ? undefined : [layer],
    limit: 1000,
  };
  const list = useQuery({ queryKey: ["memory", "list", filter], queryFn: () => memoriesApi.list(filter), enabled });
  const items = useMemo(() => (list.data?.items ?? []).filter((m) => status !== "inactive" || m.status !== "active"), [list.data, status]);
  return { q, setQ, query, owner, setOwner, status, setStatus, layer, setLayer, list, items };
}
export type AllMemoriesState = ReturnType<typeof useAllMemories>;

const lastDir = (dir: string) => dir.split(/[\\/]/).filter(Boolean).pop() || dir;

function FilterSelect({ value, onChange, items, label }: { value: string; onChange: (v: string) => void; items: [string, string][]; label: string }) {
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger className="h-8 min-w-0 flex-1 text-caption" aria-label={label}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {items.map(([v, text]) => (
          <SelectItem key={v} value={v}>
            {text}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/** 侧栏头部：搜索 + 筛选 */
export const AllMemoryFilters = forwardRef<HTMLInputElement, { state: AllMemoriesState }>(function AllMemoryFilters({ state }, ref) {
  const { t } = useTranslation();
  return (
    <div className="flex shrink-0 flex-col gap-2 px-3 pb-2 pt-1">
      <SearchField
        ref={ref}
        value={state.q}
        onValueChange={state.setQ}
        busy={state.list.isFetching}
        clearLabel={t("mem.models.clear")}
        placeholder={t("mem.page.searchPlaceholder")}
        aria-label={t("mem.page.searchPlaceholder")}
        autoComplete="off"
      />
      <div className="flex gap-1.5">
        <FilterSelect
          label={t("mem.page.allSources")}
          value={state.owner}
          onChange={(v) => state.setOwner(v as MemoryOwner | "_" | "imported")}
          items={[["_", t("mem.page.allSources")], ...(["mnemo", "agent_native", "human"] as const).map((o) => [o, t(`mem.owners.${o}`)] as [string, string]), ["imported", t("mem.import.filter")]]}
        />
        <FilterSelect
          label={t("mem.page.allStatus")}
          value={state.status}
          onChange={(v) => state.setStatus(v as StatusFilter)}
          items={[
            ["active", t("mem.page.allStatus")],
            ["pending", t("mem.page.statusPending")],
            ["fact_mismatch", t("brain.verify.mismatch")],
            ["stale", t("brain.verify.stale")],
            ["verified", t("brain.verify.verified")],
            ["never_used", t("mem.page.statusNeverUsed")],
            ["recalled_unused", t("mem.page.statusRecalledUnused")],
            ["inactive", t("mem.page.statusInactive")],
            ["archived", t("mem.page.statusArchived")],
            ["all", t("mem.page.statusAll")],
          ]}
        />
        <FilterSelect
          label={t("eng.layer.all")}
          value={state.layer}
          onChange={(v) => state.setLayer(v as MemoryLayer | "_")}
          items={[["_", t("eng.layer.all")], ...MEMORY_LAYERS.map((l) => [l, t(`eng.layer.${l}`)] as [string, string])]}
        />
      </div>
    </div>
  );
});

interface TreeProps {
  items: MemoryItem[];
  query: string;
  selected: string | null;
  overrides: Map<string, boolean>;
  onToggle: (key: string, open: boolean) => void;
  onSelect: (id: string) => void;
}

const isOpen = (p: TreeProps, key: string, fallback: boolean) => (p.query ? true : (p.overrides.get(key) ?? fallback));

const layerOf = (m: MemoryItem): MemoryLayer => m.layer ?? "fact";

/** 项目（全局在前）→ 层 → 类型 → 条目（按发生日期倒序） */
export function AllMemoryTree(props: TreeProps) {
  const { t } = useTranslation();
  const buckets = useMemo(() => {
    const map = new Map<string, { label: string; hint: string; global: boolean; items: MemoryItem[]; latest: number }>();
    for (const m of props.items) {
      const id = m.projectDir ? `p:${m.projectDir}` : "global";
      const b = map.get(id) ?? { label: m.projectDir ? lastDir(m.projectDir) : t("mem.page.global"), hint: m.projectDir ?? "", global: !m.projectDir, items: [], latest: 0 };
      b.items.push(m);
      b.latest = Math.max(b.latest, m.updatedAt);
      map.set(id, b);
    }
    return [...map.entries()].sort((a, b) => Number(b[1].global) - Number(a[1].global) || b[1].latest - a[1].latest);
  }, [props.items, t]);
  return (
    <div className="flex flex-col gap-px px-2 pb-3">
      {buckets.map(([id, b], index) => {
        const key = `bucket:${id}`;
        const holds = b.items.some((m) => m.memoryId === props.selected);
        // 默认展开前三个分组（全局和最近更新的项目）
        const open = isOpen(props, key, holds || index < 3);
        const layers = MEMORY_LAYERS.map((l) => ({ l, items: b.items.filter((m) => layerOf(m) === l) })).filter((x) => x.items.length);
        return (
          <div key={key} className="flex flex-col gap-px">
            <GroupRow
              depth={0}
              open={open}
              strong
              icon={b.global ? <Globe className="h-3.5 w-3.5" strokeWidth={1.6} /> : <Box className="h-3.5 w-3.5" strokeWidth={1.6} />}
              label={b.label}
              count={b.items.length}
              hint={
                <span className="flex flex-col gap-0.5">
                  <span className="font-medium">{b.label}</span>
                  {b.hint && <span className="break-all opacity-80">{b.hint}</span>}
                  <span className="opacity-80">{t("mnemo.memory.count", { count: b.items.length })}</span>
                </span>
              }
              onToggle={() => props.onToggle(key, !open)}
            />
            {open && (
              <Branch depth={0}>
                {layers.map(({ l, items: litems }) => {
                  const lkey = `${key}:${l}`;
                  const lopen = isOpen(props, lkey, true);
                  const kinds = MEMORY_KINDS.map((k) => ({ k, items: litems.filter((m) => m.kind === k) })).filter((x) => x.items.length);
                  return (
                    <div key={lkey} className="flex flex-col gap-px">
                      <GroupRow
                        depth={1}
                        open={lopen}
                        icon={<Layers className={cn("h-3.5 w-3.5", l === "observation" ? "text-action-text" : "text-fg-3")} strokeWidth={1.6} />}
                        label={t(`eng.layer.${l}`)}
                        count={litems.length}
                        hint={t("eng.layer.help")}
                        onToggle={() => props.onToggle(lkey, !lopen)}
                      />
                      {lopen && (
                        <Branch depth={1}>
                          {kinds.map(({ k, items }) => {
                            const kkey = `${lkey}:${k}`;
                            const kopen = isOpen(props, kkey, true);
                            return (
                              <div key={kkey} className="flex flex-col gap-px">
                                <GroupRow
                                  depth={2}
                                  open={kopen}
                                  icon={<span className={cn("h-2 w-2 rounded-full", k === "pitfall" ? "bg-warning" : k === "user" || k === "feedback" ? "bg-action" : "bg-fg-3")} />}
                                  label={t(`mem.kinds.${k}`)}
                                  count={items.length}
                                  hint={t(`mem.kinds.${k}`)}
                                  onToggle={() => props.onToggle(kkey, !kopen)}
                                />
                                {kopen && (
                                  <Branch depth={2}>
                                    {[...items]
                                      .sort((a, b) => b.occurredOn.localeCompare(a.occurredOn) || b.updatedAt - a.updatedAt)
                                      .map((m) => (
                                        <Leaf key={m.memoryId} m={m} props={props} />
                                      ))}
                                  </Branch>
                                )}
                              </div>
                            );
                          })}
                        </Branch>
                      )}
                    </div>
                  );
                })}
              </Branch>
            )}
          </div>
        );
      })}
    </div>
  );
}

function Leaf({ m, props }: { m: MemoryItem; props: TreeProps }) {
  const { t } = useTranslation();
  const active = m.memoryId === props.selected;
  const inactive = m.status !== "active" || !!m.archivedAt;
  const hint = (
    <span className="flex max-w-[320px] flex-col gap-0.5">
      <span className="font-medium">{m.title}</span>
      {m.description && <span className="opacity-80">{m.description}</span>}
      <span className="opacity-80">
        {[m.occurredOn, importedFrom(m.writer) ? t("mem.import.badge", { source: importedFrom(m.writer) }) : t(`mem.owners.${m.owner}`), agentLabel(m.agent), `${Math.round(m.trust * 100)}%`, m.review === "pending" && m.status === "active" ? t("mem.status.pending") : ""].filter(Boolean).join(" · ")}
      </span>
    </span>
  );
  return (
    <HoverTip content={hint} side="right" variant="card">
      <button
        type="button"
        onClick={() => props.onSelect(m.memoryId)}
        aria-current={active ? "true" : undefined}
        className={cn(rowBase, active && "bg-selected font-medium hover:bg-selected", inactive && "opacity-60")}
        style={{ paddingInlineStart: PAD + 3 * INDENT }}
      >
        <span className="w-4 shrink-0" aria-hidden="true" />
        <span className={cn("min-w-0 flex-1 truncate text-body text-fg-1", inactive && "line-through")}>
          {props.query ? highlightText(m.title, props.query) : m.title}
        </span>
        {importedFrom(m.writer) && <Import className="h-3 w-3 shrink-0 text-stack-text" strokeWidth={1.8} role="img" aria-label={t("mem.import.badge", { source: importedFrom(m.writer) })} />}
        {m.verifyStatus === "fact_mismatch" && <span className="h-2 w-2 shrink-0 rounded-full bg-danger" role="img" aria-label={t("brain.verify.mismatchDot")} />}
        {m.validUntil && <Hourglass className="h-3 w-3 shrink-0 text-fg-3" strokeWidth={1.8} role="img" aria-label={t("eng.act.validUntilValue", { date: m.validUntil })} />}
        <span className="shrink-0 text-caption tabular-nums text-fg-3">{m.occurredOn.slice(5)}</span>
      </button>
    </HoverTip>
  );
}

/** 侧栏主体：加载 / 出错 / 空 / 树 */
export function AllMemorySiderBody({ state, selected, overrides, onToggle, onSelect }: { state: AllMemoriesState; selected: string | null } & Pick<TreeProps, "overrides" | "onToggle" | "onSelect">) {
  const { t } = useTranslation();
  if (state.list.isError) return <p className="px-4 py-6 text-caption text-danger-text">{extractErrorMessage(state.list.error)}</p>;
  if (state.list.isLoading) return <p className="px-4 py-6 text-caption text-fg-2">{t("mnemo.memory.scanning")}</p>;
  if (!state.items.length)
    return (
      <div className="px-4 py-6 text-caption">
        <div className="text-fg-2">{state.query ? t("mnemo.memory.noMatch") : t("mem.page.empty")}</div>
        {!state.query && <div className="mt-1 text-fg-3">{t("mem.page.emptyHint")}</div>}
      </div>
    );
  return <AllMemoryTree items={state.items} query={state.query} selected={selected} overrides={overrides} onToggle={onToggle} onSelect={onSelect} />;
}
