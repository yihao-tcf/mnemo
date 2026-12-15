// 左侧会话树：Agent → 项目（空间图标）→ 工作目录（文件夹图标，项目下有多个时才出现）→ 会话 → 子 Agent。
// 每层缩进一级、单行显示，鼠标悬停展示完整内容。
// 默认全部收起，只显示到 Agent 这一层；用户展开过的节点记在 overrides 里，「全部收起」即清空它。
import { Box, ChevronRight, Folder, Plug } from "lucide-react";
import { memo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";
import type { SessionMeta, WorkspaceInfo } from "@/types";
import { formatShortDateTime, getSessionKey, highlightText, SESSION_APP_IDS, sessionAppOf } from "./utils";

export type GroupMode = "project" | "workspace";

/** 父子关系用的标识：Agent + 会话 ID（不带源文件路径，父会话那边不知道子会话的路径） */
export const identityOf = (session: SessionMeta) => `${session.providerId}:${session.sessionId}`;
export const parentKeyOf = (session: SessionMeta) =>
  session.parentSessionId ? `${session.providerId}:${session.parentSessionId}` : undefined;

/** 会话标题：自带标题 → 摘要 → 子 Agent 角色 → 会话 ID 前 8 位 */
export function treeTitle(session: SessionMeta): string {
  const raw = (session.title || session.summary || "").trim().split("\n")[0];
  if (raw) return raw;
  if (session.relation === "subagent") return session.agentRole ?? session.sessionId.slice(0, 8);
  return session.sessionId.slice(0, 8);
}

/** 没有工作目录的会话归到同一组（显示名随语言） */
const UNKNOWN_DIR = "\u0000unknown-dir";
const unknownLabel = () => i18n.t("mnemo.unknownDir");
const dirName = (dir: string) => dir.split(/[\\/]/).filter(Boolean).pop() || dir;

/** 会话所在的项目与工作目录 */
export function locate(session: SessionMeta, workspaces: Record<string, WorkspaceInfo>) {
  const dir = session.projectDir ?? "";
  const info = dir ? workspaces[dir] : undefined;
  return {
    projectId: info?.projectId ?? (dir || UNKNOWN_DIR),
    projectName: info?.projectName ?? (dir ? dirName(dir) : unknownLabel()),
    projectHint: info?.repository ?? dir,
    dir: dir || UNKNOWN_DIR,
    dirLabel: dir || unknownLabel(),
    dirName: info?.workspaceName ?? (dir ? dirName(dir) : unknownLabel()),
    worktree: info?.basis === "worktree",
  };
}

interface Props {
  sessions: SessionMeta[];
  workspaces: Record<string, WorkspaceInfo>;
  agent: string;
  group: GroupMode;
  query: string;
  selected?: string;
  /** 用户手动展开 / 收起过的节点；没动过的按默认规则 */
  overrides: Map<string, boolean>;
  onToggle: (key: string, open: boolean) => void;
  onSelect: (key: string) => void;
  /** 自定义来源 / 钩子回写的 provider id → 显示名（不在 SESSION_APP_IDS 里的来源） */
  extraNames?: Record<string, string>;
}

/** 搜索时全部展开；否则用户操作过的按用户的，没操作过的按默认 */
const isOpen = (props: Props, key: string, fallback: boolean) =>
  props.query ? true : (props.overrides.get(key) ?? fallback);

/** 每层缩进 = 展开箭头 16 + 间距 6：子项的文字正好对齐父项的图标，不会比父项靠左 */
export const INDENT = 22;
export const PAD = 6;

/** 子级容器：左侧一条细竖线对准父项的展开箭头，看得出层级 */
export function Branch({ depth, children }: { depth: number; children: ReactNode }) {
  return (
    <div className="relative flex flex-col gap-px">
      <span
        aria-hidden="true"
        className="pointer-events-none absolute bottom-1 top-0 w-px bg-border"
        style={{ left: PAD + depth * INDENT + 7.5 }}
      />
      {children}
    </div>
  );
}
export const rowBase =
  "group flex h-7 w-full min-w-0 items-center gap-1.5 rounded-control pe-2 text-start transition-colors hover:bg-subtle";

export function Chevron({ open, onClick, label }: { open: boolean; onClick?: () => void; label?: string }) {
  const icon = (
    <ChevronRight
      aria-hidden="true"
      strokeWidth={2}
      className={cn("h-3 w-3 text-fg-3 transition-transform duration-150", open && "rotate-90")}
    />
  );
  if (!onClick) return <span className="flex h-4 w-4 shrink-0 items-center justify-center">{icon}</span>;
  return (
    <span
      role="button"
      tabIndex={-1}
      aria-label={label}
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      className="flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] hover:bg-selected"
    >
      {icon}
    </span>
  );
}

/** 一个可折叠的分组行（Agent / 项目 / 工作目录） */
export function GroupRow({
  depth,
  open,
  icon,
  label,
  count,
  hint,
  strong,
  onToggle,
}: {
  depth: number;
  open: boolean;
  icon: ReactNode;
  label: string;
  count: number;
  hint: ReactNode;
  strong?: boolean;
  onToggle: () => void;
}) {
  return (
    <HoverTip content={hint} side="right" variant="card">
      <button
        type="button"
        aria-expanded={open}
        onClick={onToggle}
        className={rowBase}
        style={{ paddingInlineStart: PAD + depth * INDENT }}
      >
        <Chevron open={open} />
        <span className="flex h-4 w-4 shrink-0 items-center justify-center text-fg-2">{icon}</span>
        <span className={cn("min-w-0 flex-1 truncate text-body", strong ? "font-semibold text-fg-1" : "text-fg-1")}>
          {label}
        </span>
        <span className="shrink-0 text-caption tabular-nums text-fg-3">{count}</span>
      </button>
    </HoverTip>
  );
}

export const SessionTree = memo(function SessionTree(props: Props) {
  // 订阅语言切换（下面的辅助函数直接用 i18n.t）
  useTranslation();
  const { sessions, agent } = props;
  if (agent !== "all") return <div className="flex flex-col gap-px px-2 pb-3">{renderProjects(props, sessions, "", 0)}</div>;
  // 不在内置列表里的来源（自定义来源、钩子回写）排在内置 Agent 后面，各自一组
  const known = new Set<string>(SESSION_APP_IDS);
  const extras = [...new Set(sessions.map(sessionAppOf).filter((id) => !known.has(id)))].sort();
  return (
    <div className="flex flex-col gap-px px-2 pb-3">
      {SESSION_APP_IDS.map((app) => {
        const list = sessions.filter((s) => sessionAppOf(s) === app);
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
              hint={`${APP_DISPLAY_NAME[app]} · ${i18n.t("mnemo.sessionCount", { count: list.length })}`}
              onToggle={() => props.onToggle(key, !open)}
            />
            {open && <Branch depth={0}>{renderProjects(props, list, app + ":", 1)}</Branch>}
          </div>
        );
      })}
      {extras.map((app) => {
        const list = sessions.filter((s) => sessionAppOf(s) === app);
        const key = `agent:${app}`;
        const open = isOpen(props, key, false);
        // 自定义来源的会话 origin 是 `custom:<id>`，显示名按 id 查；钩子回写的直接是 Agent id
        const id = app.replace(/^custom:/, "");
        const name = props.extraNames?.[app] ?? props.extraNames?.[id] ?? id;
        return (
          <div key={app} className="flex flex-col gap-px">
            <GroupRow
              depth={0}
              open={open}
              strong
              icon={<Plug className="h-3.5 w-3.5" strokeWidth={1.5} />}
              label={name}
              count={list.length}
              hint={`${name} · ${i18n.t("mnemo.sessionCount", { count: list.length })}`}
              onToggle={() => props.onToggle(key, !open)}
            />
            {open && <Branch depth={0}>{renderProjects(props, list, app + ":", 1)}</Branch>}
          </div>
        );
      })}
    </div>
  );
});

interface Bucket {
  label: string;
  hint: string;
  sessions: SessionMeta[];
  latest: number;
}

function bucketize(list: SessionMeta[], keyOf: (s: SessionMeta) => { id: string; label: string; hint: string }) {
  const map = new Map<string, Bucket>();
  for (const s of list) {
    const { id, label, hint } = keyOf(s);
    const b = map.get(id) ?? { label, hint, sessions: [], latest: 0 };
    b.sessions.push(s);
    b.latest = Math.max(b.latest, s.lastActiveAt ?? s.createdAt ?? 0);
    map.set(id, b);
  }
  // 最近活跃的在前
  return [...map.entries()].sort((a, b) => b[1].latest - a[1].latest);
}

/** 第一层分组：项目模式按项目（空间图标），工作目录模式按目录（文件夹图标） */
function renderProjects(props: Props, list: SessionMeta[], prefix: string, depth: number) {
  const byProject = props.group === "project";
  return bucketize(list, (s) => {
    const loc = locate(s, props.workspaces);
    return byProject
      ? { id: loc.projectId, label: loc.projectName, hint: loc.projectHint }
      : { id: loc.dir, label: loc.dirName, hint: loc.dirLabel };
  }).map(([id, bucket]) => {
    const key = `group:${prefix}${id}`;
    const open = isOpen(props, key, false);
    // 项目下有多个工作目录（如 git worktree）时再分一层文件夹
    const dirs = byProject ? bucketize(bucket.sessions, (s) => {
      const loc = locate(s, props.workspaces);
      return { id: loc.dir, label: loc.dirName, hint: loc.dirLabel };
    }) : [];
    return (
      <div key={key} className="flex flex-col gap-px">
        <GroupRow
          depth={depth}
          open={open}
          icon={byProject ? <Box className="h-3.5 w-3.5" strokeWidth={1.6} /> : <Folder className="h-3.5 w-3.5" strokeWidth={1.6} />}
          label={bucket.label}
          count={bucket.sessions.length}
          hint={
            <span className="flex flex-col gap-0.5">
              <span className="font-medium">{bucket.label}</span>
              {bucket.hint && <span className="break-all opacity-80">{bucket.hint}</span>}
              <span className="opacity-80">{i18n.t("mnemo.sessionCount", { count: bucket.sessions.length })}</span>
            </span>
          }
          onToggle={() => props.onToggle(key, !open)}
        />
        {open && (
          <Branch depth={depth}>
          {dirs.length > 1
            ? dirs.map(([dirId, dir]) => {
                const dirKey = `${key}/dir:${dirId}`;
                const dirOpen = isOpen(props, dirKey, false);
                return (
                  <div key={dirKey} className="flex flex-col gap-px">
                    <GroupRow
                      depth={depth + 1}
                      open={dirOpen}
                      icon={<Folder className="h-3.5 w-3.5" strokeWidth={1.6} />}
                      label={dir.label}
                      count={dir.sessions.length}
                      hint={dir.hint}
                      onToggle={() => props.onToggle(dirKey, !dirOpen)}
                    />
                    {dirOpen && <Branch depth={depth + 1}>{renderSessions(props, dir.sessions, depth + 2)}</Branch>}
                  </div>
                );
              })
            : renderSessions(props, bucket.sessions, depth + 1)}
          </Branch>
        )}
      </div>
    );
  });
}

function renderSessions(props: Props, list: SessionMeta[], depth: number) {
  const ids = new Set(list.map(identityOf));
  const children = new Map<string, SessionMeta[]>();
  for (const s of list) {
    const parent = parentKeyOf(s);
    if (parent && ids.has(parent)) children.set(parent, [...(children.get(parent) ?? []), s]);
  }
  const rows: ReactNode[] = [];
  const shown = new Set<string>();
  // 只沿父子关系递归，访问集保证异常关系不会死循环
  const append = (s: SessionMeta, level: number) => {
    const key = getSessionKey(s);
    if (shown.has(key)) return;
    shown.add(key);
    const kids = children.get(identityOf(s)) ?? [];
    const childKey = `children:${key}`;
    const open = isOpen(props, childKey, false);
    rows.push(
      <SessionRow
        key={key}
        session={s}
        depth={level}
        childCount={kids.length}
        open={open}
        onToggleChildren={() => props.onToggle(childKey, !open)}
        props={props}
      />,
    );
    if (open) kids.forEach((kid) => append(kid, level + 1));
  };
  list.filter((s) => !parentKeyOf(s) || !ids.has(parentKeyOf(s)!)).forEach((s) => append(s, depth));
  return rows;
}

function SessionRow({
  session,
  depth,
  childCount,
  open,
  onToggleChildren,
  props,
}: {
  session: SessionMeta;
  depth: number;
  childCount: number;
  open: boolean;
  onToggleChildren: () => void;
  props: Props;
}) {
  const key = getSessionKey(session);
  const active = key === props.selected;
  const title = treeTitle(session);
  const loc = locate(session, props.workspaces);
  const lastActive = session.lastActiveAt ?? session.createdAt;
  const hint = (
    <span className="flex flex-col gap-0.5">
      <span className="font-medium">{title}</span>
      {session.relation === "subagent" && (
        <span className="opacity-80">
          {session.agentRole ? i18n.t("mnemo.subagentRole", { role: session.agentRole }) : i18n.t("mnemo.subagent")}
        </span>
      )}
      <span className="break-all font-mono text-[11px] leading-4 opacity-80">{loc.dirLabel}</span>
      {lastActive && <span className="opacity-80">{i18n.t("mnemo.lastActive", { time: formatShortDateTime(lastActive) })}</span>}
    </span>
  );
  return (
    <HoverTip content={hint} side="right" variant="card">
      <button
        type="button"
        onClick={() => props.onSelect(key)}
        aria-current={active ? "true" : undefined}
        className={cn(rowBase, active && "bg-selected font-medium hover:bg-selected")}
        style={{ paddingInlineStart: PAD + depth * INDENT }}
      >
        {childCount > 0 ? (
          <Chevron open={open} onClick={onToggleChildren} label={open ? i18n.t("mnemo.collapseChildren") : i18n.t("mnemo.expandChildren")} />
        ) : (
          <span className="w-4 shrink-0" aria-hidden="true" />
        )}
        <span className="min-w-0 flex-1 truncate text-body text-fg-1">
          {props.query ? highlightText(title, props.query) : title}
        </span>
        {childCount > 0 && <span className="shrink-0 text-caption tabular-nums text-fg-3">{childCount}</span>}
      </button>
    </HoverTip>
  );
}
