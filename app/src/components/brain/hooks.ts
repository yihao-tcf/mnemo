// 记忆相关页面共用的数据钩子
import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { brainApi } from "@/lib/api/brain";
import { memoriesApi, type MemoryItem } from "@/lib/api/memories";

/** Agent 原生记忆里被离线 Dreaming 判为「与事实不符」的条目，按原生文件路径分组（多条目文件的 `路径#序号` 归到文件） */
export function useNativeMismatches(enabled = true) {
  const q = useQuery({
    queryKey: ["memory", "nativeMismatches"],
    queryFn: () => memoriesApi.list({ owners: ["agent_native"], verify: "fact_mismatch", status: "all", limit: 500 }),
    enabled,
    staleTime: 30_000,
  });
  return useMemo(() => {
    const map = new Map<string, MemoryItem[]>();
    for (const m of q.data?.items ?? []) {
      if (!m.nativePath) continue;
      const file = m.nativePath.replace(/#\d+$/, "");
      map.set(file, [...(map.get(file) ?? []), m]);
    }
    return map;
  }, [q.data]);
}

/** Dreaming 状态（导航栏呼吸灯、工作台简报共用；运行时 3 秒刷新一次） */
export function useDreamStatus() {
  return useQuery({
    queryKey: ["brain", "dream", "status"],
    queryFn: brainApi.dreamStatus,
    refetchInterval: (q) => (q.state.data?.running ? 3000 : 30_000),
  });
}
