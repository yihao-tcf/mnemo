// 遗忘曲线（08 第八节）的配置：设置 → 记忆 和 Dreaming 中心 → 计划配置 两个入口改的是同一份配置（settings.memory.forgetting）。
// 改参数先「预演」（按界面上还没保存的参数算会归档 / 退役 / 恢复哪些，可以展开名单），确认后才保存。
// 只改「按使用习惯排序」不影响归档，不用预演。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Eye, Loader2, RotateCcw, Save } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { NumberBox } from "@/components/models/ModelSettings";
import { SettingsBlock, SettingsCard, SettingsRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Notice } from "@/components/ui/notice";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { memoriesApi, type ForgettingBrief, type ForgettingPreview, type ForgettingSettings } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";

const DEFAULTS: ForgettingSettings = { enabled: true, decay: 0.5, archiveThreshold: -2, minAgeDays: 30, recallWeight: 0.25, spaceCapEnabled: false, spaceCap: 800, rankByActivation: true };
const DECAYS: [string, number][] = [
  ["slow", 0.3],
  ["normal", 0.5],
  ["fast", 0.7],
];

/** 影响归档的参数（只改排序的不用预演） */
const affectsArchive = (a: ForgettingSettings, b: ForgettingSettings) =>
  a.enabled !== b.enabled || a.decay !== b.decay || a.archiveThreshold !== b.archiveThreshold || a.minAgeDays !== b.minAgeDays || a.recallWeight !== b.recallWeight || a.spaceCapEnabled !== b.spaceCapEnabled || a.spaceCap !== b.spaceCap;

function useForgetting(onSaved?: () => void) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const saved = useMemo(() => ({ ...DEFAULTS, ...(memory?.forgetting ?? {}) }), [memory?.forgetting]);
  const [draft, setDraft] = useState<ForgettingSettings>(saved);
  const [preview, setPreview] = useState<{ cfg: ForgettingSettings; data: ForgettingPreview } | null>(null);
  const [busy, setBusy] = useState<"preview" | "save" | null>(null);
  useEffect(() => setDraft(saved), [saved]);
  const dirty = JSON.stringify(draft) !== JSON.stringify(saved);
  const needPreview = draft.enabled && affectsArchive(draft, saved);
  const previewed = !!preview && JSON.stringify(preview.cfg) === JSON.stringify(draft);
  const set = (patch: Partial<ForgettingSettings>) => setDraft((d) => ({ ...d, ...patch }));
  const runPreview = async () => {
    setBusy("preview");
    try {
      setPreview({ cfg: draft, data: await memoriesApi.forgettingPreview(draft) });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const save = async () => {
    setBusy("save");
    try {
      await update({ forgetting: draft });
      toast.success(t("eng.forget.saved"));
      setPreview(null);
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      onSaved?.();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  return { draft, set, dirty, needPreview, previewed, preview: previewed ? preview!.data : null, busy, runPreview, save, reset: () => (setDraft(saved), setPreview(null)) };
}

type Forgetting = ReturnType<typeof useForgetting>;

/** 现在的分档和已归档数量 */
function StatusLine() {
  const { t } = useTranslation();
  const k = "eng.forget";
  const st = useQuery({ queryKey: ["memory", "forgetting"], queryFn: memoriesApi.forgettingStatus });
  const hy = useQuery({ queryKey: ["memory", "hygiene"], queryFn: memoriesApi.hygieneStatus });
  if (!st.data) return null;
  const daily = hy.data?.last?.forgetting;
  return (
    <span className="flex flex-col gap-0.5">
      <span>{t(`${k}.tiers`, st.data.tiers)}</span>
      <span>{t(`${k}.archivedNow`, { cold: st.data.archived.cold, expired: st.data.archived.expired, unused: st.data.archived.unused180d })}</span>
      {daily && <span>{t(`${k}.lastDaily`, { cold: daily.archivedCold, expired: daily.archivedExpired, restored: daily.restored, capped: daily.capped })}</span>}
    </span>
  );
}

function Rows({ f }: { f: Forgetting }) {
  const { t } = useTranslation();
  const k = "eng.forget";
  const d = f.draft;
  const help = (key: string) => ({ title: t(`${k}.${key}`), body: t(`${k}.${key}Help`) });
  return (
    <>
      <SettingsRow label={t(`${k}.enabled`)} help={help("enabled")} description={<StatusLine />} control={<Switch aria-label={t(`${k}.enabled`)} checked={d.enabled} onCheckedChange={(v) => f.set({ enabled: v })} />} />
      {d.enabled && (
        <>
          <SettingsRow
            label={t(`${k}.decay`)}
            control={
              <Select value={DECAYS.find(([, v]) => v === d.decay)?.[0] ?? "normal"} onValueChange={(v) => f.set({ decay: DECAYS.find(([n]) => n === v)?.[1] ?? 0.5 })}>
                <SelectTrigger className="w-[150px]" aria-label={t(`${k}.decay`)}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {DECAYS.map(([n]) => (
                    <SelectItem key={n} value={n}>
                      {t(`${k}.decayOpts.${n}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
          <SettingsRow label={t(`${k}.threshold`)} help={help("threshold")} control={<NumberBox decimal value={d.archiveThreshold} min={-3} max={-1.5} onCommit={(v) => f.set({ archiveThreshold: v ?? -2 })} />} />
          <SettingsRow label={t(`${k}.minAge`)} help={help("minAge")} control={<NumberBox value={d.minAgeDays} min={7} max={180} unit={t(`${k}.days`)} onCommit={(v) => f.set({ minAgeDays: v ?? 30 })} />} />
          <SettingsRow label={t(`${k}.recallWeight`)} help={help("recallWeight")} control={<NumberBox decimal value={d.recallWeight} min={0} max={0.5} onCommit={(v) => f.set({ recallWeight: v ?? 0.25 })} />} />
          <SettingsRow
            label={t(`${k}.spaceCap`)}
            help={help("spaceCap")}
            control={
              <span className="flex items-center gap-3">
                {d.spaceCapEnabled && <NumberBox value={d.spaceCap} min={50} max={100000} unit={t(`${k}.items`)} onCommit={(v) => f.set({ spaceCap: v ?? 800 })} />}
                <Switch aria-label={t(`${k}.spaceCap`)} checked={d.spaceCapEnabled} onCheckedChange={(v) => f.set({ spaceCapEnabled: v })} />
              </span>
            }
          />
          <SettingsRow label={t(`${k}.rankByActivation`)} help={{ title: t(`${k}.rankByActivation`), body: t(`${k}.rankHelp`) }} control={<Switch aria-label={t(`${k}.rankByActivation`)} checked={d.rankByActivation} onCheckedChange={(v) => f.set({ rankByActivation: v })} />} />
        </>
      )}
    </>
  );
}

function BriefList({ title, items, total }: { title: string; items: ForgettingBrief[]; total: number }) {
  const { t } = useTranslation();
  if (!items.length) return null;
  return (
    <details className="text-caption">
      <summary className="cursor-pointer select-none font-medium text-fg-2">
        {title}（{total}）
      </summary>
      <ul className="m-0 mt-1 flex max-h-[200px] list-none flex-col gap-0.5 overflow-y-auto p-0">
        {items.map((m) => (
          <li key={m.id} className="flex items-center gap-2">
            <span className="shrink-0 font-mono text-[11px] text-fg-3">{m.id}</span>
            <span className="min-w-0 flex-1 truncate text-fg-1">{m.title}</span>
            <span className="shrink-0 text-fg-3">{t(`mem.kinds.${m.kind}`, { defaultValue: m.kind })}</span>
            {m.a !== null && m.a !== undefined && <span className="shrink-0 tabular-nums text-fg-3">A {m.a.toFixed(2)}</span>}
            {m.validUntil && <span className="shrink-0 tabular-nums text-fg-3">{m.validUntil}</span>}
          </li>
        ))}
      </ul>
    </details>
  );
}

function PreviewPanel({ p }: { p: ForgettingPreview }) {
  const { t } = useTranslation();
  const k = "eng.forget";
  const nothing = p.archiveCount + p.capCount + p.expireCount + p.restoreCount === 0;
  return (
    <Notice tone={p.archiveCount + p.capCount > 0 ? "warning" : "neutral"} title={nothing ? t(`${k}.previewNone`) : t(`${k}.previewSummary`, { archive: p.archiveCount, cap: p.capCount, expire: p.expireCount, restore: p.restoreCount })}>
      <div className="flex flex-col gap-1.5">
        <span className="text-fg-3">{t(`${k}.tiers`, { active: p.active, cooling: p.cooling, cold: p.cold })}</span>
        <BriefList title={t(`${k}.previewLists.archive`)} items={p.archive} total={p.archiveCount} />
        <BriefList title={t(`${k}.previewLists.cap`)} items={p.cap} total={p.capCount} />
        <BriefList title={t(`${k}.previewLists.expire`)} items={p.expire} total={p.expireCount} />
        <BriefList title={t(`${k}.previewLists.restore`)} items={p.restore} total={p.restoreCount} />
        <BriefList title={t(`${k}.previewLists.expiredKept`)} items={p.expiredKept} total={p.expiredKept.length} />
        <span className="text-fg-3">{p.note}</span>
      </div>
    </Notice>
  );
}

function Actions({ f }: { f: Forgetting }) {
  const { t } = useTranslation();
  const k = "eng.forget";
  if (!f.dirty) return null;
  return (
    <div className="flex flex-wrap items-center gap-2">
      {f.needPreview && !f.previewed && <span className="text-caption text-warning-text">{t(`${k}.changed`)}</span>}
      <span className="ms-auto flex items-center gap-1.5">
        <Button size="compact" variant="quiet" disabled={!!f.busy} onClick={f.reset}>
          <RotateCcw className="h-3.5 w-3.5" />
          {t(`${k}.reset`)}
        </Button>
        {f.needPreview && (
          <Button size="compact" variant="neutral" disabled={!!f.busy} onClick={() => void f.runPreview()}>
            {f.busy === "preview" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Eye className="h-3.5 w-3.5" />}
            {t(`${k}.preview`)}
          </Button>
        )}
        <Button size="compact" variant="solid" disabled={!!f.busy || (f.needPreview && !f.previewed)} onClick={() => void f.save()}>
          {f.busy === "save" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
          {t(`${k}.apply`)}
        </Button>
      </span>
    </div>
  );
}

/** 设置 → 记忆 里的一节 */
export function ForgettingBlock() {
  const { t } = useTranslation();
  const k = "eng.forget";
  const f = useForgetting();
  return (
    <SettingsBlock title={t(`${k}.title`)} help={{ title: t(`${k}.title`), body: t(`${k}.help`) }}>
      <SettingsCard>
        <Rows f={f} />
      </SettingsCard>
      {f.preview && <PreviewPanel p={f.preview} />}
      <Actions f={f} />
    </SettingsBlock>
  );
}

/** Dreaming 计划配置里点「参数…」打开 */
export function ForgettingDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const k = "eng.forget";
  const f = useForgetting(onClose);
  return (
    <Dialog open onOpenChange={(o) => !o && !f.busy && onClose()}>
      <DialogContent className="max-w-[640px]">
        <DialogHeader>
          <DialogTitle>{t(`${k}.title`)}</DialogTitle>
        </DialogHeader>
        <div className="flex max-h-[70vh] flex-col gap-3 overflow-y-auto px-6 py-1">
          <p className="m-0 text-caption text-fg-2">{t(`${k}.help`)}</p>
          <SettingsCard>
            <Rows f={f} />
          </SettingsCard>
          {f.preview && <PreviewPanel p={f.preview} />}
        </div>
        <DialogFooter>{f.dirty ? <Actions f={f} /> : <Button size="compact" variant="neutral" onClick={onClose}>{t("mem.models.cancel")}</Button>}</DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Dreaming 计划配置里的一行：开关状态 + 「参数…」 */
export function ForgettingSummary({ onConfigure }: { onConfigure: () => void }): ReactNode {
  const { t } = useTranslation();
  const { memory } = useMemorySettings();
  const on = memory?.forgetting?.enabled ?? true;
  return (
    <span className="flex items-center gap-2">
      <span className="text-caption text-fg-3">{on ? t("eng.forget.on") : t("eng.forget.off")}</span>
      <Button size="compact" variant="neutral" onClick={onConfigure}>
        {t("eng.forget.configure")}
      </Button>
    </span>
  );
}
