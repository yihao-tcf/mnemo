// 设置 → 数据：
//   存储位置 —— 数据目录（更改 / 在访达中显示 / 恢复默认），换位置可选迁移现有数据，重启后生效
//   数据文件 —— 各项的路径和大小，标出可重建的
//   诊断日志 —— 开关、级别、日志文件（在访达中显示、查看最近的日志）
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FileText, FolderOpen, Loader2, RefreshCw, RotateCcw } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useAppSettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { settingsApi } from "@/lib/api";
import { dataApi, formatBytes, type DataInfo } from "@/lib/api/data";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const LEVELS = ["error", "warn", "info", "debug", "trace"] as const;
const infoKey = ["data", "info"] as const;

const reveal = (path: string) => dataApi.reveal(path).catch((e) => toast.error(extractErrorMessage(e)));

export function DataSettings() {
  const info = useQuery({ queryKey: infoKey, queryFn: dataApi.info, staleTime: 5_000, refetchOnWindowFocus: true });
  if (info.isLoading) return <Loader2 className="h-4 w-4 animate-spin text-fg-3" />;
  if (info.isError || !info.data) return <p className="text-body text-danger-text">{extractErrorMessage(info.error)}</p>;
  return (
    <>
      <LocationBlock info={info.data} />
      <FilesBlock info={info.data} />
      <LogBlock info={info.data} />
    </>
  );
}

/** 存储位置：当前目录、更改（选目录 → 是否迁移 → 确定）、恢复默认；改了要重启 */
function LocationBlock({ info }: { info: DataInfo }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [picked, setPicked] = useState<string | null>(null);
  const [toDefault, setToDefault] = useState(false);
  const [migrate, setMigrate] = useState(true);
  const [busy, setBusy] = useState(false);
  const k = "mnemo.data";
  const isDefault = info.next === info.default;
  const locked = !!info.envOverride;

  const choose = async () => {
    const dir = await settingsApi.pickDirectory(info.next).catch(() => null);
    if (dir && dir !== info.next) {
      setPicked(dir);
      setToDefault(false);
    }
  };
  const apply = async () => {
    setBusy(true);
    try {
      const next = await dataApi.setLocation(toDefault ? null : picked, migrate);
      queryClient.setQueryData(infoKey, next);
      setPicked(null);
      setToDefault(false);
      toast.success(t(`${k}.moved`));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const target = toDefault ? info.default : picked;
  return (
    <SettingsBlock title={t(`${k}.location`)}>
      <SettingsCard>
        <SettingsRow
          label={t(`${k}.dataDir`)}
          help={{ title: t(`${k}.dataDir`), body: t(`${k}.dataDirHelp`) }}
          description={<span className="break-all font-mono">{info.current}</span>}
          control={
            <div className="flex items-center gap-1.5">
              <Button variant="quiet" size="compact" onClick={() => void reveal(info.current)}>
                <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.6} />
                {t(`${k}.reveal`)}
              </Button>
              <Button variant="neutral" size="compact" disabled={locked || busy} onClick={() => void choose()}>
                {t(`${k}.change`)}
              </Button>
              {!isDefault && (
                <Button
                  variant="quiet"
                  size="compact"
                  disabled={locked || busy}
                  onClick={() => {
                    setToDefault(true);
                    setPicked(null);
                  }}
                  title={info.default}
                >
                  <RotateCcw className="h-3.5 w-3.5" strokeWidth={1.6} />
                  {t(`${k}.resetDefault`)}
                </Button>
              )}
            </div>
          }
        />
        {locked && <SettingsRow label={t(`${k}.envLocked`)} description={<span className="font-mono">MNEMO_DATA_DIR={info.envOverride}</span>} />}
        {target && (
          <SettingsRow label={t(`${k}.moveTo`)} description={<span className="break-all font-mono">{target}</span>}>
            <div className="mt-2.5 flex flex-wrap items-center gap-3">
              <label className="flex items-center gap-2 text-body text-fg-1">
                <Switch checked={migrate} onCheckedChange={setMigrate} aria-label={t(`${k}.migrate`)} />
                {t(`${k}.migrate`)}
              </label>
              <span className="text-caption text-fg-3">{migrate ? t(`${k}.migrateOn`, { size: formatBytes(info.total) }) : t(`${k}.migrateOff`)}</span>
              <div className="ms-auto flex gap-2">
                <Button variant="quiet" size="compact" disabled={busy} onClick={() => (setPicked(null), setToDefault(false))}>
                  {t("mnemo.retrieval.settings.form.cancel")}
                </Button>
                <Button variant="solid" size="compact" disabled={busy} onClick={() => void apply()}>
                  {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {busy && migrate ? t(`${k}.copying`) : t(`${k}.confirm`)}
                </Button>
              </div>
            </div>
          </SettingsRow>
        )}
        {info.pendingRestart && !target && (
          <SettingsRow
            className="bg-warning-soft"
            label={<span className="text-warning-text">{t(`${k}.pending`)}</span>}
            description={<span className="break-all font-mono">{info.next}</span>}
            control={
              <Button variant="solid" size="compact" onClick={() => void dataApi.restart().catch(() => toast.info(t(`${k}.restartManually`)))}>
                {t(`${k}.restart`)}
              </Button>
            }
          />
        )}
      </SettingsCard>
    </SettingsBlock>
  );
}

/** 数据文件：路径、大小、可重建 */
function FilesBlock({ info }: { info: DataInfo }) {
  const { t } = useTranslation();
  const k = "mnemo.data";
  return (
    <SettingsBlock title={t(`${k}.files`)} actions={<span className="text-caption tabular-nums text-fg-3">{t(`${k}.total`, { size: formatBytes(info.total) })}</span>}>
      <SettingsCard>
        {info.entries.map((e) => (
          <SettingsRow
            key={e.key}
            label={
              <span className="flex items-center gap-2">
                {t(`${k}.entry.${e.key}`)}
                {e.rebuildable ? (
                  <span className="rounded-full border border-border px-1.5 text-badge font-normal text-fg-3">{t(`${k}.rebuildable`)}</span>
                ) : (
                  e.key === "journal" && <span className="rounded-full bg-warning-soft px-1.5 text-badge font-normal text-warning-text">{t(`${k}.backup`)}</span>
                )}
              </span>
            }
            help={{ title: t(`${k}.entry.${e.key}`), body: t(`${k}.entryHelp.${e.key}`) }}
            description={<span className="font-mono">{e.file}</span>}
            control={
              <div className="flex items-center gap-2">
                <span className={cn("w-20 text-end text-caption tabular-nums", e.exists ? "text-fg-2" : "text-fg-3")}>{e.exists ? formatBytes(e.size) : t(`${k}.none`)}</span>
                <button
                  type="button"
                  aria-label={t(`${k}.reveal`)}
                  title={e.path}
                  disabled={!e.exists}
                  onClick={() => void reveal(e.path)}
                  className="flex h-7 w-7 items-center justify-center rounded-control text-fg-2 hover:bg-subtle hover:text-fg-1 disabled:opacity-35"
                >
                  <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.6} />
                </button>
              </div>
            }
          />
        ))}
      </SettingsCard>
    </SettingsBlock>
  );
}

/** 诊断日志：开关、级别、日志文件、查看最近的日志 */
function LogBlock({ info }: { info: DataInfo }) {
  const { t } = useTranslation();
  const { query, save } = useAppSettings();
  const [open, setOpen] = useState(false);
  const tail = useQuery({ queryKey: ["data", "logTail"], queryFn: () => dataApi.logTail(200), enabled: open, staleTime: 0 });
  const k = "mnemo.data.log";
  const settings = query.data?.settings;
  const diag = settings?.diagnostics ?? { enabled: true, level: "info" as const };
  const update = async (patch: Partial<typeof diag>) => {
    if (!settings) return;
    try {
      await save({ ...settings, diagnostics: { ...diag, ...patch } });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  return (
    <SettingsBlock title={t(`${k}.title`)}>
      <SettingsCard>
        <SettingsSwitchRow label={t(`${k}.enabled`)} help={{ title: t(`${k}.enabled`), body: t(`${k}.enabledHelp`) }} checked={diag.enabled} onCheckedChange={(v) => void update({ enabled: v })} />
        <SettingsRow
          label={t(`${k}.level`)}
          help={{
            title: t(`${k}.level`),
            body: (
              <span className="flex flex-col gap-1">
                {LEVELS.map((l) => (
                  <span key={l}>
                    <b>{t(`${k}.levels.${l}`)}</b>：{t(`${k}.levelDesc.${l}`)}
                  </span>
                ))}
              </span>
            ),
          }}
          control={
            <Select value={diag.level} disabled={!diag.enabled} onValueChange={(v) => void update({ level: v as (typeof LEVELS)[number] })}>
              <SelectTrigger className="w-[120px]" aria-label={t(`${k}.level`)}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {LEVELS.map((l) => (
                  <SelectItem key={l} value={l}>
                    {t(`${k}.levels.${l}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          }
        />
        <SettingsRow
          label={t(`${k}.file`)}
          description={
            <span className="break-all font-mono">
              {info.log.path} · {formatBytes(info.log.size)}
            </span>
          }
          control={
            <div className="flex items-center gap-1.5">
              <Button variant="quiet" size="compact" onClick={() => void reveal(info.log.dir)}>
                <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.6} />
                {t("mnemo.data.reveal")}
              </Button>
              <Button variant="neutral" size="compact" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
                <FileText className="h-3.5 w-3.5" strokeWidth={1.6} />
                {open ? t(`${k}.hide`) : t(`${k}.view`)}
              </Button>
            </div>
          }
        >
          {open && (
            <div className="mt-2.5 flex flex-col gap-1.5">
              <div className="flex items-center gap-2 text-caption text-fg-3">
                {t(`${k}.recent`, { count: tail.data?.lines.length ?? 0 })}
                <button type="button" onClick={() => void tail.refetch()} className="ms-auto inline-flex items-center gap-1 hover:text-fg-1">
                  <RefreshCw className={cn("h-3 w-3", tail.isFetching && "animate-spin")} strokeWidth={1.8} />
                  {t(`${k}.refresh`)}
                </button>
              </div>
              <pre className="max-h-[320px] overflow-auto rounded-control border border-border bg-subtle px-3 py-2 font-mono text-[11.5px] leading-[1.55] text-fg-1">
                {tail.isLoading ? "…" : tail.data?.lines.length ? tail.data.lines.map((l, i) => <LogLine key={i} line={l} />) : t(`${k}.empty`)}
              </pre>
            </div>
          )}
        </SettingsRow>
      </SettingsCard>
    </SettingsBlock>
  );
}

function LogLine({ line }: { line: string }) {
  const tone = / ERROR /.test(line) ? "text-danger-text" : / WARN /.test(line) ? "text-warning-text" : undefined;
  return <div className={cn("whitespace-pre-wrap break-all", tone)}>{line}</div>;
}
