import { useQuery } from "@tanstack/react-query";
import { memoryApi } from "@/lib/api";

/**
 * Agent 记忆的数据层。刷新时机同会话列表：30 秒内视为新鲜，
 * 过期后切回窗口时自动重新读取；页面上另有「重新读取」按钮。
 */
export const memoryKeys = {
  all: ["memory"] as const,
  list: ["memory", "list"] as const,
  document: (path?: string) => ["memory", "document", path] as const,
};

export const MEMORY_STALE_MS = 30 * 1000;

export const useMemoryList = (enabled = true) =>
  useQuery({
    queryKey: memoryKeys.list,
    queryFn: memoryApi.list,
    enabled,
    staleTime: MEMORY_STALE_MS,
    refetchOnWindowFocus: true,
  });

export const useMemoryDocument = (path?: string) =>
  useQuery({
    queryKey: memoryKeys.document(path),
    queryFn: () => memoryApi.read(path!),
    enabled: Boolean(path),
    staleTime: MEMORY_STALE_MS,
    refetchOnWindowFocus: true,
  });
