import type { AppId } from "@/lib/api/types";

/**
 * cc-switch 里 MCP / Skills 矩阵只列「应用」页设为显示的应用；智忆没有这项设置，全部列出。
 */
export function useVisibleAppIds<T extends AppId>(appIds: readonly T[]): T[] {
  return appIds as T[];
}
