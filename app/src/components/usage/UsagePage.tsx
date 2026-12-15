// 用量统计页（移植自 cc-switch，MIT）。
// 智忆：放在工作台的「Token 用量」位置；设置存在智忆的 settings.json（`usageDashboardRefreshIntervalMs`、
// `sessionAutoSyncEnabled`、`usageDisplay`），用 `useAppSettings` 读写。没有本地路由，不传 onOpenRoutingSettings。
import { useAppSettings } from "@/components/settings/useAppSettings";
import { useAutoExchangeRates } from "@/hooks/useAutoExchangeRates";
import type { AppSettings } from "@/lib/api/settings";
import type { AppTypeFilter } from "@/types/usage";
import { toast } from "@/lib/toast";
import { useTranslation } from "react-i18next";
import { UsageDashboard } from "./UsageDashboard";

interface UsagePageProps {
  initialAppType?: AppTypeFilter;
  /** 嵌在工作台里（见 UsageDashboard 的 embedded） */
  embedded?: boolean;
}

export function UsagePage({ initialAppType, embedded }: UsagePageProps = {}) {
  const { t } = useTranslation();
  const { query, save: saveAll } = useAppSettings();
  const settings = query.data?.settings;

  const save = async (updates: Partial<AppSettings>) => {
    if (!settings) return false;
    try {
      await saveAll({ ...settings, ...updates });
      return true;
    } catch (error) {
      toast.error(t("mnemo.settings.saveFailed", { error: String(error), defaultValue: `保存设置失败：${String(error)}` }));
      return false;
    }
  };

  // 自动模式的汇率：进用量页时过期就取一次，取到后写回设置
  useAutoExchangeRates(settings?.usageDisplay, (usageDisplay) => save({ usageDisplay }), settings != null);

  return (
    <UsageDashboard
      refreshIntervalMs={settings?.usageDashboardRefreshIntervalMs}
      onRefreshIntervalChange={(usageDashboardRefreshIntervalMs) => save({ usageDashboardRefreshIntervalMs })}
      sessionAutoSyncEnabled={settings?.sessionAutoSyncEnabled ?? true}
      settingsReady={settings != null}
      onSessionAutoSyncEnabledChange={(sessionAutoSyncEnabled) => save({ sessionAutoSyncEnabled })}
      initialAppType={initialAppType}
      usageDisplay={settings?.usageDisplay}
      onUsageDisplayChange={(usageDisplay) => save({ usageDisplay })}
      embedded={embedded}
    />
  );
}
