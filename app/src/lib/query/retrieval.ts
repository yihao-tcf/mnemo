import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { retrievalApi, type SearchRequest } from "@/lib/api/retrieval";

export const retrievalKeys = {
  all: ["retrieval"] as const,
  status: ["retrieval", "status"] as const,
  search: (req: SearchRequest | null) => ["retrieval", "search", req] as const,
  inspect: (id?: string) => ["retrieval", "inspect", id] as const,
  traces: ["retrieval", "traces"] as const,
  trace: (id?: string) => ["retrieval", "trace", id] as const,
};

/** 索引、模型、调用记录数。同步进行中时每 1.5 秒刷新一次 */
export const useRetrievalStatus = () => {
  const queryClient = useQueryClient();
  // 桌面端：同步进度事件直接刷新
  useEffect(() => {
    let off: (() => void) | undefined;
    let disposed = false;
    listen("retrieval-sync-status", () => void queryClient.invalidateQueries({ queryKey: retrievalKeys.status }))
      .then((u) => (disposed ? u() : (off = u)))
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
  }, [queryClient]);
  return useQuery({
    queryKey: retrievalKeys.status,
    queryFn: retrievalApi.status,
    staleTime: 10_000,
    refetchOnWindowFocus: true,
    refetchInterval: (q) => (q.state.data?.index.running ? 1500 : false),
  });
};

export const useSearch = (req: SearchRequest | null) =>
  useQuery({
    queryKey: retrievalKeys.search(req),
    queryFn: () => retrievalApi.search(req!),
    enabled: Boolean(req?.query.trim()),
    staleTime: 30_000,
    placeholderData: (prev) => prev,
  });

export const useInspect = (id?: string) =>
  useQuery({ queryKey: retrievalKeys.inspect(id), queryFn: () => retrievalApi.inspect(id!), enabled: Boolean(id), staleTime: 30_000 });

/** 调用记录：Agent 随时可能在调用，切回窗口就刷新，打开时每 10 秒刷新 */
export const useTraces = (enabled = true) =>
  useQuery({ queryKey: retrievalKeys.traces, queryFn: () => retrievalApi.traces(), enabled, staleTime: 5_000, refetchOnWindowFocus: true, refetchInterval: enabled ? 10_000 : false });

export const useTrace = (id?: string) =>
  useQuery({ queryKey: retrievalKeys.trace(id), queryFn: () => retrievalApi.trace(id!), enabled: Boolean(id), staleTime: 5_000, refetchOnWindowFocus: true });
