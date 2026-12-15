// 模型服务的详情和编辑：API 密钥、接口地址、API 格式、模型列表拖拽排序、官方模型、从服务商拉取模型列表、
// 深度思考参数、测试连接并激活。
import { ChevronDown, ChevronLeft, CloudDownload, ExternalLink, GripVertical, Loader2, Pencil, Plus, Trash2, Zap } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { EFFORT_LABEL, formatTokens, type AiModelConfig, type AiProviderType, type ThinkingStyle } from "@/lib/ai/ai";
import { DEFAULT_THINKING_STYLE, endpointPreview, guessModel, vendorPreset, type AiVendorPreset } from "@/lib/ai/ai-vendors";
import { memoriesApi, type LlmProvider, type LlmProviderInput } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { ModelDialog } from "./ModelDialog";

const STYLE_OPTIONS: { value: ThinkingStyle; label: string }[] = [
  { value: "anthropic", label: "Claude（adaptive thinking + effort）" },
  { value: "openai-effort", label: "reasoning_effort（OpenAI、Gemini、Ollama）" },
  { value: "qwen", label: "enable_thinking + reasoning_effort / thinking_budget（千问、硅基流动）" },
  { value: "thinking-type", label: "thinking.type + reasoning_effort（DeepSeek、GLM、Kimi、豆包）" },
  { value: "minimax", label: "thinking.type = adaptive + reasoning_split（MiniMax）" },
  { value: "openrouter", label: "reasoning.effort（OpenRouter）" },
  { value: "tags", label: "不发参数，解析 <think> 标签" },
  { value: "none", label: "不发参数" },
];

/** 导入模型最多选几个 */
const MAX_IMPORT = 20;

/** 厂商头像：有颜色的圆角方块 + 首字 */
export function VendorAvatar({ vendor, name, size = 28 }: { vendor?: string | null; name: string; size?: number }) {
  const preset = vendorPreset(vendor);
  const text = (preset?.name ?? name).replace(/^[^\p{L}\p{N}]+/u, "").slice(0, 1).toUpperCase() || "?";
  return (
    <span
      className="inline-flex shrink-0 items-center justify-center rounded-[7px] font-semibold text-white"
      style={{ width: size, height: size, background: preset?.color ?? "#8c8c8c", fontSize: Math.round(size * 0.48) }}
    >
      {text}
    </span>
  );
}

/** 模型的能力标记：图、思，不能调用工具时标「无工具」 */
export function ModelCaps({ m }: { m: AiModelConfig }) {
  const { t } = useTranslation();
  const badge = "rounded-[4px] bg-subtle px-1 text-[11px] leading-[18px] text-fg-2";
  return (
    <span className="flex shrink-0 items-center gap-1">
      {m.modelType === "embedding" && (
        <HoverTip content={t("mem.models.capEmbeddingTip")}>
          <span className={cn(badge, "bg-action/10 text-action-text")}>{t("mem.models.capEmbedding")}</span>
        </HoverTip>
      )}
      {m.supportsImages && (
        <HoverTip content={t("mem.models.capImagesTip")}>
          <span className={badge}>{t("mem.models.capImages")}</span>
        </HoverTip>
      )}
      {m.reasoning && m.reasoning !== "none" && (
        <HoverTip content={`${m.reasoning === "always" ? t("mem.models.capThinkingAlways") : t("mem.models.capThinkingTip")}${m.efforts?.length ? `：${m.efforts.map((e) => EFFORT_LABEL[e]).join(" / ")}` : ""}`}>
          <span className={badge}>{t("mem.models.capThinking")}</span>
        </HoverTip>
      )}
      {m.supportsTools === false && (
        <HoverTip content={t("mem.models.capNoToolsTip")}>
          <span className={cn(badge, "bg-warning-soft text-warning-text")}>{t("mem.models.capNoTools")}</span>
        </HoverTip>
      )}
    </span>
  );
}

interface Draft {
  name: string;
  type: AiProviderType;
  baseUrl: string;
  apiKey: string;
  thinkingStyle: ThinkingStyle;
  echoReasoning: boolean;
  models: AiModelConfig[];
  vendor: string | null;
  enabled: boolean;
}

function draftOf(provider: LlmProvider | null, preset: AiVendorPreset | null): Draft {
  if (provider)
    return {
      name: provider.name,
      type: provider.type,
      baseUrl: provider.baseUrl,
      apiKey: "",
      thinkingStyle: provider.thinkingStyle,
      echoReasoning: provider.echoReasoning,
      models: provider.models.map((m) => ({ ...m })),
      vendor: provider.vendor,
      enabled: provider.enabled,
    };
  const p = preset!;
  return {
    name: p.key === "custom" ? "" : p.name,
    type: p.type,
    baseUrl: p.baseUrl,
    apiKey: "",
    thinkingStyle: p.thinkingStyle,
    echoReasoning: !!p.echoReasoning,
    models: [],
    vendor: p.key === "custom" ? null : p.key,
    enabled: true,
  };
}

export function ProviderPanel({
  provider,
  preset,
  onBack,
  onSaved,
  onDeleted,
}: {
  provider: LlmProvider | null;
  preset: AiVendorPreset | null;
  onBack?: () => void;
  onSaved: (p: LlmProvider) => void;
  onDeleted?: () => void;
}) {
  const { t } = useTranslation();
  const k = "mem.models";
  const initial = useMemo(() => draftOf(provider, preset), [provider, preset]);
  const [d, setD] = useState<Draft>(initial);
  const [busy, setBusy] = useState<"test" | "save" | "activate" | "fetch" | null>(null);
  const [test, setTest] = useState<{ ok: boolean; text: string } | null>(null);
  const [fetched, setFetched] = useState<{ id: string; ownedBy?: string; contextWindow?: number }[] | null>(null);
  const [editing, setEditing] = useState<{ index: number | null } | null>(null);
  const [advanced, setAdvanced] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const dragFrom = useRef<number | null>(null);
  const [dragOver, setDragOver] = useState<number | null>(null);

  const isNew = !provider;
  const vp = vendorPreset(d.vendor) ?? (isNew ? preset : null);
  const custom = !d.vendor;
  const dirty = isNew || d.apiKey !== "" || JSON.stringify({ ...d, apiKey: "" }) !== JSON.stringify(initial);
  const set = (patch: Partial<Draft>) => setD((x) => ({ ...x, ...patch }));
  useEffect(() => setTest(null), [d.baseUrl, d.apiKey]);

  const input = (models = d.models): LlmProviderInput => ({
    name: d.name.trim() || vp?.name || "模型服务",
    type: d.type,
    baseUrl: d.baseUrl,
    ...(d.apiKey ? { apiKey: d.apiKey } : isNew ? { apiKey: null } : {}),
    models,
    enabled: d.enabled,
    vendor: d.vendor,
    thinkingStyle: d.thinkingStyle,
    echoReasoning: d.echoReasoning,
  });
  const probeTarget = () => {
    if (!d.apiKey && !provider?.hasKey && !vp?.noKey) return null;
    return { id: provider?.id ?? null, input: input(d.models.length ? d.models : [{ id: "__probe__", contextWindow: 8000, maxOutput: 1000 }]) };
  };

  const checkReady = () => {
    if (!d.models.length) {
      toast.warning(t(`${k}.needModel`));
      return false;
    }
    if (!d.baseUrl.trim() && d.type === "OPENAI_COMPAT") {
      toast.warning(t(`${k}.needUrl`));
      return false;
    }
    return true;
  };

  const runTest = async () => {
    if (!checkReady()) return false;
    setTest(null);
    try {
      const r = await memoriesApi.testProvider(provider?.id ?? null, input(), d.models[0].id);
      setTest({ ok: true, text: t(`${k}.testOk`, { ms: r.latencyMs, model: d.models[0].id, reply: r.reply }) });
      return true;
    } catch (e) {
      setTest({ ok: false, text: extractErrorMessage(e) });
      return false;
    }
  };

  const save = async () => {
    if (!checkReady()) return;
    const saved = await memoriesApi.saveProvider(provider?.id ?? null, input());
    toast.success(isNew ? t(`${k}.added`) : t(`${k}.saved`));
    onSaved(saved);
  };

  const run = (kind: "test" | "save" | "activate", fn: () => Promise<unknown>) => {
    setBusy(kind);
    fn()
      .catch((e) => toast.error(extractErrorMessage(e)))
      .finally(() => setBusy(null));
  };

  const fetchModels = () => {
    const target = probeTarget();
    if (!target) return void toast.warning(vp?.noKey ? t(`${k}.needUrl`) : t(`${k}.needKey`));
    setBusy("fetch");
    memoriesApi
      .fetchModels(target.id, target.input)
      .then((list) => (list.length ? setFetched(list) : toast.info(t(`${k}.fetchEmpty`))))
      .catch((e) => toast.error(extractErrorMessage(e)))
      .finally(() => setBusy(null));
  };

  /** 导入：勾选的保留 / 添加，取消勾选的（拉到的列表里有的）删掉；拉到的列表里没有的手动模型保留 */
  const applyImport = (picked: string[]) => {
    const listed = new Set((fetched ?? []).map((x) => x.id));
    const kept = d.models.filter((m) => !listed.has(m.id) || picked.includes(m.id));
    const have = new Set(kept.map((m) => m.id));
    const known = new Map((vp?.models ?? []).map((m) => [m.id, m]));
    const ctx = new Map((fetched ?? []).map((x) => [x.id, x.contextWindow]));
    const added = picked
      .filter((id) => !have.has(id))
      .map((id): AiModelConfig => {
        const base = known.get(id) ? { ...known.get(id)! } : guessModel(d.type, id);
        const c = ctx.get(id);
        return c ? { ...base, contextWindow: c, maxOutput: Math.min(base.maxOutput, c) } : base;
      });
    set({ models: [...kept, ...added] });
    setFetched(null);
  };

  const moveModel = (from: number, to: number) => {
    if (from === to) return;
    const next = [...d.models];
    const [m] = next.splice(from, 1);
    next.splice(to, 0, m);
    set({ models: next });
  };

  const preview = endpointPreview(d.type, d.baseUrl || vp?.baseUrl || "");
  const title = isNew ? t(`${k}.configure`, { name: vp?.name ?? t(`${k}.custom`) }) : d.name;
  const formatValue = d.type === "ANTHROPIC" ? "ANTHROPIC" : d.type === "OLLAMA" ? "OLLAMA" : "OPENAI_COMPAT";

  return (
    <div className="flex flex-col gap-3">
      {onBack && (
        <Button variant="quiet" size="compact" className="self-start" onClick={onBack}>
          <ChevronLeft className="h-4 w-4" />
          {t(`${k}.back`)}
        </Button>
      )}
      <div className="flex flex-col gap-4 rounded-panel border border-border bg-surface p-5">
        <div className="flex items-center gap-2.5">
          <VendorAvatar vendor={d.vendor} name={d.name || title} size={30} />
          <span className="min-w-0 flex-1 truncate text-section">{title}</span>
          {vp?.keyUrl && (
            <a href={vp.keyUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 text-caption text-action-text hover:underline">
              {t(`${k}.getKey`)} <ExternalLink className="h-3 w-3" />
            </a>
          )}
          {!isNew && (
            <HoverTip content={d.enabled ? t(`${k}.enabledTip`) : t(`${k}.disabled`)}>
              <span>
                <Switch checked={d.enabled} onCheckedChange={(v) => set({ enabled: v })} aria-label={t(`${k}.enabledTip`)} />
              </span>
            </HoverTip>
          )}
        </div>
        {vp?.hint && <div className="-mt-2 text-caption text-fg-3">{vp.hint}</div>}

        <Field label={t(`${k}.name`)}>
          <Input value={d.name} placeholder={vp?.name ?? t(`${k}.namePlaceholder`)} onChange={(e) => set({ name: e.target.value })} />
        </Field>
        <Field label={t(`${k}.apiKey`)}>
          <Input
            type="password"
            value={d.apiKey}
            autoComplete="new-password"
            placeholder={provider?.hasKey ? t(`${k}.keySaved`) : vp?.noKey ? t(`${k}.keyLocal`) : t(`${k}.keyPlaceholder`)}
            onChange={(e) => set({ apiKey: e.target.value.trim() })}
          />
        </Field>
        <Field label={t(`${k}.baseUrl`)} hint={preview ? t(`${k}.endpoint`, { url: preview }) : t(`${k}.endpointHint`)}>
          <Input value={d.baseUrl} placeholder={vp?.baseUrl || "https://…/v1"} onChange={(e) => set({ baseUrl: e.target.value })} />
        </Field>
        <Field label={t(`${k}.format`)}>
          <SegmentedControl<AiProviderType>
            size="sm"
            className={cn("w-full [&>button]:flex-1", !custom && "pointer-events-none opacity-70")}
            aria-label={t(`${k}.format`)}
            value={formatValue}
            onValueChange={(v) => custom && set({ type: v, thinkingStyle: DEFAULT_THINKING_STYLE[v] })}
            items={[
              { value: "ANTHROPIC", label: t(`${k}.formatAnthropic`) },
              { value: "OPENAI_COMPAT", label: d.type === "OPENAI" ? t(`${k}.formatOpenaiOfficial`) : t(`${k}.formatOpenai`) },
              ...(d.type === "OLLAMA" ? [{ value: "OLLAMA" as const, label: "Ollama" }] : []),
            ]}
          />
        </Field>

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <span className="text-caption font-medium text-fg-2">{t(`${k}.modelList`)}</span>
            {vp && vp.models.length > 0 && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="quiet" size="compact">
                    {t(`${k}.presetModels`)} <ChevronDown className="h-3.5 w-3.5" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="max-h-80 overflow-y-auto">
                  {[{ id: "*", label: t(`${k}.addAll`) }, ...vp.models.map((m) => ({ id: m.id, label: m.displayName ? `${m.displayName}（${m.id}）` : m.id }))].map((item, i) => (
                    <div key={item.id}>
                      <DropdownMenuItem
                        onSelect={() => {
                          const have = new Set(d.models.map((m) => m.id));
                          const add = (item.id === "*" ? vp.models : vp.models.filter((m) => m.id === item.id)).filter((m) => !have.has(m.id));
                          if (!add.length) return void toast.info(t(`${k}.alreadyAdded`));
                          set({ models: [...d.models, ...add.map((m) => ({ ...m, efforts: m.efforts ? [...m.efforts] : m.efforts }))] });
                        }}
                      >
                        {item.label}
                      </DropdownMenuItem>
                      {i === 0 && <DropdownMenuSeparator />}
                    </div>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
          <div className="overflow-hidden rounded-panel border border-border">
            {d.models.length === 0 && <div className="px-3 py-3 text-caption text-fg-3">{t(`${k}.modelEmpty`)}</div>}
            {d.models.map((m, i) => (
              <div
                key={m.id}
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
                  if (dragFrom.current !== null) moveModel(dragFrom.current, i);
                  dragFrom.current = null;
                }}
                onDragEnd={() => setDragOver(null)}
                className={cn("group flex h-10 items-center gap-2 border-b border-border px-2 last:border-b-0", dragOver === i && "bg-selected")}
              >
                <GripVertical className="h-4 w-4 shrink-0 cursor-grab text-fg-3" />
                {i === 0 ? (
                  <span className="shrink-0 rounded-[4px] bg-action/10 px-1.5 text-[11px] leading-[18px] text-action-text">{t(`${k}.main`)}</span>
                ) : (
                  <span className="w-6 shrink-0 text-caption tabular-nums text-fg-3">#{i + 1}</span>
                )}
                <span className="min-w-0 flex-1 truncate font-mono text-body" title={m.displayName ? `${m.displayName}（${m.id}）` : m.id}>
                  {m.displayName || m.id}
                </span>
                <span className="text-caption tabular-nums text-fg-3">{formatTokens(m.contextWindow)}</span>
                <ModelCaps m={m} />
                <HoverTip content={t(`${k}.editModel`)}>
                  <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.editModel`)} onClick={() => setEditing({ index: i })}>
                    <Pencil className="h-3.5 w-3.5" />
                  </Button>
                </HoverTip>
                <Button variant="ghost" size="icon-compact" aria-label={t(`${k}.removeModel`)} onClick={() => set({ models: d.models.filter((_, j) => j !== i) })}>
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
            <button type="button" className="flex h-9 w-full items-center justify-center gap-1 border-t border-dashed border-border text-caption text-fg-2 hover:bg-subtle" onClick={() => setEditing({ index: null })}>
              <Plus className="h-3.5 w-3.5" /> {t(`${k}.addModel`)}
            </button>
          </div>
          <span className="text-caption text-fg-3">{t(`${k}.dragHint`)}</span>
          <Button variant="neutral" size="compact" className="self-start" disabled={busy === "fetch"} onClick={fetchModels}>
            {busy === "fetch" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <CloudDownload className="h-3.5 w-3.5" />}
            {t(`${k}.fetch`)}
          </Button>
        </div>

        <button type="button" className="self-start text-caption text-action-text hover:underline" onClick={() => setAdvanced((v) => !v)}>
          {advanced ? t(`${k}.advancedHide`) : t(`${k}.advanced`)}
        </button>
        {advanced && (
          <div className="flex flex-col gap-3 rounded-panel bg-subtle p-3.5">
            <Field label={t(`${k}.style`)} hint={t(`${k}.styleHint`)}>
              <Select value={d.thinkingStyle} disabled={!custom} onValueChange={(v) => set({ thinkingStyle: v as ThinkingStyle })}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {STYLE_OPTIONS.map((o) => (
                    <SelectItem key={o.value} value={o.value}>
                      {o.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <div className="flex items-center justify-between">
              <span className="text-caption font-medium text-fg-2">{t(`${k}.echo`)}</span>
              <HoverTip content={t(`${k}.echoTip`)}>
                <span>
                  <Switch checked={d.echoReasoning} onCheckedChange={(v) => set({ echoReasoning: v })} aria-label={t(`${k}.echo`)} />
                </span>
              </HoverTip>
            </div>
          </div>
        )}

        {test && <Notice tone={test.ok ? "neutral" : "danger"} title={<span className="break-all">{test.text}</span>} />}

        {isNew ? (
          <div className="flex flex-col items-center gap-1.5 pt-1">
            <Button variant="solid" size="lg" className="w-full" disabled={!!busy} onClick={() => run("activate", async () => (await runTest()) && (await save()))}>
              {busy === "activate" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Zap className="h-4 w-4" />}
              {t(`${k}.activate`)}
            </Button>
            <div className="flex gap-1">
              <Button variant="link" size="compact" disabled={!!busy} onClick={() => run("test", runTest)}>
                {busy === "test" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t(`${k}.testOnly`)}
              </Button>
              <Button variant="link" size="compact" disabled={!!busy} onClick={() => run("save", save)}>
                {t(`${k}.saveOnly`)}
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-2 border-t border-border pt-4">
            <Button variant="neutral" size="compact" disabled={!!busy} onClick={() => run("test", runTest)}>
              {busy === "test" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Zap className="h-3.5 w-3.5" />}
              {t(`${k}.test`)}
            </Button>
            <Button variant="ghost" size="compact" className="text-danger-text" onClick={() => setConfirmDelete(true)}>
              <Trash2 className="h-3.5 w-3.5" />
              {t(`${k}.delete`)}
            </Button>
            <span className="flex-1" />
            {dirty && (
              <>
                <span className="text-caption text-fg-3">{t(`${k}.dirty`)}</span>
                <Button variant="neutral" size="compact" onClick={() => setD(initial)}>
                  {t(`${k}.discard`)}
                </Button>
              </>
            )}
            <Button variant="solid" size="compact" disabled={!dirty || !!busy} onClick={() => run("save", save)}>
              {t(`${k}.save`)}
            </Button>
          </div>
        )}
      </div>

      {fetched && <ImportModelsDialog list={fetched} existing={d.models.map((m) => m.id)} onOk={applyImport} onClose={() => setFetched(null)} />}
      {editing && (
        <ModelDialog
          model={editing.index === null ? null : d.models[editing.index]}
          existingIds={d.models.map((m) => m.id)}
          providerType={d.type}
          thinkingStyle={d.thinkingStyle}
          probeTarget={probeTarget}
          onClose={() => setEditing(null)}
          onOk={(m) => {
            if (editing.index === null) set({ models: [...d.models, m] });
            else set({ models: d.models.map((x, j) => (j === editing.index ? m : x)) });
            setEditing(null);
          }}
        />
      )}
      <ConfirmDialog
        isOpen={confirmDelete}
        title={t(`${k}.deleteConfirm`, { name: provider?.name ?? "" })}
        message={t(`${k}.deleteBody`)}
        confirmText={t(`${k}.delete`)}
        onCancel={() => setConfirmDelete(false)}
        onConfirm={() => {
          setConfirmDelete(false);
          if (provider)
            memoriesApi
              .deleteProvider(provider.id)
              .then(() => onDeleted?.())
              .catch((e) => toast.error(extractErrorMessage(e)));
        }}
      />
    </div>
  );
}

function Field({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-caption font-medium text-fg-2">{label}</span>
      {children}
      {hint && <span className="break-all text-caption text-fg-3">{hint}</span>}
    </div>
  );
}

/** 「从服务商拉取模型列表」的结果：已添加的默认勾选，取消勾选会从列表里删掉（最多 20 个） */
function ImportModelsDialog({
  list,
  existing,
  onOk,
  onClose,
}: {
  list: { id: string; ownedBy?: string; contextWindow?: number }[];
  existing: string[];
  onOk: (ids: string[]) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const k = "mem.models";
  const [q, setQ] = useState("");
  const [picked, setPicked] = useState<string[]>(() => list.filter((m) => existing.includes(m.id)).map((m) => m.id));
  const shown = list.filter((m) => !q || m.id.toLowerCase().includes(q.toLowerCase()));
  const full = picked.length >= MAX_IMPORT;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-[600px]" zIndex="nested">
        <DialogHeader>
          <DialogTitle>{t(`${k}.importTitle`)}</DialogTitle>
          <p className="text-caption text-fg-2">{t(`${k}.importBody`, { count: list.length, max: MAX_IMPORT })}</p>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-2 px-6">
          <SearchField value={q} onValueChange={setQ} clearLabel={t(`${k}.clear`)} placeholder={t(`${k}.importSearch`)} aria-label={t(`${k}.importSearch`)} />
          <div className="flex items-center justify-between text-caption text-fg-3">
            <span>{t(`${k}.importPicked`, { count: picked.length })}</span>
            <Button variant="link" size="compact" onClick={() => setPicked([])}>
              {t(`${k}.clear`)}
            </Button>
          </div>
          <div className="max-h-[50vh] min-h-0 overflow-y-auto rounded-panel border border-border">
            {shown.length === 0 && <div className="px-3 py-6 text-center text-caption text-fg-3">{t(`${k}.importNone`)}</div>}
            {shown.map((m) => {
              const on = picked.includes(m.id);
              return (
                <label key={m.id} className={cn("flex h-9 cursor-pointer items-center gap-2.5 border-b border-border px-3 last:border-b-0 hover:bg-subtle", on && "bg-selected/60")}>
                  <Checkbox checked={on} disabled={!on && full} onCheckedChange={(v) => setPicked((p) => (v === true ? [...p, m.id] : p.filter((x) => x !== m.id)))} />
                  <span className="min-w-0 flex-1 truncate font-mono text-body">{m.id}</span>
                  {m.contextWindow ? <span className="text-caption text-fg-3">{formatTokens(m.contextWindow)}</span> : null}
                  {m.ownedBy && <span className="text-caption text-fg-3">{m.ownedBy}</span>}
                  {existing.includes(m.id) && <span className="rounded-[4px] bg-subtle px-1.5 text-[11px] text-fg-2">{t(`${k}.activated`)}</span>}
                </label>
              );
            })}
          </div>
        </div>
        <DialogFooter>
          <Button variant="neutral" size="compact" onClick={onClose}>
            {t(`${k}.cancel`)}
          </Button>
          <Button variant="solid" size="compact" onClick={() => onOk(picked)}>
            {t(`${k}.importOk`, { count: picked.length, max: MAX_IMPORT })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
