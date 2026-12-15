// 设置接口还带了各 Agent 目录；这里共用同一个查询（键 ["settings"]）只取出 settings，给用量组件用。
import { useQuery } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";

export const useSettingsQuery = () =>
  useQuery({
    queryKey: ["settings"],
    queryFn: settingsApi.get,
    select: (payload) => payload.settings,
  });
