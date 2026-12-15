// 对话输入框底部：当前用的模型（可切换）+ 思考设置（关闭 / 开启 / 思考强度）。
// 改的是「设置 → 模型 → 模型分工」里的对话模型（assistantModel）和对话思考（assistantThinking），下一条消息起生效。
import { useQueryClient } from "@tanstack/react-query";
import { Brain, Check, ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { orderProviders, useProviders } from "@/components/models/ModelSettings";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { EFFORTS, thinkingControlOf, type AiModelConfig, type Effort } from "@/lib/ai/ai";
import type { LlmProvider, ModelRef } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

/** 没检测过强度时给的几档 */
const DEFAULT_EFFORTS: Effort[] = ["low", "medium", "high"];

/** 这个模型能选的思考设置：none = 不支持思考；always = 一直思考（不能关）；choices = 可选的强度（空 = 只有开 / 关） */
function thinkingOptions(model: AiModelConfig | undefined, provider: LlmProvider | undefined) {
  const support = model?.reasoning ?? "none";
  if (!model || !provider || support === "none") return { support: "none" as const, efforts: [] as Effort[] };
  const control = thinkingControlOf(model, provider.thinkingStyle);
  const efforts = control === "effort" ? (model.efforts?.length ? EFFORTS.filter((e) => model.efforts!.includes(e)) : DEFAULT_EFFORTS) : [];
  return { support, efforts };
}

const triggerCls =
  "flex h-7 max-w-[240px] items-center gap-1 rounded-control px-2 text-caption text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 data-[state=open]:bg-subtle data-[state=open]:text-fg-1 disabled:opacity-50";

export function ChatModelBar({ disabled }: { disabled?: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const k = "work.chat.model";
  const providers = useProviders();
  const { memory, update } = useMemorySettings();
  if (!memory) return null;

  const list = orderProviders(providers.data ?? [], memory.providerOrder)
    .filter((p) => p.enabled)
    .map((p) => ({ ...p, models: p.models.filter((m) => m.modelType !== "embedding") }))
    .filter((p) => p.models.length);
  // 没单独选对话模型时用日汇总模型
  const current: ModelRef | null | undefined = memory.assistantModel ?? memory.summaryModel;
  const provider = list.find((p) => p.id === current?.providerId);
  const model = provider?.models.find((m) => m.id === current?.modelId);
  const { support, efforts } = thinkingOptions(model, provider);
  const rawThinking = memory.assistantThinking ?? "off";
  // 一直思考的模型不允许显示「不思考」
  const thinking =
    support === "always" && rawThinking === "off"
      ? efforts.length
        ? efforts.includes("medium")
          ? "medium"
          : efforts[0]
        : "on"
      : rawThinking;

  const save = (patch: Parameters<typeof update>[0]) =>
    void update(patch)
      .then(() => queryClient.invalidateQueries({ queryKey: ["chat", "history"] }))
      .catch((e) => toast.error(extractErrorMessage(e)));
  const pickModel = (p: LlmProvider, m: AiModelConfig) => {
    const next = thinkingOptions(m, p);
    // 换模型后思考设置要还能用：不支持思考就关掉；强度不在新模型的档位里就换成最接近的
    let nextThinking = thinking;
    if (next.support === "none") nextThinking = "off";
    else if (next.support === "always" && nextThinking === "off") nextThinking = next.efforts.length ? (next.efforts.includes("medium") ? "medium" : next.efforts[0]) : "on";
    else if (nextThinking !== "off" && nextThinking !== "on" && !next.efforts.includes(nextThinking as Effort)) nextThinking = next.efforts.length ? next.efforts[next.efforts.length - 1] : "on";
    else if (nextThinking === "on" && next.efforts.length) nextThinking = next.efforts.includes("medium") ? "medium" : next.efforts[0];
    save({ assistantModel: { providerId: p.id, modelId: m.id }, assistantThinking: nextThinking });
  };

  const thinkingLabel = thinking === "off" ? t(`${k}.thinkingOff`) : thinking === "on" ? t(`${k}.thinkingOn`) : t(`${k}.effort.${thinking}`);
  const modelName = model ? model.displayName || model.id : current ? current.modelId : t(`${k}.none`);

  return (
    <div className="flex min-w-0 items-center gap-0.5">
      <DropdownMenu>
        <HoverTip content={provider ? `${provider.name} · ${model?.id ?? current?.modelId}` : t(`${k}.pick`)}>
          <DropdownMenuTrigger asChild disabled={disabled}>
            <button type="button" className={triggerCls} aria-label={t(`${k}.pick`)}>
              <span className="truncate">{modelName}</span>
              <ChevronDown className="h-3 w-3 shrink-0" />
            </button>
          </DropdownMenuTrigger>
        </HoverTip>
        <DropdownMenuContent align="end" side="top" className="max-h-[360px] w-64 overflow-y-auto">
          {list.length === 0 && <div className="px-2 py-1.5 text-caption text-fg-3">{t(`${k}.empty`)}</div>}
          {list.map((p, i) => (
            <div key={p.id}>
              {i > 0 && <DropdownMenuSeparator />}
              <DropdownMenuLabel className="text-[11px] font-normal text-fg-3">{p.name}</DropdownMenuLabel>
              {p.models.map((m) => {
                const active = p.id === current?.providerId && m.id === current?.modelId;
                return (
                  <DropdownMenuItem key={m.id} onSelect={() => pickModel(p, m)} className="gap-2">
                    <span className="min-w-0 flex-1 truncate">{m.displayName || m.id}</span>
                    {m.reasoning && m.reasoning !== "none" && <Brain className="h-3 w-3 shrink-0 text-fg-3" aria-label={t(`${k}.canThink`)} />}
                    <Check className={cn("h-3.5 w-3.5 shrink-0", active ? "opacity-100" : "opacity-0")} />
                  </DropdownMenuItem>
                );
              })}
            </div>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
      {support !== "none" && (
        <DropdownMenu>
          <HoverTip content={t(`${k}.thinking`)}>
            <DropdownMenuTrigger asChild disabled={disabled}>
              <button type="button" className={cn(triggerCls, thinking !== "off" && "text-action-text")} aria-label={t(`${k}.thinking`)}>
                <Brain className="h-3.5 w-3.5 shrink-0" strokeWidth={1.7} />
                <span>{thinkingLabel}</span>
                <ChevronDown className="h-3 w-3 shrink-0" />
              </button>
            </DropdownMenuTrigger>
          </HoverTip>
          <DropdownMenuContent align="end" side="top" className="w-44">
            <DropdownMenuLabel className="text-[11px] font-normal text-fg-3">{t(`${k}.thinking`)}</DropdownMenuLabel>
            {support !== "always" && <ThinkingItem value="off" label={t(`${k}.thinkingOff`)} current={thinking} onPick={(v) => save({ assistantThinking: v })} />}
            {efforts.length === 0 && <ThinkingItem value="on" label={t(`${k}.thinkingOn`)} current={thinking} onPick={(v) => save({ assistantThinking: v })} />}
            {efforts.map((e) => (
              <ThinkingItem key={e} value={e} label={t(`${k}.effort.${e}`)} current={thinking} onPick={(v) => save({ assistantThinking: v })} />
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </div>
  );
}

function ThinkingItem({ value, label, current, onPick }: { value: string; label: string; current: string; onPick: (v: string) => void }) {
  return (
    <DropdownMenuItem onSelect={() => onPick(value)} className="gap-2">
      <span className="flex-1">{label}</span>
      <Check className={cn("h-3.5 w-3.5", current === value ? "opacity-100" : "opacity-0")} />
    </DropdownMenuItem>
  );
}
