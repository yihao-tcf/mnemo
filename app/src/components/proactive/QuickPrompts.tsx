// 对话页输入框上方的快捷问句（09 第十节第 3 小节），最多 4 个，点击直接发送：
//   - 状态问句（规则，零 Token）：按需要你 / 简报 / 进行中的事 / 此刻生成；24 小时内问过的同一句不再出（后端过滤）；
//   - 意图问句：最近一条回答末尾的 <followups>（或推送消息下面的问句），先放它们，不够 4 个用状态问句补；
//   - 空对话或新话题只显示状态问句；输入框里有字时收起。带 link 的问句（「打开主动页」）点了直接跳转。
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { followupText, proactiveApi, type Followup } from "@/lib/api/proactive";
import { cn } from "@/lib/utils";
import { PRO_KEY } from "./common";

export function useStatePrompts(enabled = true) {
  return useQuery({ queryKey: [...PRO_KEY, "quick"], queryFn: proactiveApi.quickPrompts, enabled, refetchInterval: 120_000 });
}

export function QuickPrompts({
  intent,
  hidden,
  disabled,
  onPick,
  onLink,
}: {
  /** 意图问句：最近一条回答 / 推送消息下面的；空数组 = 空对话或新话题 */
  intent: Followup[];
  hidden: boolean;
  disabled?: boolean;
  onPick: (text: string) => void;
  onLink: (url: string) => void;
}) {
  const { t } = useTranslation();
  const state = useStatePrompts();
  const picks: { text: string; link?: string; kind: "intent" | "state" }[] = [];
  for (const f of intent) {
    if (picks.length >= 4) break;
    picks.push({ text: followupText(f), link: typeof f === "string" ? undefined : f.link, kind: "intent" });
  }
  for (const s of state.data?.prompts ?? []) {
    if (picks.length >= 4) break;
    if (!picks.some((p) => p.text === s)) picks.push({ text: s, kind: "state" });
  }
  if (!picks.length) return null;
  return (
    <div
      role="group"
      aria-label={intent.length ? t("pro.quick.intent") : t("pro.quick.state")}
      aria-hidden={hidden || undefined}
      className={cn("flex flex-wrap gap-1.5 overflow-hidden px-0.5 transition-[opacity,max-height] duration-150", hidden ? "pointer-events-none max-h-0 opacity-0" : "max-h-[80px] pb-2 opacity-100")}
    >
      {picks.map((p) => (
        <button
          key={p.text}
          type="button"
          disabled={disabled}
          tabIndex={hidden ? -1 : 0}
          onClick={() => (p.link ? onLink(p.link) : onPick(p.text))}
          className="flex h-[30px] max-w-full items-center gap-1.5 rounded-full border border-border bg-surface px-3 text-[12.5px] text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
        >
          <span aria-hidden="true" className={cn("h-1.5 w-1.5 shrink-0 rounded-full", p.kind === "intent" ? "bg-direct-text" : "bg-action")} />
          <span className="truncate">{p.text}</span>
        </button>
      ))}
    </div>
  );
}
