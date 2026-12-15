// 记忆阅读页：顶栏是标题和操作（打开来源会话、在文件夹中显示、复制路径、重新读取），
// 正文上面是记忆的属性（Agent、范围、类型、关键词、更新时间、文件），下面渲染 Markdown；
// Hermes / 千问办公那种用 § 分隔的文件，逐条显示。只读。
import { AlertTriangle, Brain, Copy, FolderOpen, MessagesSquare, RefreshCw } from "lucide-react";
import { useMemo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { formatShortDateTime, shortenHomePath } from "@/components/sessions/utils";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { TopBarTitle } from "@/components/shell/TopBar";
import { HoverTip } from "@/components/ui/hover-tip";
import { sessionsApi, type MemoryFile } from "@/lib/api";
import type { MemoryItem } from "@/lib/api/memories";
import { useMemoryDocument } from "@/lib/query/memory";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { SessionMeta, WorkspaceInfo } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { memoryBucketOf } from "./MemoryTree";

interface Props {
  /** 顶栏标题后的页签（记忆页的 全部记忆 / 原生文件 / 周报） */
  tabs?: React.ReactNode;
  file: MemoryFile;
  workspaces: Record<string, WorkspaceInfo>;
  /** 来源会话（在会话列表里找到时） */
  originSession?: SessionMeta;
  originTitle?: string;
  onOpenSession: (session: SessionMeta) => void;
  onCopy: (text: string, message: string) => void;
  /** 离线实证核对判为「与事实不符」的条目（原文件保持只读） */
  mismatches?: MemoryItem[];
  onOpenMemory?: (id: string) => void;
}

const formatSize = (bytes: number) =>
  bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;

const iconButton =
  "flex h-8 w-8 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50";

export function MemoryReader({ file, workspaces, originSession, originTitle, onOpenSession, onCopy, tabs, mismatches, onOpenMemory }: Props) {
  const { t, i18n } = useTranslation();
  const doc = useMemoryDocument(file.path);
  const bucket = memoryBucketOf(file, workspaces);
  const typeLabel = file.memoryType
    ? i18n.exists(`mnemo.memory.type.${file.memoryType}`)
      ? t(`mnemo.memory.type.${file.memoryType}`)
      : file.memoryType.replace(/_/g, " ")
    : undefined;

  const reload = async () => {
    const result = await doc.refetch();
    if (!result.error) toast.success(t("mnemo.memory.reloaded"));
  };
  const reveal = async () => {
    try {
      await sessionsApi.revealPath(file.path);
    } catch (error) {
      toast.error(extractErrorMessage(error));
    }
  };

  const actions = (
    <>
      {file.originSessionId && (
        <HoverTip content={originSession ? t("mnemo.memory.openOrigin") : t("mnemo.memory.originMissing")}>
          <button
            type="button"
            aria-label={t("mnemo.memory.openOrigin")}
            disabled={!originSession}
            onClick={() => originSession && onOpenSession(originSession)}
            className={iconButton}
          >
            <MessagesSquare className="h-4 w-4" strokeWidth={1.5} />
          </button>
        </HoverTip>
      )}
      <HoverTip content={t("mnemo.memory.reveal")}>
        <button type="button" aria-label={t("mnemo.memory.reveal")} onClick={() => void reveal()} className={iconButton}>
          <FolderOpen className="h-4 w-4" strokeWidth={1.5} />
        </button>
      </HoverTip>
      <HoverTip content={t("mnemo.memory.copyPath")}>
        <button type="button" aria-label={t("mnemo.memory.copyPath")} onClick={() => onCopy(file.path, t("mnemo.memory.pathCopied"))} className={iconButton}>
          <Copy className="h-4 w-4" strokeWidth={1.5} />
        </button>
      </HoverTip>
      <HoverTip content={t("mnemo.memory.reload")}>
        <button type="button" aria-label={t("mnemo.memory.reload")} disabled={doc.isFetching} onClick={() => void reload()} className={iconButton}>
          <RefreshCw className={cn("h-4 w-4", doc.isFetching && "animate-spin")} strokeWidth={1.5} />
        </button>
      </HoverTip>
    </>
  );

  const facts: { label: string; value: ReactNode }[] = [
    {
      label: t("mnemo.memory.facts.agent"),
      value: (
        <span className="flex items-center gap-1.5">
          <AppGlyph app={file.providerId} size={14} badgeClassName="bg-app" />
          {APP_DISPLAY_NAME[file.providerId]}
        </span>
      ),
    },
    {
      label: t("mnemo.memory.facts.scope"),
      value: (
        <span className="min-w-0">
          {bucket.label}
          {!bucket.global && bucket.hint && bucket.hint !== bucket.label && (
            <span className="ms-2 break-all font-mono text-caption text-fg-3">{shortenHomePath(bucket.hint)}</span>
          )}
        </span>
      ),
    },
    {
      label: t("mnemo.memory.facts.type"),
      value: [t(`mnemo.memory.kind.${file.kind}`), typeLabel].filter(Boolean).join(" · "),
    },
  ];
  if (file.keywords?.length)
    facts.push({
      label: t("mnemo.memory.facts.keywords"),
      value: (
        <span className="flex flex-wrap gap-1">
          {file.keywords.map((k) => (
            <span key={k} className="rounded-full border border-border bg-subtle px-2 text-caption text-fg-2">
              {k}
            </span>
          ))}
        </span>
      ),
    });
  if (file.modifiedAt) facts.push({ label: t("mnemo.memory.facts.updated"), value: formatShortDateTime(file.modifiedAt) });
  if (file.entryCount !== undefined) facts.push({ label: t("mnemo.memory.facts.entries"), value: t("mnemo.memory.entryCount", { count: file.entryCount }) });
  if (file.originSessionId)
    facts.push({
      label: t("mnemo.memory.facts.origin"),
      value: originSession ? (
        <button type="button" onClick={() => onOpenSession(originSession)} className="min-w-0 truncate text-start font-medium text-fg-1 underline-offset-2 hover:underline">
          {originTitle ?? file.originSessionId}
        </button>
      ) : (
        <span className="text-fg-3">
          <span className="font-mono">{file.originSessionId.slice(0, 8)}</span> · {t("mnemo.memory.originMissing")}
        </span>
      ),
    });
  facts.push({
    label: t("mnemo.memory.facts.path"),
    value: (
      <span className="break-all font-mono text-caption text-fg-2" title={file.path}>
        {shortenHomePath(file.path)} · {formatSize(file.size)}
      </span>
    ),
  });

  return (
    <>
      <TopBarTitle icon={<Brain className="h-4 w-4" strokeWidth={1.6} />} title={t("mnemo.memory.title")} tabs={tabs} actions={actions} />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <article className="mx-auto flex w-full max-w-[880px] flex-col gap-5 px-8 pb-12 pt-6">
          <header className="flex flex-col gap-1.5">
            <h1 className="text-title font-semibold text-fg-1 [overflow-wrap:anywhere]">{file.title}</h1>
            {file.description && <p className="text-body text-fg-2">{file.description}</p>}
          </header>
          {!!mismatches?.length && <MismatchBanner items={mismatches} onOpen={onOpenMemory} />}
          <dl className="grid grid-cols-[88px_minmax(0,1fr)] gap-x-4 gap-y-2 rounded-panel border border-border bg-subtle px-4 py-3 text-body">
            {facts.map((f) => (
              <div key={f.label} className="contents">
                <dt className="text-caption leading-6 text-fg-3">{f.label}</dt>
                <dd className="flex min-w-0 items-center leading-6 text-fg-1">{f.value}</dd>
              </div>
            ))}
          </dl>
          <MemoryBody doc={doc} projectDir={file.projectDir} />
        </article>
      </div>
    </>
  );
}

/** 原生文件阅读页顶部的离线实证横幅，展开列出不符段落与反证 */
function MismatchBanner({ items, onOpen }: { items: MemoryItem[]; onOpen?: (id: string) => void }) {
  const { t } = useTranslation();
  return (
    <details open className="rounded-panel bg-danger-soft px-4 py-3 text-danger-text">
      <summary className="flex cursor-pointer select-none items-center gap-2 text-body font-medium">
        <AlertTriangle className="h-4 w-4 shrink-0" />
        <span className="flex-1">{t("brain.verify.nativeBanner")}</span>
        <span className="text-caption tabular-nums">{t("brain.verify.nativeBannerCount", { count: items.length })}</span>
      </summary>
      <ul className="m-0 mt-2 flex list-none flex-col gap-2 p-0">
        {items.map((m) => (
          <li key={m.memoryId} className="rounded-control bg-surface/80 px-3 py-2 text-fg-1">
            <div className="text-body font-medium">{m.title}</div>
            {m.verifyNote && <div className="mt-0.5 whitespace-pre-wrap text-caption text-fg-2">{m.verifyNote}</div>}
            <div className="mt-1 flex flex-wrap items-center gap-2 text-caption text-fg-3">
              {m.verifiedAt && <span>{t("brain.verify.at", { time: new Date(m.verifiedAt).toLocaleString() })}</span>}
              {m.verifiedByDreamId && <span className="font-mono">{m.verifiedByDreamId}</span>}
              {onOpen && (
                <button type="button" className="text-action-text hover:underline" onClick={() => onOpen(m.memoryId)}>
                  {t("brain.verify.openMemory")}
                </button>
              )}
            </div>
          </li>
        ))}
      </ul>
    </details>
  );
}

function MemoryBody({ doc, projectDir }: { doc: ReturnType<typeof useMemoryDocument>; projectDir?: string }) {
  const { t } = useTranslation();
  const data = doc.data;
  const extra = useMemo(() => data?.frontmatter.filter((f) => f.value) ?? [], [data]);
  if (doc.isLoading) return <p className="text-body text-fg-3">{t("mnemo.memory.loading")}</p>;
  if (doc.isError) return <p className="text-body text-danger-text">{t("mnemo.memory.loadFailed", { error: extractErrorMessage(doc.error) })}</p>;
  if (!data) return null;
  return (
    <div className="flex flex-col gap-4">
      {data.truncated && (
        <p className="rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2">{t("mnemo.memory.truncated")}</p>
      )}
      {data.entries.length ? (
        <ol className="flex flex-col gap-3">
          {data.entries.map((entry, i) => (
            <li key={i} className="rounded-panel border border-border bg-surface px-4 py-3">
              <div className="mb-1.5 text-caption text-fg-3">{t("mnemo.memory.entry", { n: i + 1 })}</div>
              <SessionMarkdown content={entry} projectDir={projectDir} />
            </li>
          ))}
        </ol>
      ) : data.body.trim() ? (
        <SessionMarkdown content={data.body} projectDir={projectDir} />
      ) : (
        <p className="text-body text-fg-3">{t("mnemo.memory.emptyFile")}</p>
      )}
      {extra.length > 0 && (
        <details className="group rounded-panel border border-border px-4 py-2 text-caption">
          <summary className="cursor-pointer select-none text-fg-2 hover:text-fg-1">{t("mnemo.memory.frontmatter")}</summary>
          <dl className="mt-2 grid grid-cols-[minmax(80px,max-content)_minmax(0,1fr)] gap-x-4 gap-y-1 pb-1">
            {extra.map((f) => (
              <div key={f.key} className="contents">
                <dt className="font-mono text-fg-3">{f.key}</dt>
                <dd className="break-all font-mono text-fg-2">{f.value}</dd>
              </div>
            ))}
          </dl>
        </details>
      )}
    </div>
  );
}
