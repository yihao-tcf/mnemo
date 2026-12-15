// 设置 → 记忆：和记忆本身有关的配置放在一处。
//   写入与遗忘 —— 写入（在记忆中包含敏感话题，默认关）、遗忘曲线（08）、自动清理（05）
//   自动召回 —— 每次提问召回的参数与最近记录（各 Agent 的钩子开关和自检仍在「连接器中心 → 生命周期钩子」）
// 遗忘曲线和自动清理在 Dreaming「计划配置」里也有入口，改的是同一份配置。
// 每日笔记的提取、Dreaming 的计划不在这里：分别在「笔记日历」的设置弹窗和 Dreaming 中心里。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, RefreshCw } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ForgettingBlock } from "@/components/memories/ForgettingSettings";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { memoriesApi, type HygieneReport } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";

export function MemoryManageSettings() {
  return (
    <>
      <WriteBlock />
      <ForgettingBlock />
      <HygieneBlock />
    </>
  );
}

/** 写入：敏感个人话题默认不记（Agent / 模型 / Dreaming 写的被拦下；人工写的、导入的、各 Agent 原生记忆不拦） */
function WriteBlock() {
  const { t } = useTranslation();
  const k = "mnemo.memorySettings.write";
  const { memory, update } = useMemorySettings();
  return (
    <SettingsBlock title={t(`${k}.title`)}>
      <SettingsCard>
        <SettingsSwitchRow
          label={t(`${k}.sensitive`)}
          description={t(`${k}.sensitiveDesc`)}
          help={{ title: t(`${k}.sensitive`), body: t(`${k}.sensitiveHelp`) }}
          checked={memory?.sensitiveTopics ?? false}
          disabled={!memory}
          onCheckedChange={(v) => void update({ sensitiveTopics: v }).catch((e) => toast.error(extractErrorMessage(e)))}
        />
      </SettingsCard>
    </SettingsBlock>
  );
}

/** 一次清理归档了几条：05 的两条规则 + 遗忘曲线（08）的冷归档、到期退役、超上限 */
const archivedOf = (r: HygieneReport) => r.archivedUnused + r.archivedRetired + (r.forgetting ? r.forgetting.archivedCold + r.forgetting.archivedExpired + r.forgetting.capped : 0);

/** 自动清理（05 第五节）：开关和 Dreaming「计划配置」里的是同一个配置（settings.memory.autoHygiene）；放在设置 → 记忆 */
function HygieneBlock() {
  const { t } = useTranslation();
  const k = "mnemo.data.hygiene";
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const q = useQuery({ queryKey: ["memory", "hygiene"], queryFn: memoriesApi.hygieneStatus, refetchInterval: (x) => (x.state.data?.running ? 2_000 : false) });
  const [busy, setBusy] = useState(false);
  const last = q.data?.last;
  const runNow = async () => {
    setBusy(true);
    try {
      const r = await memoriesApi.hygieneRun();
      toast.success(t(`${k}.done`, { archived: archivedOf(r), versions: r.versionsPruned, backups: r.backupsPurged }));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      void queryClient.invalidateQueries({ queryKey: ["brain"] });
    }
  };
  return (
    <SettingsBlock title={t(`${k}.title`)} help={{ title: t(`${k}.title`), body: t(`${k}.help`) }}>
      <SettingsCard>
        <SettingsSwitchRow
          label={t(`${k}.enabled`)}
          checked={memory?.autoHygiene ?? true}
          onCheckedChange={(v) => void update({ autoHygiene: v }).then(() => queryClient.invalidateQueries({ queryKey: ["memory", "hygiene"] })).catch((e) => toast.error(extractErrorMessage(e)))}
        />
        <SettingsRow
          label={t(`${k}.last`)}
          description={
            !last ? (
              t(`${k}.never`)
            ) : last.error ? (
              <span className="text-danger-text">{t(`${k}.failed`, { time: new Date(last.at).toLocaleString(), error: last.error })}</span>
            ) : (
              t(`${k}.lastValue`, { time: new Date(last.at).toLocaleString(), archived: archivedOf(last), versions: last.versionsPruned, backups: last.backupsPurged })
            )
          }
          control={
            <Button size="compact" variant="neutral" disabled={busy || q.data?.running} onClick={() => void runNow()}>
              {busy || q.data?.running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
              {t(`${k}.runNow`)}
            </Button>
          }
        />
        {q.data && <SettingsRow label={t(`${k}.archived`)} description={t(`${k}.archivedValue`, { count: q.data.archived })} />}
      </SettingsCard>
    </SettingsBlock>
  );
}
