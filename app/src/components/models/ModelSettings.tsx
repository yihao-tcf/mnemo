// 设置 → 模型：左边是模型服务（拖拽排序）、「添加模型」和「模型分工」入口，
// 右边是选中项：服务编辑、厂商目录（推荐 / 国内 / 聚合 / 海外 / 本地）、模型分工。
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { GripVertical, Loader2, Network, Plus } from "lucide-react";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from "@/components/ui/select";
import { AI_VENDOR_TABS, vendorsInTab, type AiVendorPreset } from "@/lib/ai/ai-vendors";
import type { AiModelConfig } from "@/lib/ai/ai";
import { brainApi } from "@/lib/api/brain";
import { memoriesApi, type LlmProvider, type ModelRef } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { ProviderPanel, VendorAvatar } from "./ProviderPanel";

export const PROVIDERS_KEY = ["memory", "providers"] as const;

export function useProviders() {
  return useQuery({ queryKey: PROVIDERS_KEY, queryFn: memoriesApi.providers });
}

/** 按设置里的顺序排列；没排过的放后面（按名称） */
export function orderProviders(list: LlmProvider[], order: string[] | undefined): LlmProvider[] {
  const rank = new Map((order ?? []).map((id, i) => [id, i]));
  return [...list].sort((a, b) => (rank.get(a.id) ?? 1e9) - (rank.get(b.id) ?? 1e9) || a.name.localeCompare(b.name));
}

const modelKey = (m: ModelRef | null | undefined) => (m ? `${m.providerId}\u0000${m.modelId}` : "");
const parseModel = (v: string): ModelRef | null => {
  if (!v || v === "_") return null;
  const [providerId, modelId] = v.split("\u0000");
  return { providerId, modelId };
};

/** 从别的设置页跳过来直接打开「模型分工」（例如索引页的「去选向量检索模型」） */
let rolesRequested = false;
export const requestRolesView = () => {
  rolesRequested = true;
};

type View = { kind: "provider"; id: string } | { kind: "catalog" } | { kind: "new"; preset: AiVendorPreset } | { kind: "roles" };

export function ModelSettings() {
  const { t } = useTranslation();
  const k = "mem.models";
  const queryClient = useQueryClient();
  const providers = useProviders();
  const { memory, update } = useMemorySettings();
  // 初始化函数要保持纯函数（StrictMode 会调两次），标记在挂载后再清掉
  const [view, setView] = useState<View | null>(() => (rolesRequested ? { kind: "roles" } : null));
  useEffect(() => {
    rolesRequested = false;
  }, []);
  const dragFrom = useRef<number | null>(null);
  const [dragOver, setDragOver] = useState<number | null>(null);
  const list = providers.data ?? [];
  const ordered = useMemo(() => orderProviders(list, memory?.providerOrder), [list, memory?.providerOrder]);

  useEffect(() => {
    if (!providers.data) return;
    if (view) {
      if (view.kind === "provider" && !list.some((p) => p.id === view.id)) setView(ordered[0] ? { kind: "provider", id: ordered[0].id } : { kind: "catalog" });
      return;
    }
    setView(ordered[0] ? { kind: "provider", id: ordered[0].id } : { kind: "catalog" });
  }, [providers.data, ordered, view]); // eslint-disable-line react-hooks/exhaustive-deps

  const reload = () => queryClient.invalidateQueries({ queryKey: PROVIDERS_KEY });

  const reorder = (from: number, to: number) => {
    if (from === to) return;
    const next = [...ordered];
    const [p] = next.splice(from, 1);
    next.splice(to, 0, p);
    void update({ providerOrder: next.map((x) => x.id) }).catch((e) => toast.error(extractErrorMessage(e)));
  };

  /** 保存后：还没有选日汇总模型时，用这个服务的主模型 */
  const afterSave = async (saved: LlmProvider) => {
    await reload();
    const chat = saved.models.find((m) => m.modelType !== "embedding");
    if (memory && !memory.summaryModel && saved.enabled && chat) {
      await update({ summaryModel: { providerId: saved.id, modelId: chat.id } }).catch(() => undefined);
    }
    setView({ kind: "provider", id: saved.id });
  };

  const current = view?.kind === "provider" ? (list.find((p) => p.id === view.id) ?? null) : null;

  return (
    <div className="mx-auto flex w-full max-w-[1040px] gap-5 px-6 pb-10 pt-6">
      <aside className="flex w-[232px] shrink-0 flex-col gap-1">
        <div className="flex items-center px-1 pb-1">
          <div className="min-w-0 flex-1">
            <div className="text-body font-medium">{t(`${k}.sideTitle`)}</div>
            <div className="text-caption text-fg-3">{t(`${k}.sideSub`)}</div>
          </div>
        </div>
        {providers.isLoading && <Loader2 className="mx-auto my-4 h-5 w-5 animate-spin text-fg-3" />}
        {ordered.map((p, i) => {
          const main = p.models[0];
          const active = view?.kind === "provider" && view.id === p.id;
          return (
            <div
              key={p.id}
              role="button"
              tabIndex={0}
              draggable
              onDragStart={(e) => {
                dragFrom.current = i;
                e.dataTransfer.effectAllowed = "move";
              }}
              onDragOver={(e) => {
                e.preventDefault();
                setDragOver(i);
              }}
              onDragLeave={() => setDragOver((x) => (x === i ? null : x))}
              onDrop={(e) => {
                e.preventDefault();
                setDragOver(null);
                if (dragFrom.current !== null) reorder(dragFrom.current, i);
                dragFrom.current = null;
              }}
              onDragEnd={() => setDragOver(null)}
              onClick={() => setView({ kind: "provider", id: p.id })}
              onKeyDown={(e) => e.key === "Enter" && setView({ kind: "provider", id: p.id })}
              className={cn(
                "group flex h-12 cursor-pointer items-center gap-2 rounded-control px-1.5 transition-colors hover:bg-subtle",
                active && "bg-selected hover:bg-selected",
                dragOver === i && "ring-1 ring-ring",
                !p.enabled && "opacity-60",
              )}
            >
              <GripVertical className="h-3.5 w-3.5 shrink-0 cursor-grab text-fg-3 opacity-0 group-hover:opacity-100" />
              <VendorAvatar vendor={p.vendor} name={p.name} />
              <div className="min-w-0 flex-1">
                <div className="truncate text-body font-medium">{p.name}</div>
                <div className="truncate font-mono text-caption text-fg-3">{!p.enabled ? t(`${k}.disabled`) : (main?.id ?? t(`${k}.noModels`))}</div>
              </div>
            </div>
          );
        })}
        {!providers.isLoading && ordered.length === 0 && <div className="px-2 py-2 text-caption text-fg-3">{t(`${k}.empty`)}</div>}
        <SideButton active={view?.kind === "catalog" || view?.kind === "new"} onClick={() => setView({ kind: "catalog" })} icon={<Plus className="h-4 w-4" />}>
          {t(`${k}.addRow`)}
        </SideButton>
        <div className="my-2 border-t border-border" />
        <SideButton active={view?.kind === "roles"} onClick={() => setView({ kind: "roles" })} icon={<Network className="h-4 w-4" />}>
          {t(`${k}.roles`)}
        </SideButton>
      </aside>
      <main className="min-w-0 flex-1">
        {providers.isError && <Notice tone="danger" title={extractErrorMessage(providers.error)} />}
        {view?.kind === "provider" && current && (
          <ProviderPanel key={`${current.id}:${current.updatedAt}`} provider={current} preset={null} onSaved={(p) => void afterSave(p)} onDeleted={() => void reload().then(() => setView(null))} />
        )}
        {view?.kind === "catalog" && <VendorCatalog providers={list} onPick={(preset) => setView({ kind: "new", preset })} onOpen={(id) => setView({ kind: "provider", id })} />}
        {view?.kind === "new" && <ProviderPanel key={`new:${view.preset.key}`} provider={null} preset={view.preset} onBack={() => setView({ kind: "catalog" })} onSaved={(p) => void afterSave(p)} />}
        {view?.kind === "roles" && <RolesPanel providers={ordered} />}
      </main>
    </div>
  );
}

function SideButton({ active, onClick, icon, children }: { active: boolean; onClick: () => void; icon: React.ReactNode; children: React.ReactNode }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn("flex h-9 items-center gap-2 rounded-control px-2.5 text-start text-body text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1", active && "bg-selected text-fg-1 hover:bg-selected")}
    >
      {icon}
      {children}
    </button>
  );
}

/** 厂商目录：按 推荐 / 国内 / 聚合 / 海外 / 本地 分类；已添加的标「已激活」，点它打开已有的配置 */
function VendorCatalog({ providers, onPick, onOpen }: { providers: LlmProvider[]; onPick: (p: AiVendorPreset) => void; onOpen: (id: string) => void }) {
  const { t } = useTranslation();
  const k = "mem.models";
  type Tab = (typeof AI_VENDOR_TABS)[number]["key"];
  const [tab, setTab] = useState<Tab>("recommended");
  return (
    <div className="flex flex-col gap-3">
      <SegmentedControl<Tab> className="w-full [&>button]:flex-1" aria-label={t(`${k}.add`)} value={tab} onValueChange={setTab} items={AI_VENDOR_TABS.map((x) => ({ value: x.key, label: x.label }))} />
      {tab === "intl" && <Notice tone="warning" title={t(`${k}.intlProxy`)}>{t(`${k}.intlProxyBody`)}</Notice>}
      <div className="grid grid-cols-2 gap-2.5">
        {vendorsInTab(tab).map((p) => {
          const existing = p.key !== "custom" ? providers.find((x) => x.vendor === p.key) : undefined;
          return (
            <button
              key={p.key}
              type="button"
              onClick={() => (existing ? onOpen(existing.id) : onPick(p))}
              className={cn("flex flex-col gap-1.5 rounded-panel border border-border bg-surface p-3 text-start transition-colors hover:border-border-strong hover:bg-subtle", p.group === "custom" && "border-dashed")}
            >
              <span className="flex items-center gap-2">
                <VendorAvatar vendor={p.key} name={p.name} size={22} />
                <span className="min-w-0 flex-1 truncate text-body font-medium">{p.name}</span>
                {existing ? (
                  <span className="rounded-[4px] bg-success-soft px-1.5 text-[11px] leading-[18px] text-success-text">{t(`${k}.activated`)}</span>
                ) : p.billing ? (
                  <span className="rounded-[4px] bg-subtle px-1.5 text-[11px] leading-[18px] text-fg-2">{p.billing}</span>
                ) : null}
              </span>
              <span className="line-clamp-2 text-caption text-fg-3">{p.hint ?? (p.models.length ? p.models.slice(0, 3).map((m) => m.displayName ?? m.id).join("、") : "")}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

const isEmbedding = (m: AiModelConfig) => m.modelType === "embedding";

/** 模型选择框：按服务分组，只列启用的服务；kind 区分对话模型和向量模型 */
export function ModelSelect({
  providers,
  value,
  onChange,
  placeholder,
  allowEmpty,
  emptyLabel,
  kind = "chat",
  disabled,
  ariaLabel,
}: {
  providers: LlmProvider[];
  value: ModelRef | null | undefined;
  onChange: (v: ModelRef | null) => void;
  placeholder: string;
  allowEmpty?: boolean;
  emptyLabel?: string;
  kind?: "chat" | "embedding";
  disabled?: boolean;
  /** 读屏用的名称（一般就是所在行的标签） */
  ariaLabel?: string;
}) {
  const fit = (m: AiModelConfig) => (kind === "embedding" ? isEmbedding(m) : !isEmbedding(m));
  const groups = providers
    .filter((p) => p.enabled && (kind === "chat" || p.type !== "ANTHROPIC"))
    .map((p) => ({ ...p, models: p.models.filter(fit) }))
    .filter((p) => p.models.length);
  return (
    <Select disabled={disabled} value={modelKey(value) || (allowEmpty ? "_" : undefined)} onValueChange={(v) => onChange(parseModel(v))}>
      <SelectTrigger className="w-[280px]" aria-label={ariaLabel}>
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {allowEmpty && <SelectItem value="_">{emptyLabel ?? placeholder}</SelectItem>}
        {groups.length === 0 && kind === "embedding" && <div className="px-2 py-1.5 text-caption text-fg-3">{emptyLabel ?? placeholder}</div>}
        {groups.map((p) => (
          <SelectGroup key={p.id}>
            <SelectLabel>{p.name}</SelectLabel>
            {p.models.map((m) => (
              <SelectItem key={m.id} value={modelKey({ providerId: p.id, modelId: m.id })}>
                {m.displayName || m.id}
              </SelectItem>
            ))}
          </SelectGroup>
        ))}
      </SelectContent>
    </Select>
  );
}

const isLocalUrl = (url: string) => /^https?:\/\/(localhost|127\.|\[::1\]|0\.0\.0\.0)/i.test(url);

/** 模型分工：日汇总 / 周报 / Dreaming 对话模型，向量检索模型（只能选标成「向量」的模型），以及思考、输出上限、输入上限、单价 */
function RolesPanel({ providers }: { providers: LlmProvider[] }) {
  const { t } = useTranslation();
  const k = "mem.models";
  const { memory, update, queryClient } = useMemorySettings();
  const [consent, setConsent] = useState<{ ref: ModelRef; name: string } | null>(null);
  const vector = useMutation({
    mutationFn: ({ ref, ok }: { ref: ModelRef | null; ok: boolean }) => brainApi.setVectorModel(ref, ok),
    onSuccess: () => {
      setConsent(null);
      void queryClient.invalidateQueries({ queryKey: ["settings"] });
      void queryClient.invalidateQueries({ queryKey: ["retrieval"] });
      toast.success(t(`${k}.vectorSaved`));
    },
    onError: (e) => toast.error(extractErrorMessage(e)),
  });
  if (!memory) return <Loader2 className="mx-auto my-8 h-5 w-5 animate-spin text-fg-3" />;
  const pickVector = (ref: ModelRef | null) => {
    const p = ref ? providers.find((x) => x.id === ref.providerId) : null;
    if (ref && p && !isLocalUrl(p.baseUrl)) return setConsent({ ref, name: `${p.name} · ${ref.modelId}` });
    vector.mutate({ ref, ok: false });
  };
  const hasEmbedding = providers.some((p) => p.enabled && p.models.some(isEmbedding));
  const save = (patch: Parameters<typeof update>[0]) => void update(patch).catch((e) => toast.error(extractErrorMessage(e)));
  const summaryProvider = providers.find((p) => p.id === memory.summaryModel?.providerId);
  const remote = summaryProvider && !isLocalUrl(summaryProvider.baseUrl);
  return (
    <div className="flex flex-col gap-7">
      <SettingsBlock title={t(`${k}.roles`)}>
        <p className="-mt-1 text-caption text-fg-2">{t(`${k}.rolesDesc`)}</p>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.summaryModel`)}
            help={{ title: t(`${k}.summaryModel`), body: t(`${k}.summaryModelHelp`) }}
            control={<ModelSelect providers={providers} ariaLabel={t(`${k}.summaryModel`)} value={memory.summaryModel} onChange={(v) => save({ summaryModel: v })} placeholder={t(`${k}.pickModel`)} />}
          />
          <SettingsRow
            label={t(`${k}.reportModel`)}
            help={{ title: t(`${k}.reportModel`), body: t(`${k}.reportModelHelp`) }}
            control={<ModelSelect providers={providers} ariaLabel={t(`${k}.reportModel`)} value={memory.reportModel} onChange={(v) => save({ reportModel: v })} placeholder={t(`${k}.sameAsSummary`)} allowEmpty />}
          />
          <SettingsRow
            label={t(`${k}.assistantModel`)}
            help={{ title: t(`${k}.assistantModel`), body: t(`${k}.assistantModelHelp`) }}
            control={<ModelSelect providers={providers} ariaLabel={t(`${k}.assistantModel`)} value={memory.assistantModel} onChange={(v) => save({ assistantModel: v })} placeholder={t(`${k}.sameAsSummary`)} allowEmpty />}
          />
          <SettingsRow
            label={t(`${k}.dreamModel`)}
            help={{ title: t(`${k}.dreamModel`), body: t(`${k}.dreamModelHelp`) }}
            control={<ModelSelect providers={providers} ariaLabel={t(`${k}.dreamModel`)} value={memory.dreamModel} onChange={(v) => save({ dreamModel: v })} placeholder={t(`${k}.sameAsSummary`)} allowEmpty />}
          />
          <SettingsRow
            label={t(`${k}.vectorModel`)}
            help={{ title: t(`${k}.vectorModel`), body: t(`${k}.vectorModelHelp`) }}
            description={hasEmbedding ? undefined : t(`${k}.vectorModelNone`)}
            control={
              <span className="flex items-center gap-2">
                {vector.isPending && <Loader2 className="h-3.5 w-3.5 animate-spin text-fg-3" />}
                <ModelSelect
                  kind="embedding"
                  ariaLabel={t(`${k}.vectorModel`)}
                  providers={providers}
                  value={memory.vectorModel}
                  onChange={pickVector}
                  placeholder={t(`${k}.vectorModelOff`)}
                  emptyLabel={t(`${k}.vectorModelOff`)}
                  allowEmpty
                  disabled={vector.isPending}
                />
              </span>
            }
          />
        </SettingsCard>
        {remote && <Notice tone="neutral" title={t(`${k}.remoteWarn`)} />}
      </SettingsBlock>
      <ConfirmDialog
        isOpen={!!consent}
        variant="info"
        title={t(`${k}.vectorConsentTitle`)}
        message={t(`${k}.vectorConsentBody`, { name: consent?.name ?? "" })}
        confirmText={t(`${k}.vectorConsentOk`)}
        pending={vector.isPending}
        onConfirm={() => consent && vector.mutate({ ref: consent.ref, ok: true })}
        onCancel={() => setConsent(null)}
      />
      <SettingsBlock title={t("mem.settings.daily")}>
        <SettingsCard>
          <SettingsSwitchRow label={t(`${k}.thinkingSwitch`)} help={{ title: t(`${k}.thinkingSwitch`), body: t(`${k}.thinkingSwitchHelp`) }} checked={memory.thinking} onCheckedChange={(v) => save({ thinking: v })} />
          <SettingsRow
            label={t(`${k}.maxInputChars`)}
            help={{ title: t(`${k}.maxInputChars`), body: t(`${k}.maxInputCharsHelp`) }}
            control={<NumberBox value={memory.maxInputChars} min={8000} max={400000} unit={t(`${k}.chars`)} onCommit={(v) => save({ maxInputChars: v ?? 60000 })} />}
          />
          <SettingsRow
            label={t(`${k}.priceInput`)}
            help={{ title: t(`${k}.priceInput`), body: t(`${k}.priceHelp`) }}
            control={<NumberBox value={memory.priceInput ?? null} min={0} max={10000} decimal unit={t(`${k}.perMtok`)} onCommit={(v) => save({ priceInput: v })} />}
          />
          <SettingsRow
            label={t(`${k}.priceCacheRead`)}
            help={{ title: t(`${k}.priceCacheRead`), body: t(`${k}.priceCacheReadHelp`) }}
            control={<NumberBox value={memory.priceCacheRead ?? null} min={0} max={10000} decimal unit={t(`${k}.perMtok`)} onCommit={(v) => save({ priceCacheRead: v })} />}
          />
          <SettingsRow
            label={t(`${k}.priceOutput`)}
            help={{ title: t(`${k}.priceOutput`), body: t(`${k}.priceHelp`) }}
            control={<NumberBox value={memory.priceOutput ?? null} min={0} max={10000} decimal unit={t(`${k}.perMtok`)} onCommit={(v) => save({ priceOutput: v })} />}
          />
        </SettingsCard>
      </SettingsBlock>
    </div>
  );
}

/** 数字输入：失焦或回车时提交；空串提交 null */
/** 数字输入：输入框统一宽度，单位放固定宽的槽（没有单位也占位），同一张卡片里的输入框右边对齐 */
export function NumberBox({ value, onCommit, min, max, unit, decimal }: { value: number | null; onCommit: (v: number | null) => void; min: number; max: number; unit?: string; decimal?: boolean; width?: string }) {
  const [text, setText] = useState(value === null || value === undefined ? "" : String(value));
  useEffect(() => setText(value === null || value === undefined ? "" : String(value)), [value]);
  const commit = () => {
    const raw = text.trim();
    if (raw === "") return value === null ? undefined : onCommit(null);
    const n = Number(raw);
    if (Number.isNaN(n)) return setText(value === null ? "" : String(value));
    const v = Math.min(max, Math.max(min, decimal ? n : Math.round(n)));
    setText(String(v));
    if (v !== value) onCommit(v);
  };
  return (
    <span className="flex items-center gap-2">
      <Input className="h-control-sm w-24 text-end tabular-nums" inputMode={decimal ? "decimal" : "numeric"} value={text} onChange={(e) => setText(e.target.value)} onBlur={commit} onKeyDown={(e) => e.key === "Enter" && commit()} />
      <span className="w-14 truncate text-caption text-fg-3">{unit}</span>
    </span>
  );
}
