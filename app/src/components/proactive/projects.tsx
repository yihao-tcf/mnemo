// 按项目（工作区 / 文件夹）区分：主动页的筛选与分组、首页每条的项目标签。
// 归属由后端算（memory/proactive.rs 的 Places）：有空间按空间（同一工作区的几个目录算一个），没有按目录；
// 都没有的 key 是空串，显示成「不属于某个项目」。
import { FolderOpen } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { cn } from "@/lib/utils";

export const ALL = "__all__";
const NONE = "__none__";
const STORE_KEY = "mnemo.proactive.project";

export interface ProjectOption {
  key: string;
  label: string;
  count: number;
}

/** 从各处的条目里收集项目：按条数排，「不属于某个项目」放最后 */
export function collectProjects(entries: { key?: string | null; label?: string | null; weight?: number }[]): ProjectOption[] {
  const map = new Map<string, ProjectOption>();
  for (const e of entries) {
    const key = e.key ?? "";
    const cur = map.get(key) ?? { key, label: e.label || "", count: 0 };
    cur.count += e.weight ?? 1;
    if (!cur.label && e.label) cur.label = e.label;
    map.set(key, cur);
  }
  return [...map.values()].sort((a, b) => Number(a.key === "") - Number(b.key === "") || b.count - a.count || a.label.localeCompare(b.label));
}

/** 选中的项目（记在本机，下次打开还在）；选中的项目没有条目了就回到全部 */
export function useProjectFilter(options: ProjectOption[], ready: boolean) {
  const [value, setValue] = useState<string>(() => localStorage.getItem(STORE_KEY) ?? ALL);
  useEffect(() => {
    if (ready && value !== ALL && !options.some((o) => o.key === value)) setValue(ALL);
  }, [ready, options, value]);
  const set = (v: string) => {
    setValue(v);
    localStorage.setItem(STORE_KEY, v);
  };
  return [value, set] as const;
}

export const matchProject = (sel: string, key?: string | null) => sel === ALL || (key ?? "") === sel;

export function useProjectLabel() {
  const { t } = useTranslation();
  return (label?: string | null) => label || t("pro.project.none");
}

export function ProjectSelect({ options, value, onChange }: { options: ProjectOption[]; value: string; onChange: (v: string) => void }) {
  const { t } = useTranslation();
  const label = useProjectLabel();
  const toUi = (k: string) => (k === "" ? NONE : k);
  const fromUi = (k: string) => (k === NONE ? "" : k);
  return (
    <Select value={value === ALL ? ALL : toUi(value)} onValueChange={(v) => onChange(v === ALL ? ALL : fromUi(v))}>
      <SelectTrigger className="mb-1 h-7 w-[200px] text-[12.5px]" aria-label={t("pro.project.filter")}>
        <span className="flex min-w-0 items-center gap-1.5">
          <FolderOpen className="h-3.5 w-3.5 shrink-0 text-fg-3" />
          <SelectValue />
        </span>
      </SelectTrigger>
      <SelectContent align="end">
        <SelectItem value={ALL}>{t("pro.project.all")}</SelectItem>
        {options.map((o) => (
          <SelectItem key={o.key || NONE} value={toUi(o.key)}>
            <span className="flex items-center gap-2">
              <span className="truncate">{label(o.label)}</span>
              <span className="text-[11px] tabular-nums text-fg-3">{o.count}</span>
            </span>
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/** 项目小标签（首页每条、分组标题旁） */
export function ProjectTag({ label, className }: { label?: string | null; className?: string }) {
  const name = useProjectLabel()(label);
  return (
    <span className={cn("inline-flex h-5 max-w-[160px] shrink-0 items-center gap-1 rounded-[6px] bg-subtle px-1.5 text-[11.5px] text-fg-2", className)} title={name}>
      <FolderOpen className="h-3 w-3 shrink-0 text-fg-3" />
      <span className="truncate">{name}</span>
    </span>
  );
}

/**
 * 「全部」时按项目分段：每段一个标题（项目名 + 条数），段的顺序跟筛选里的一样；
 * 只有一个项目（或已经筛了某个项目）就不分段，直接渲染。
 */
export function ProjectSections<T>({ items, keyOf, order, render, className }: { items: T[]; keyOf: (x: T) => string | null | undefined; order: ProjectOption[]; render: (list: T[]) => ReactNode; className?: string }) {
  const label = useProjectLabel();
  const groups = new Map<string, T[]>();
  for (const x of items) {
    const k = keyOf(x) ?? "";
    groups.set(k, [...(groups.get(k) ?? []), x]);
  }
  if (groups.size <= 1) return <>{render(items)}</>;
  const rank = (k: string) => {
    const i = order.findIndex((o) => o.key === k);
    return i < 0 ? order.length : i;
  };
  const keys = [...groups.keys()].sort((a, b) => rank(a) - rank(b));
  return (
    <div className={cn("flex flex-col gap-5", className)}>
      {keys.map((k) => (
        <section key={k || NONE} className="flex flex-col gap-2" aria-label={label(order.find((o) => o.key === k)?.label)}>
          <h3 className="m-0 flex items-center gap-1.5 border-b border-border pb-1.5 text-[12.5px] font-semibold text-fg-1">
            <FolderOpen className="h-3.5 w-3.5 text-fg-3" />
            {label(order.find((o) => o.key === k)?.label)}
            <span className="text-[11px] font-normal tabular-nums text-fg-3">{groups.get(k)!.length}</span>
          </h3>
          {render(groups.get(k)!)}
        </section>
      ))}
    </div>
  );
}
