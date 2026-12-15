// 模型设置弹窗：上下文窗口、最大输出、能力、思考控制与档位、检测模型能力、恢复检测结果。
import { Check, FlaskConical, Loader2, Undo2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { EFFORTS, EFFORT_LABEL, formatTokens, parseTokens, thinkingControlOf, type AiModelConfig, type AiProviderType, type Effort, type ModelProbe, type ThinkingControl, type ThinkingStyle } from "@/lib/ai/ai";
import { memoriesApi, type LlmProviderInput } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const CONTEXT_CHIPS = [128_000, 200_000, 256_000, 500_000, 1_000_000];
const OUTPUT_CHIPS = [8192, 32_768, 65_536, 131_072];

/** 检测结果里的能力简写：✓ 支持、✗ 不支持、? 没能判断 */
export function probeSummary(p: Pick<ModelProbe, "images" | "tools" | "reasoning">): string {
  const mark = (v: boolean | null | undefined): string => (v === true ? "✓" : v === false ? "✗" : "?");
  return `${mark(p.images)}图 ${mark(p.tools)}工具 ${mark(p.reasoning === null || p.reasoning === undefined ? null : p.reasoning !== "none")}思考`;
}

/** 把检测结果套到模型配置上（没能判断的项保持原样） */
function applyProbe(m: AiModelConfig, p: ModelProbe): AiModelConfig {
  const next: AiModelConfig = { ...m };
  if (p.contextWindow) {
    next.contextWindow = p.contextWindow;
    if (next.maxOutput > p.contextWindow) next.maxOutput = Math.min(next.maxOutput, Math.floor(p.contextWindow / 2));
  }
  if (p.images !== null) next.supportsImages = p.images;
  if (p.images && p.imageFormat) next.imageFormat = p.imageFormat === "base64" ? "base64" : null;
  if (p.tools !== null) next.supportsTools = p.tools;
  if (p.reasoning) next.reasoning = p.reasoning;
  if (p.reasoning && p.reasoning !== "none") {
    if (p.efforts?.length) {
      next.efforts = [...p.efforts];
      next.thinkingControl = "effort";
    } else if (p.thinkingControl === "toggle" && !next.efforts?.length) next.thinkingControl = "toggle";
  }
  return next;
}

function matchesProbe(m: AiModelConfig, p: ModelProbe): boolean {
  const a = applyProbe(m, p);
  return (
    a.contextWindow === m.contextWindow &&
    !!a.supportsImages === !!m.supportsImages &&
    (a.supportsTools ?? null) === (m.supportsTools ?? null) &&
    (a.reasoning ?? "none") === (m.reasoning ?? "none") &&
    JSON.stringify(a.efforts ?? null) === JSON.stringify(m.efforts ?? null)
  );
}

export function ModelDialog({
  model,
  existingIds,
  providerType,
  thinkingStyle,
  probeTarget,
  onOk,
  onClose,
}: {
  model: AiModelConfig | null;
  existingIds: string[];
  providerType: AiProviderType;
  thinkingStyle: ThinkingStyle;
  probeTarget: () => { id: string | null; input: LlmProviderInput } | null;
  onOk: (m: AiModelConfig) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const k = "mem.models";
  const [draft, setDraft] = useState<AiModelConfig>(() => model ?? { id: "", contextWindow: 128_000, maxOutput: 8192, reasoning: "none" });
  const [ctxText, setCtxText] = useState(() => formatTokens(draft.contextWindow));
  const [outText, setOutText] = useState(() => formatTokens(draft.maxOutput));
  const [probing, setProbing] = useState(false);
  const [more, setMore] = useState(false);
  const isNew = !model;
  const anthropic = providerType === "ANTHROPIC";
  const thinking = (draft.reasoning ?? "none") !== "none";
  const embedding = draft.modelType === "embedding";
  const control = thinkingControlOf(draft, thinkingStyle);
  const set = (patch: Partial<AiModelConfig>) => setDraft((d) => ({ ...d, ...patch }));
  const ctx = ctxText === formatTokens(draft.contextWindow) ? draft.contextWindow : parseTokens(ctxText);
  const out = outText === formatTokens(draft.maxOutput) ? draft.maxOutput : parseTokens(outText);
  const idTaken = !!draft.id.trim() && existingIds.includes(draft.id.trim()) && draft.id.trim() !== model?.id;
  const probe = draft.probe ?? null;
  const restorable = useMemo(() => !!probe && !matchesProbe(draft, probe), [draft, probe]);
  const levels: Effort[] = control === "budget" ? EFFORTS.filter((e) => e !== "minimal") : [...EFFORTS];

  const toggleEffort = (e: Effort) => {
    const cur = draft.efforts ?? [];
    const next = cur.includes(e) ? cur.filter((x) => x !== e) : EFFORTS.filter((x) => x === e || cur.includes(x));
    set({ efforts: next.length ? next : null, effort: draft.effort && next.includes(draft.effort) ? draft.effort : null });
  };

  const runProbe = async () => {
    const id = draft.id.trim();
    if (!id) return void toast.warning(t(`${k}.probeNeedId`));
    const target = probeTarget();
    if (!target) return void toast.warning(t(`${k}.probeNeedKey`));
    setProbing(true);
    try {
      const r = await memoriesApi.probeModel(target.id, target.input, id);
      if (!r.ok) {
        toast.error(t(`${k}.probeFailed`, { id, reason: r.notes?.connect ?? "连接失败" }));
        return;
      }
      const { ok: _ok, latencyMs, reply: _reply, requests, ...p } = r;
      const base = { ...draft, contextWindow: ctx && !Number.isNaN(ctx) ? ctx : draft.contextWindow, maxOutput: out && !Number.isNaN(out) ? out : draft.maxOutput };
      const next = { ...applyProbe(base, p), probe: p };
      setDraft(next);
      setCtxText(formatTokens(next.contextWindow));
      setOutText(formatTokens(next.maxOutput));
      const levelsText = p.efforts?.length ? `；${p.efforts.map((e) => EFFORT_LABEL[e]).join(" / ")}` : "";
      toast.success(t(`${k}.probeOk`, { id, summary: probeSummary(p) + levelsText, requests, ms: latencyMs }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setProbing(false);
    }
  };

  const submit = () => {
    const id = draft.id.trim();
    if (!id) return void toast.warning(t(`${k}.idRequired`));
    if (idTaken) return void toast.warning(t(`${k}.idTaken`, { id }));
    if (ctx === null || Number.isNaN(ctx)) return void toast.warning(t(`${k}.ctxInvalid`));
    if (out === null || Number.isNaN(out)) return void toast.warning(t(`${k}.outInvalid`));
    if (out > ctx) return void toast.warning(t(`${k}.outTooBig`));
    onOk({ ...draft, id, contextWindow: ctx, maxOutput: out, displayName: draft.displayName?.trim() || undefined });
  };

  const notes = probe?.notes ?? {};
  return (
    <Dialog open onOpenChange={(o) => !o && !probing && onClose()}>
      <DialogContent className="max-w-[640px]" zIndex="nested" onInteractOutside={(e) => e.preventDefault()}>
        <DialogHeader className="flex-row items-center gap-2 border-b border-border pb-3">
          <DialogTitle className="min-w-0 flex-1">
            {isNew ? (
              <input
                autoFocus
                value={draft.id}
                onChange={(e) => set({ id: e.target.value })}
                placeholder={t(`${k}.dlgIdPlaceholder`)}
                aria-invalid={idTaken}
                className={cn("w-full bg-transparent font-mono text-title outline-none placeholder:font-sans placeholder:text-fg-3", idTaken && "text-danger-text")}
              />
            ) : (
              <span className="block truncate font-mono">{draft.id}</span>
            )}
          </DialogTitle>
          {restorable && (
            <Button
              size="compact"
              variant="neutral"
              onClick={() => {
                if (!probe) return;
                const next = { ...applyProbe(draft, probe), probe };
                setDraft(next);
                setCtxText(formatTokens(next.contextWindow));
                setOutText(formatTokens(next.maxOutput));
              }}
            >
              <Undo2 className="h-3.5 w-3.5" />
              {t(`${k}.probeRestore`)}
            </Button>
          )}
          {!embedding && <HoverTip content={t(`${k}.probeTip`)}>
            <Button size="compact" variant="neutral" className="rounded-full" disabled={probing} onClick={() => void runProbe()}>
              {probing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <FlaskConical className="h-3.5 w-3.5" />}
              {probing ? t(`${k}.probing`) : t(`${k}.probe`)}
            </Button>
          </HoverTip>}
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-4 overflow-y-auto px-6 py-4">
          <div className="flex items-center justify-between gap-3">
            <span className="flex flex-col">
              <span className="text-caption font-medium text-fg-2">{t(`${k}.modelType`)}</span>
              <span className="text-caption text-fg-3">{embedding ? t(`${k}.modelTypeEmbeddingHint`) : t(`${k}.modelTypeChatHint`)}</span>
            </span>
            <SegmentedControl<"chat" | "embedding">
              size="sm"
              aria-label={t(`${k}.modelType`)}
              value={embedding ? "embedding" : "chat"}
              onValueChange={(v) => {
                const next = v === "embedding" ? { modelType: "embedding" as const, reasoning: "none" as const, supportsImages: false, supportsTools: false } : { modelType: null, supportsTools: null };
                set(next);
                if (v === "embedding" && isNew) {
                  setCtxText("8K");
                  setOutText("1K");
                }
              }}
              items={[
                { value: "chat", label: t(`${k}.modelTypeChat`) },
                { value: "embedding", label: t(`${k}.modelTypeEmbedding`) },
              ]}
            />
          </div>
          <Field label={t(`${k}.context`)} hint={t(`${k}.contextHint`) + (notes.context ? `（${notes.context}）` : "")}>
            <TokenInput value={ctxText} onChange={setCtxText} invalid={ctx !== null && Number.isNaN(ctx)} chips={CONTEXT_CHIPS} current={ctx} placeholder="128K" />
          </Field>
          <Field label={t(`${k}.maxOutput`)}>
            <TokenInput value={outText} onChange={setOutText} invalid={out !== null && Number.isNaN(out)} chips={OUTPUT_CHIPS} current={out} placeholder="8K" />
          </Field>

          {!embedding && (
          <div className="rounded-panel border border-border p-3.5">
            <div className="mb-2 text-body font-medium">{t(`${k}.caps`)}</div>
            <div className="flex flex-wrap gap-2">
              <Chip on={!!draft.supportsImages} onClick={() => set({ supportsImages: !draft.supportsImages })}>{t(`${k}.capImagesFull`)}</Chip>
              <Chip on={draft.supportsTools !== false} onClick={() => set({ supportsTools: draft.supportsTools === false ? null : false })}>{t(`${k}.capToolsFull`)}</Chip>
              <Chip on={thinking} onClick={() => set({ reasoning: thinking ? "none" : "optional" })}>{t(`${k}.capThinkingFull`)}</Chip>
            </div>
            {(notes.images || notes.tools) && (
              <div className="mt-2 text-caption text-fg-3">
                {notes.images && <div>{t(`${k}.capImagesFull`)}：{notes.images}</div>}
                {notes.tools && <div>{t(`${k}.capToolsFull`)}：{notes.tools}</div>}
              </div>
            )}
            {draft.supportsImages && !anthropic && (
              <div className="mt-3 flex items-center justify-between gap-3">
                <span className="text-caption text-fg-2">{t(`${k}.imageFormat`)}</span>
                <SegmentedControl<"data-url" | "base64">
                  size="sm"
                  aria-label={t(`${k}.imageFormat`)}
                  value={draft.imageFormat === "base64" ? "base64" : "data-url"}
                  onValueChange={(v) => set({ imageFormat: v === "base64" ? "base64" : null })}
                  items={[
                    { value: "data-url", label: "Data URL" },
                    { value: "base64", label: "Base64" },
                  ]}
                />
              </div>
            )}
          </div>
          )}

          {thinking && !embedding && (
            <div className="rounded-panel border border-border p-3.5">
              <div className="mb-1 flex items-center justify-between gap-3">
                <span className="text-body font-medium">{t(`${k}.thinking`)}</span>
                <SegmentedControl<ThinkingControl>
                  size="sm"
                  aria-label={t(`${k}.thinking`)}
                  value={control}
                  onValueChange={(v) => set({ thinkingControl: v })}
                  items={[
                    { value: "effort", label: t(`${k}.controlEffort`) },
                    { value: "budget", label: t(`${k}.controlBudget`) },
                    { value: "toggle", label: t(`${k}.controlToggle`) },
                  ]}
                />
              </div>
              <div className="text-caption text-fg-3">{t(`${k}.control${control[0].toUpperCase()}${control.slice(1)}Hint`)}</div>
              <div className="mb-1.5 mt-3 text-caption text-fg-2">{t(`${k}.levels`)}</div>
              <div className="flex flex-wrap gap-2">
                <Chip on disabled>{t(`${k}.levelAuto`)}</Chip>
                <HoverTip content={t(`${k}.levelOffTip`)}>
                  <Chip on={draft.reasoning === "optional"} onClick={() => set({ reasoning: draft.reasoning === "optional" ? "always" : "optional" })}>
                    {t(`${k}.levelOff`)}
                  </Chip>
                </HoverTip>
                {control !== "toggle" &&
                  levels.map((e) => (
                    <Chip key={e} on={!!draft.efforts?.includes(e)} onClick={() => toggleEffort(e)}>
                      {EFFORT_LABEL[e]}
                    </Chip>
                  ))}
              </div>
              {notes.thinking && <div className="mt-2 text-caption text-fg-3">{notes.thinking}</div>}
              {control === "budget" && (
                <div className="mt-3 flex items-center justify-between gap-3">
                  <span className="text-caption text-fg-2">{t(`${k}.budget`)}</span>
                  <Input
                    className="w-32"
                    inputMode="numeric"
                    placeholder="8192"
                    value={draft.thinkingBudget ?? ""}
                    onChange={(e) => set({ thinkingBudget: e.target.value ? Math.max(1024, Number(e.target.value) || 1024) : null })}
                  />
                </div>
              )}
            </div>
          )}

          <button type="button" className="self-start text-caption text-action-text hover:underline" onClick={() => setMore((v) => !v)}>
            {more ? t(`${k}.moreHide`) : t(`${k}.more`)}
          </button>
          {more && (
            <div className="grid grid-cols-2 gap-3">
              <Field label={t(`${k}.displayName`)}>
                <Input placeholder={t(`${k}.displayNamePlaceholder`)} value={draft.displayName ?? ""} onChange={(e) => set({ displayName: e.target.value })} />
              </Field>
              {thinking && control !== "toggle" && (
                <Field label={t("mem.models.thinking")}>
                  <Select value={draft.effort ?? "_"} onValueChange={(v) => set({ effort: v === "_" ? null : (v as Effort) })}>
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="_">{t(`${k}.defaultValue`)}</SelectItem>
                      {(draft.efforts?.length ? draft.efforts : levels).map((e) => (
                        <SelectItem key={e} value={e}>
                          {EFFORT_LABEL[e]}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </Field>
              )}
              <Field label={t(`${k}.temperature`)}>
                <NumInput value={draft.temperature ?? null} onChange={(v) => set({ temperature: v })} placeholder={t(`${k}.defaultValue`)} />
              </Field>
              <Field label={t(`${k}.topP`)}>
                <NumInput value={draft.topP ?? null} onChange={(v) => set({ topP: v })} placeholder={t(`${k}.defaultValue`)} />
              </Field>
            </div>
          )}
        </div>
        <DialogFooter className="border-t border-border">
          <Button variant="neutral" size="compact" onClick={onClose}>
            {t(`${k}.cancel`)}
          </Button>
          <Button variant="solid" size="compact" onClick={submit}>
            {t(`${k}.ok`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1.5">
      <span className="text-caption font-medium text-fg-2">{label}</span>
      {children}
      {hint && <span className="text-caption text-fg-3">{hint}</span>}
    </label>
  );
}

function TokenInput({ value, onChange, invalid, chips, current, placeholder }: { value: string; onChange: (v: string) => void; invalid: boolean; chips: number[]; current: number | null; placeholder: string }) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Input className="w-28" value={value} aria-invalid={invalid} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
      {chips.map((n) => (
        <button
          key={n}
          type="button"
          onClick={() => onChange(formatTokens(n))}
          className={cn("h-7 rounded-control border px-2.5 text-caption transition-colors", current === n ? "border-action bg-action/10 text-fg-1" : "border-border text-fg-2 hover:bg-subtle")}
        >
          {formatTokens(n)}
        </button>
      ))}
    </div>
  );
}

function NumInput({ value, onChange, placeholder }: { value: number | null; onChange: (v: number | null) => void; placeholder?: string }) {
  const [text, setText] = useState(value === null ? "" : String(value));
  return (
    <Input
      inputMode="decimal"
      placeholder={placeholder}
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        const n = Number(e.target.value);
        onChange(e.target.value.trim() === "" || Number.isNaN(n) ? null : n);
      }}
    />
  );
}

export function Chip({ on, onClick, disabled, children }: { on: boolean; onClick?: () => void; disabled?: boolean; children: ReactNode }) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      aria-pressed={on}
      className={cn(
        "inline-flex h-7 items-center gap-1 rounded-full border px-3 text-caption transition-colors disabled:cursor-default",
        on ? "border-action bg-action/10 text-fg-1" : "border-border text-fg-2 hover:bg-subtle",
        disabled && "opacity-70",
      )}
    >
      {on && <Check className="h-3 w-3" />}
      {children}
    </button>
  );
}
