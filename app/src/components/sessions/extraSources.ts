// 08 第十节：自定义会话来源（sources/*.json）和钩子回写（captured/<agent>）产生的会话来源。
// 它们不在 SESSION_APP_IDS 里，会话页「全部」树和每小时整理的 Agent 勾选靠这里拿到 ID 和显示名。
import { useQuery } from "@tanstack/react-query";
import { memoriesApi } from "@/lib/api/memories";

const EMPTY: Record<string, string> = {};

/** 额外来源：provider id → 显示名（和设置里「自定义会话来源」共用一个查询，保存后自动刷新） */
export function useExtraSourceNames(): Record<string, string> {
  const q = useQuery({ queryKey: ["memory", "customSources"], queryFn: memoriesApi.customSources, staleTime: 60_000 });
  return q.data?.names ?? EMPTY;
}
