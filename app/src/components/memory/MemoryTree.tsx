// 左侧记忆树：Agent → 全局 / 项目（空间图标）→ 记忆文件。样式与会话树一致（复用其行组件）。
// 和会话树一样默认全部收起，只显示到最上面一层；用户展开过的节点记在 overrides 里，「全部收起」即清空它。
import { Box, Globe } from "lucide-react";
import { memo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Branch, GroupRow, INDENT, PAD, rowBase } from "@/components/sessions/SessionTree";
import { formatShortDateTime, highlightText } from "@/components/sessions/utils";
import { HoverTip } from "@/components/ui/hover-tip";
import { MEMORY_APP_IDS, type MemoryFile } from "@/lib/api";
import { cn } from "@/lib/utils";
import type { WorkspaceInfo } from "@/types";

interface Props {
  files: MemoryFile[];
  workspaces: Record<string, WorkspaceInfo>;
  agent: string;
  query: string;
  selected?: string;
  overrides: Map<string, boolean>;
  onToggle: (key: string, open: boolean) => void;
  onSelect: (path: string) => void;
  /** 含「与事实不符」条目的原生文件（文件树亮警示点） */
  mismatched?: Set<string>;
}

const isOpen = (props: Props, key: string, fallback: boolean) =>
  props.query ? true : (props.overrides.get(key) ?? fallback);

const dirName = (dir: string) => dir.split(/[\\/]/).filter(Boolean).pop() || dir;

/** 记忆所在的分组：全局（千问办公按档案再分）或项目 */
export function memoryBucketOf(file: MemoryFile, workspaces: Record<string, WorkspaceInfo>) {
  if (file.scope === "global") {
    const global = i18n.t("mnemo.memory.global");
    return {
      id: `global:${file.group ?? ""}`,
      label: file.group ? `${global} · ${file.group}` : global,
      hint: file.group ?? "",
      global: true,
    };
  }
  const dir = file.projectDir;
  const info = dir ? workspaces[dir] : undefined;
  return {
    id: `project:${info?.projectId ?? dir ?? file.projectLabel ?? ""}`,
    label: info?.projectName ?? (dir ? dirName(dir) : (file.projectLabel ?? "")),
    hint: info?.repository ?? dir ?? file.projectLabel ?? "",
    global: false,
  };
}

/** 文件排序：索引在前，其余按更新时间倒序 */
const byIndexThenTime = (a: MemoryFile, b: MemoryFile) =>
  Number(b.kind === "index") - Number(a.kind === "index") || (b.modifiedAt ?? 0) - (a.modifiedAt ?? 0);

export const MemoryTree = memo(function MemoryTree(props: Props) {
  useTranslation();
  const { files, agent } = props;
  if (agent !== "all") return <div className="flex flex-col gap-px px-2 pb-3">{renderBuckets(props, files, "", 0)}</div>;
  return (
    <div className="flex flex-col gap-px px-2 pb-3">
      {MEMORY_APP_IDS.map((app) => {
        const list = files.filter((f) => f.providerId === app);
        if (!list.length) return null;
        const key = `agent:${app}`;
        const open = isOpen(props, key, false);
        return (
          <div key={app} className="flex flex-col gap-px">
            <GroupRow
              depth={0}
              open={open}
              strong
              icon={<AppGlyph app={app} size={14} badgeClassName="bg-sidebar" />}
              label={APP_DISPLAY_NAME[app]}
              count={list.length}
              hint={`${APP_DISPLAY_NAME[app]} · ${i18n.t("mnemo.memory.count", { count: list.length })}`}
              onToggle={() => props.onToggle(key, !open)}
            />
            {open && <Branch depth={0}>{renderBuckets(props, list, `${app}:`, 1)}</Branch>}
          </div>
        );
      })}
    </div>
  );
});

function renderBuckets(props: Props, list: MemoryFile[], prefix: string, depth: number) {
  const map = new Map<string, { label: string; hint: string; global: boolean; files: MemoryFile[]; latest: number }>();
  for (const file of list) {
    const b = memoryBucketOf(file, props.workspaces);
    const entry = map.get(b.id) ?? { ...b, files: [], latest: 0 };
    entry.files.push(file);
    entry.latest = Math.max(entry.latest, file.modifiedAt ?? 0);
    map.set(b.id, entry);
  }
  // 全局在前，项目按最近更新排序
  const buckets = [...map.entries()].sort(
    (a, b) => Number(b[1].global) - Number(a[1].global) || b[1].latest - a[1].latest,
  );
  return buckets.map(([id, bucket]) => {
    const key = `bucket:${prefix}${id}`;
    const open = isOpen(props, key, false);
    return (
      <div key={key} className="flex flex-col gap-px">
        <GroupRow
          depth={depth}
          open={open}
          icon={bucket.global ? <Globe className="h-3.5 w-3.5" strokeWidth={1.6} /> : <Box className="h-3.5 w-3.5" strokeWidth={1.6} />}
          label={bucket.label}
          count={bucket.files.length}
          hint={
            <span className="flex flex-col gap-0.5">
              <span className="font-medium">{bucket.label}</span>
              {bucket.hint && bucket.hint !== bucket.label && <span className="break-all opacity-80">{bucket.hint}</span>}
              <span className="opacity-80">{i18n.t("mnemo.memory.count", { count: bucket.files.length })}</span>
            </span>
          }
          onToggle={() => props.onToggle(key, !open)}
        />
        {open && (
          <Branch depth={depth}>
            {[...bucket.files].sort(byIndexThenTime).map((file) => (
              <MemoryRow key={file.path} file={file} depth={depth + 1} props={props} />
            ))}
          </Branch>
        )}
      </div>
    );
  });
}

function MemoryRow({ file, depth, props }: { file: MemoryFile; depth: number; props: Props }) {
  const active = file.path === props.selected;
  const badge: ReactNode =
    file.kind !== "memory" ? (
      <span className="shrink-0 rounded-[4px] border border-border px-1 text-badge leading-4 text-fg-3">
        {i18n.t(`mnemo.memory.kind.${file.kind}`)}
      </span>
    ) : null;
  const hint = (
    <span className="flex max-w-[320px] flex-col gap-0.5">
      <span className="font-medium">{file.title}</span>
      {file.description && <span className="opacity-80">{file.description}</span>}
      <span className="break-all font-mono text-[11px] leading-4 opacity-80">{file.relPath}</span>
      {file.modifiedAt && <span className="opacity-80">{formatShortDateTime(file.modifiedAt)}</span>}
    </span>
  );
  return (
    <HoverTip content={hint} side="right" variant="card">
      <button
        type="button"
        onClick={() => props.onSelect(file.path)}
        aria-current={active ? "true" : undefined}
        className={cn(rowBase, active && "bg-selected font-medium hover:bg-selected")}
        style={{ paddingInlineStart: PAD + depth * INDENT }}
      >
        <span className="w-4 shrink-0" aria-hidden="true" />
        <span className="min-w-0 flex-1 truncate text-body text-fg-1">
          {props.query ? highlightText(file.title, props.query) : file.title}
        </span>
        {badge}
        {props.mismatched?.has(file.path) && (
          <span className="h-2 w-2 shrink-0 rounded-full bg-danger" role="img" aria-label={i18n.t("brain.verify.mismatchDot")} />
        )}
        {file.entryCount !== undefined && (
          <span className="shrink-0 text-caption tabular-nums text-fg-3">{file.entryCount}</span>
        )}
      </button>
    </HoverTip>
  );
}
