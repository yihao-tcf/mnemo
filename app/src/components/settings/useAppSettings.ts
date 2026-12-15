import { useQuery, useQueryClient } from "@tanstack/react-query";
import { settingsApi, type AppSettings, type AppSettingsPayload } from "@/lib/api";
import type { McpSettings, RetrievalSettings } from "@/lib/api/settings";
import type { MemorySettings } from "@/lib/api/memories";

/** 设置查询与保存（通用开关即时保存，目录要点「保存」） */
export function useAppSettings() {
  const queryClient = useQueryClient();
  const query = useQuery({ queryKey: ["settings"], queryFn: settingsApi.get });
  const save = async (next: AppSettings): Promise<AppSettingsPayload> => {
    const saved = await settingsApi.save(next);
    queryClient.setQueryData(["settings"], saved);
    return saved;
  };
  return { query, save, queryClient };
}

/** 检索 / MCP 设置：读出来就是补齐默认值的完整结构（后端保证），改一项即时保存 */
export function useRetrievalSettings() {
  const { query, save, queryClient } = useAppSettings();
  const settings = query.data?.settings;
  const retrieval = settings?.retrieval;
  const update = async (patch: Partial<RetrievalSettings>) => {
    if (!settings || !retrieval) return;
    await save({ ...settings, retrieval: { ...retrieval, ...patch } });
  };
  const updateMcp = async (patch: Partial<McpSettings>) => {
    if (!settings || !retrieval) return;
    await save({ ...settings, retrieval: { ...retrieval, mcp: { ...retrieval.mcp, ...patch } } });
  };
  return { query, retrieval, update, updateMcp, queryClient };
}

/** 记忆设置（按天汇总、模型分工、自动召回）：改一项即时保存 */
export function useMemorySettings() {
  const { query, save, queryClient } = useAppSettings();
  const settings = query.data?.settings;
  const memory = settings?.memory;
  const update = async (patch: Partial<MemorySettings>) => {
    if (!settings || !memory) return;
    await save({ ...settings, memory: { ...memory, ...patch } });
  };
  const updateRecall = async (patch: Partial<MemorySettings["recall"]>) => {
    if (!settings || !memory) return;
    await save({ ...settings, memory: { ...memory, recall: { ...memory.recall, ...patch } } });
  };
  return { query, memory, update, updateRecall, queryClient };
}
