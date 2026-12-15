// 设置 → Vault 与空间：
//   Vault 目录 —— 默认 ~/.mnemo/vault，可换到任意目录（例如 Obsidian 库里的子目录）；换位置时把旧目录里没有的文件复制过去
//   双向同步 —— 文件监听状态、最近的外部改动、手动全量重扫
//   空间 —— Project → Space 两级作用域：改名、说明、包含的项目目录；合并、删除
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FolderOpen, GitMerge, Loader2, Pencil, Plus, RefreshCw, Trash2, Undo2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Pill, fmtTime } from "@/components/brain/common";
import { SettingsBlock, SettingsCard, SettingsRow } from "@/components/settings/SettingsLayout";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input, fieldClass } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { sessionsApi, settingsApi } from "@/lib/api";
import { brainApi, type SpaceOverview } from "@/lib/api/brain";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export function VaultSettings() {
  const { t } = useTranslation();
  const k = "brain.vault";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "vault"], queryFn: brainApi.vault, refetchInterval: 10_000 });
  const [busy, setBusy] = useState<string | null>(null);
  const [target, setTarget] = useState<string | null | undefined>(undefined);
  const v = q.data;
  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(null);
      void queryClient.invalidateQueries({ queryKey: ["brain"] });
    }
  };
  const browse = async () => {
    const dir = await settingsApi.pickDirectory(v?.root).catch(() => null);
    if (dir && dir !== v?.root) setTarget(dir);
  };
  return (
    <>
      <SettingsBlock title={t(`${k}.title`)}>
        <p className="-mt-1 text-caption text-fg-2">{t(`${k}.desc`)}</p>
        {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
        {v && (
          <SettingsCard>
            <SettingsRow
              label={t(`${k}.root`)}
              description={
                <span className="flex flex-col gap-0.5">
                  <span className="break-all font-mono text-fg-1">{v.root}</span>
                  <span>{v.custom ? t(`${k}.custom`) : t(`${k}.default`)}</span>
                </span>
              }
              control={
                <>
                  <HoverTip content={t(`${k}.reveal`)}>
                    <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.reveal`)} onClick={() => void sessionsApi.revealPath(v.root).catch((e) => toast.error(extractErrorMessage(e)))}>
                      <FolderOpen className="h-3.5 w-3.5" />
                    </Button>
                  </HoverTip>
                  <Button size="compact" variant="neutral" disabled={!!busy} onClick={() => void browse()}>
                    {t(`${k}.change`)}
                  </Button>
                  {v.custom && (
                    <HoverTip content={t(`${k}.reset`)}>
                      <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.reset`)} disabled={!!busy} onClick={() => setTarget(null)}>
                        <Undo2 className="h-3.5 w-3.5" />
                      </Button>
                    </HoverTip>
                  )}
                </>
              }
            />
            <SettingsRow
              label={t(`${k}.watch`)}
              description={
                v.watch.watching ? (
                  <span className="flex items-center gap-1.5">
                    <Pill tone="success">{t(`${k}.watching`)}</Pill>
                    {t(`${k}.watchingBody`)}
                  </span>
                ) : (
                  <span className="text-danger-text">{v.watch.error ?? t(`${k}.notWatching`)}</span>
                )
              }
              control={
                <Button size="compact" variant="neutral" disabled={busy === "rescan"} onClick={() => void run("rescan", async () => {
                  const r = await brainApi.rescanVault();
                  toast.success(t(`${k}.rescanned`, { count: r.changed.length }));
                })}>
                  {busy === "rescan" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
                  {t(`${k}.rescan`)}
                </Button>
              }
            />
            {!!v.watch.recent?.length && (
              <SettingsRow label={t(`${k}.recent`)}>
                <ul className="m-0 flex list-none flex-col gap-1 p-0">
                  {v.watch.recent.slice(0, 8).map((r, i) => (
                    <li key={i} className="flex gap-2 text-caption">
                      <span className="w-[136px] shrink-0 tabular-nums text-fg-3">{fmtTime(r.at)}</span>
                      <span className="min-w-0 flex-1 truncate font-mono text-fg-2" title={r.path}>{r.path}</span>
                      <span className="shrink-0 text-fg-3">{r.message}</span>
                    </li>
                  ))}
                </ul>
              </SettingsRow>
            )}
          </SettingsCard>
        )}
        <Notice tone="neutral" title={t(`${k}.layoutTitle`)}>
          <span className="font-mono">daily/ · spaces/&lt;space&gt;/wiki/ · spaces/&lt;space&gt;/MEMORY.md · profile/ · rules/spaces/</span>
        </Notice>
      </SettingsBlock>
      <SpacesBlock />
      <ConfirmDialog
        isOpen={target !== undefined}
        variant="info"
        title={t(`${k}.relocateTitle`)}
        message={target === null ? t(`${k}.resetBody`, { dir: v?.default ?? "" }) : t(`${k}.relocateBody`, { dir: target ?? "" })}
        confirmText={t(`${k}.relocateOk`)}
        pending={busy === "relocate"}
        onConfirm={() => {
          const dir = target ?? null;
          setTarget(undefined);
          void run("relocate", async () => {
            const r = await brainApi.relocateVault(dir);
            toast.success(t(`${k}.relocated`, { dir: r.root, count: r.copied }));
          });
        }}
        onCancel={() => setTarget(undefined)}
      />
    </>
  );
}

function SpacesBlock() {
  const { t } = useTranslation();
  const k = "brain.spaces";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "spaces"], queryFn: brainApi.spaces });
  const [edit, setEdit] = useState<SpaceOverview | "new" | null>(null);
  const [merge, setMerge] = useState<SpaceOverview | null>(null);
  const [del, setDel] = useState<SpaceOverview | null>(null);
  const reload = () => {
    void queryClient.invalidateQueries({ queryKey: ["brain"] });
    void queryClient.invalidateQueries({ queryKey: ["memory"] });
  };
  return (
    <SettingsBlock
      title={t(`${k}.title`)}
      actions={
        <Button size="compact" variant="neutral" onClick={() => setEdit("new")}>
          <Plus className="h-3.5 w-3.5" />
          {t(`${k}.new`)}
        </Button>
      }
    >
      <p className="-mt-1 text-caption text-fg-2">{t(`${k}.desc`)}</p>
      {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
      <SettingsCard>
        {q.isLoading && <Loader2 className="mx-auto my-4 h-4 w-4 animate-spin text-fg-3" />}
        {q.data?.length === 0 && <div className="px-4 py-4 text-caption text-fg-3">{t(`${k}.empty`)}</div>}
        {q.data?.map((s) => (
          <SettingsRow
            key={s.spaceId}
            label={
              <span className="flex items-center gap-2">
                {s.name}
                <span className="font-mono text-[11px] font-normal text-fg-3">{s.spaceId}</span>
              </span>
            }
            description={
              <span className="flex flex-col gap-0.5">
                {s.description && <span>{s.description}</span>}
                <span>{t(`${k}.counts`, { memories: s.memories, wiki: s.wikiPages, dirs: s.projectDirs.length })}</span>
                {s.projectDirs.slice(0, 3).map((d) => (
                  <span key={d} className="break-all font-mono">{d}</span>
                ))}
                {s.projectDirs.length > 3 && <span>+{s.projectDirs.length - 3}</span>}
              </span>
            }
            control={
              <>
                <HoverTip content={t(`${k}.edit`)}>
                  <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.edit`)} onClick={() => setEdit(s)}>
                    <Pencil className="h-3.5 w-3.5" />
                  </Button>
                </HoverTip>
                <HoverTip content={t(`${k}.merge`)}>
                  <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.merge`)} disabled={(q.data?.length ?? 0) < 2} onClick={() => setMerge(s)}>
                    <GitMerge className="h-3.5 w-3.5" />
                  </Button>
                </HoverTip>
                <HoverTip content={t(`${k}.delete`)}>
                  <Button size="icon-compact" variant="ghost" aria-label={t(`${k}.delete`)} onClick={() => setDel(s)}>
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                </HoverTip>
              </>
            }
          />
        ))}
      </SettingsCard>
      {edit && <SpaceDialog space={edit === "new" ? null : edit} onClose={() => setEdit(null)} onSaved={reload} />}
      {merge && <MergeDialog from={merge} spaces={q.data ?? []} onClose={() => setMerge(null)} onDone={reload} />}
      <ConfirmDialog
        isOpen={!!del}
        title={t(`${k}.deleteTitle`)}
        message={t(`${k}.deleteBody`, { name: del?.name ?? "", memories: del?.memories ?? 0, wiki: del?.wikiPages ?? 0 })}
        confirmText={t(`${k}.delete`)}
        onConfirm={() => {
          const s = del!;
          setDel(null);
          brainApi
            .deleteSpace(s.spaceId)
            .then(() => {
              toast.success(t(`${k}.deleted`));
              reload();
            })
            .catch((e) => toast.error(extractErrorMessage(e)));
        }}
        onCancel={() => setDel(null)}
      />
    </SettingsBlock>
  );
}

function SpaceDialog({ space, onClose, onSaved }: { space: SpaceOverview | null; onClose: () => void; onSaved: () => void }) {
  const { t } = useTranslation();
  const k = "brain.spaces";
  const [name, setName] = useState(space?.name ?? "");
  const [desc, setDesc] = useState(space?.description ?? "");
  const [dirs, setDirs] = useState((space?.projectDirs ?? []).join("\n"));
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    try {
      const list = dirs.split("\n").map((d) => d.trim()).filter(Boolean);
      await brainApi.saveSpace(space?.spaceId ?? null, name.trim(), desc.trim() || null, list);
      toast.success(t(`${k}.saved`));
      onSaved();
      onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const addDir = async () => {
    const d = await settingsApi.pickDirectory().catch(() => null);
    if (d) setDirs((x) => (x.trim() ? `${x.trim()}\n${d}` : d));
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[520px]">
        <DialogHeader>
          <DialogTitle>{space ? t(`${k}.edit`) : t(`${k}.new`)}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-6 py-2">
          <label className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-fg-2">{t(`${k}.name`)}</span>
            <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-fg-2">{t(`${k}.description`)}</span>
            <Input value={desc} onChange={(e) => setDesc(e.target.value)} />
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="flex items-center gap-2 text-caption font-medium text-fg-2">
              <span className="flex-1">{t(`${k}.dirs`)}</span>
              <button type="button" className="text-action-text hover:underline" onClick={() => void addDir()}>
                {t(`${k}.addDir`)}
              </button>
            </span>
            <textarea rows={5} value={dirs} onChange={(e) => setDirs(e.target.value)} className={cn(fieldClass, "resize-y py-1.5 font-mono text-[12px]")} placeholder="/Users/me/projects/app" />
            <span className="text-caption text-fg-3">{t(`${k}.dirsHint`)}</span>
          </label>
        </div>
        <DialogFooter>
          <Button size="compact" variant="neutral" onClick={onClose}>
            {t("mem.models.cancel")}
          </Button>
          <Button size="compact" variant="solid" disabled={busy || !name.trim()} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.save`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function MergeDialog({ from, spaces, onClose, onDone }: { from: SpaceOverview; spaces: SpaceOverview[]; onClose: () => void; onDone: () => void }) {
  const { t } = useTranslation();
  const k = "brain.spaces";
  const others = spaces.filter((s) => s.spaceId !== from.spaceId);
  const [into, setInto] = useState(others[0]?.spaceId ?? "");
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    try {
      await brainApi.mergeSpace(from.spaceId, into);
      toast.success(t(`${k}.merged`));
      onDone();
      onClose();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[440px]">
        <DialogHeader>
          <DialogTitle>{t(`${k}.mergeTitle`, { name: from.name })}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-6 py-2">
          <p className="m-0 text-body text-fg-2">{t(`${k}.mergeBody`, { memories: from.memories, wiki: from.wikiPages })}</p>
          <Select value={into} onValueChange={setInto}>
            <SelectTrigger aria-label={t(`${k}.mergeInto`)}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {others.map((s) => (
                <SelectItem key={s.spaceId} value={s.spaceId}>
                  {s.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <DialogFooter>
          <Button size="compact" variant="neutral" onClick={onClose}>
            {t("mem.models.cancel")}
          </Button>
          <Button size="compact" variant="solid" disabled={busy || !into} onClick={() => void submit()}>
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.merge`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
