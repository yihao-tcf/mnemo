// cc-switch `useSettings` 的精简版：只给 Skills「存储与同步」对话框用，
// 读写 Skill 的存放位置和同步方式（存在智忆的用量库里，见后端 `settings::get_skill_sync_method`）。
import { invoke } from "@tauri-apps/api/core";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { SkillStorageLocation, SkillSyncMethod } from "@/types";

export interface SkillSettings {
  skillSyncMethod?: SkillSyncMethod;
  skillStorageLocation?: SkillStorageLocation;
}

const KEY = ["skillSettings"];

export function useSettings(_options?: { loadDirectories?: boolean; loadMetadata?: boolean }) {
  const queryClient = useQueryClient();
  const { data: settings } = useQuery({
    queryKey: KEY,
    queryFn: () => invoke<SkillSettings>("get_skill_settings"),
  });
  const updateSettings = (patch: Partial<SkillSettings>) => {
    queryClient.setQueryData<SkillSettings>(KEY, (prev) => ({ ...prev, ...patch }));
  };
  const autoSaveSettings = async (patch: Partial<SkillSettings>) => {
    if (patch.skillSyncMethod) {
      await invoke("set_skill_sync_method", { method: patch.skillSyncMethod });
    }
    await queryClient.invalidateQueries({ queryKey: KEY });
  };
  return { settings, updateSettings, autoSaveSettings };
}
