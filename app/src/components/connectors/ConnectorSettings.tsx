// 设置 → 连接器中心：本机 HTTP REST API 与 mnemo 命令行。
// MCP 服务 / 接入 / 工具在 retrieval/McpSettings.tsx，生命周期钩子在 memories/MemorySettings.tsx（HookSettings）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, Eye, EyeOff, KeyRound, Loader2, RefreshCw, Terminal } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Pill } from "@/components/brain/common";
import { NumberBox } from "@/components/models/ModelSettings";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useMemorySettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { brainApi } from "@/lib/api/brain";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";

const REST_KEY = ["brain", "rest"] as const;

export function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useTranslation();
  return (
    <HoverTip content={label}>
      <Button
        size="icon-compact"
        variant="ghost"
        aria-label={label}
        onClick={() =>
          void copyText(text)
            .then(() => toast.success(t("brain.connectors.copied")))
            .catch((e) => toast.error(extractErrorMessage(e)))
        }
      >
        <Copy className="h-3.5 w-3.5" />
      </Button>
    </HoverTip>
  );
}

export function CodeLine({ text, label }: { text: string; label: string }) {
  return (
    <div className="flex items-start gap-1 rounded-control border border-border bg-subtle px-2.5 py-1.5">
      <code className="min-w-0 flex-1 whitespace-pre-wrap break-all font-mono text-[12px] text-fg-1">{text}</code>
      <CopyButton text={text} label={label} />
    </div>
  );
}

export function RestSettings() {
  const { t } = useTranslation();
  const k = "brain.connectors";
  const queryClient = useQueryClient();
  const { memory, update } = useMemorySettings();
  const [reveal, setReveal] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const info = useQuery({ queryKey: [...REST_KEY, reveal], queryFn: () => brainApi.restInfo(reveal), refetchInterval: 10_000 });
  if (!memory) return <Loader2 className="mx-auto my-16 h-6 w-6 animate-spin text-fg-3" />;
  const rest = memory.rest;
  const save = async (patch: Partial<typeof rest>) => {
    try {
      await update({ rest: { ...rest, ...patch } });
      window.setTimeout(() => void queryClient.invalidateQueries({ queryKey: REST_KEY }), 400);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const regenerate = async () => {
    setBusy(true);
    try {
      await brainApi.regenerateRestToken();
      toast.success(t(`${k}.tokenRegenerated`));
      setReveal(true);
      void queryClient.invalidateQueries({ queryKey: REST_KEY });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };
  const d = info.data;
  const st = d?.status;
  return (
    <>
      <SettingsBlock title={t(`${k}.restTitle`)}>
        <p className="-mt-1 text-caption text-fg-2">{t(`${k}.restDesc`)}</p>
        <SettingsCard>
          <SettingsSwitchRow label={t(`${k}.restEnabled`)} help={{ title: t(`${k}.restEnabled`), body: t(`${k}.restEnabledHelp`) }} checked={rest.enabled} onCheckedChange={(v) => void save({ enabled: v })} />
          <SettingsRow label={t(`${k}.port`)} control={<NumberBox value={rest.port} min={1024} max={65535} onCommit={(v) => void save({ port: v ?? 7822 })} />} />
          <SettingsRow
            label={t(`${k}.status`)}
            description={
              !rest.enabled ? (
                t(`${k}.statusOff`)
              ) : st?.running ? (
                <span className="flex items-center gap-2">
                  <Pill tone="success">{t(`${k}.running`)}</Pill>
                  <span className="font-mono">{st.bind}</span>
                  <span>{t(`${k}.requests`, { count: st.requests })}</span>
                </span>
              ) : st?.error ? (
                <span className="text-danger-text">{st.error}</span>
              ) : (
                t(`${k}.starting`)
              )
            }
          />
          <SettingsRow
            label={
              <span className="flex items-center gap-1.5">
                <KeyRound className="h-3.5 w-3.5 text-fg-3" />
                {t(`${k}.token`)}
              </span>
            }
            help={{ title: t(`${k}.token`), body: t(`${k}.tokenHelp`) }}
            description={<span className="break-all font-mono">{d?.token ?? "••••••••••••••••••••••••"}</span>}
            control={
              <>
                <HoverTip content={reveal ? t(`${k}.hide`) : t(`${k}.reveal`)}>
                  <Button size="icon-compact" variant="ghost" aria-label={reveal ? t(`${k}.hide`) : t(`${k}.reveal`)} onClick={() => setReveal((v) => !v)}>
                    {reveal ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                  </Button>
                </HoverTip>
                {d?.token && <CopyButton text={d.token} label={t(`${k}.copyToken`)} />}
                <Button size="compact" variant="neutral" disabled={busy} onClick={() => setConfirm(true)}>
                  <RefreshCw className="h-3.5 w-3.5" />
                  {t(`${k}.regenerate`)}
                </Button>
              </>
            }
          />
        </SettingsCard>
      </SettingsBlock>
      {d && (
        <SettingsBlock title={t(`${k}.endpoints`)}>
          <SettingsCard>
            <div className="flex flex-col gap-1.5 px-4 py-3">
              {d.endpoints.map((e) => (
                <code key={e} className="font-mono text-[12px] text-fg-2">
                  {e}
                </code>
              ))}
            </div>
          </SettingsCard>
          <div className="flex flex-col gap-2">
            <div className="text-caption font-medium text-fg-2">{t(`${k}.examples`)}</div>
            {(["health", "search", "append", "wiki"] as const).map((x) => (
              <CodeLine key={x} text={d.examples[x]} label={t(`${k}.copyExample`)} />
            ))}
            <Notice tone="neutral" title={t(`${k}.exampleNote`)} />
          </div>
        </SettingsBlock>
      )}
      <ConfirmDialog
        isOpen={confirm}
        title={t(`${k}.regenerateTitle`)}
        message={t(`${k}.regenerateBody`)}
        confirmText={t(`${k}.regenerate`)}
        pending={busy}
        onConfirm={() => void regenerate()}
        onCancel={() => setConfirm(false)}
      />
    </>
  );
}

export function CliSettings() {
  const { t } = useTranslation();
  const k = "brain.connectors";
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: ["brain", "cli"], queryFn: brainApi.cliStatus });
  const [busy, setBusy] = useState(false);
  const act = async (fn: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    try {
      await fn();
      toast.success(ok);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
      void queryClient.invalidateQueries({ queryKey: ["brain", "cli"] });
      void queryClient.invalidateQueries({ queryKey: ["memory", "guide"] });
      void queryClient.invalidateQueries({ queryKey: ["memory", "skill"] });
    }
  };
  const c = q.data;
  return (
    <SettingsBlock title={t(`${k}.cliTitle`)}>
      <p className="-mt-1 text-caption text-fg-2">{t(`${k}.cliDesc`)}</p>
      {q.isError && <Notice tone="danger" title={extractErrorMessage(q.error)} />}
      {c && (
        <>
          <SettingsCard>
            <SettingsRow
              label={
                <span className="flex items-center gap-1.5">
                  <Terminal className="h-3.5 w-3.5 text-fg-3" />
                  {t(`${k}.cliLink`)}
                  {c.installed ? <Pill tone={c.upToDate ? "success" : "warning"}>{c.upToDate ? t(`${k}.installed`) : t(`${k}.outdated`)}</Pill> : <Pill>{t(`${k}.notInstalled`)}</Pill>}
                </span>
              }
              description={
                <span className="flex flex-col gap-0.5">
                  <span className="font-mono">{c.path}</span>
                  {c.binary ? <span className="font-mono">→ {c.binary}</span> : <span className="text-danger-text">{t(`${k}.noBinary`)}</span>}
                </span>
              }
              control={
                c.installed ? (
                  <>
                    {!c.upToDate && (
                      <Button size="compact" variant="solid" disabled={busy || !c.binary} onClick={() => void act(brainApi.installCli, t(`${k}.cliInstalled`))}>
                        {t(`${k}.repair`)}
                      </Button>
                    )}
                    <Button size="compact" variant="neutral" disabled={busy} onClick={() => void act(brainApi.uninstallCli, t(`${k}.cliRemoved`))}>
                      {t(`${k}.uninstall`)}
                    </Button>
                  </>
                ) : (
                  <Button size="compact" variant="solid" disabled={busy || !c.binary} onClick={() => void act(brainApi.installCli, t(`${k}.cliInstalled`))}>
                    {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                    {t(`${k}.install`)}
                  </Button>
                )
              }
            />
          </SettingsCard>
          {c.installed && !c.onPath && <Notice tone="warning" title={t(`${k}.notOnPath`)}>{t(`${k}.notOnPathBody`)}</Notice>}
          <div className="flex flex-col gap-2">
            <div className="text-caption font-medium text-fg-2">{t(`${k}.examples`)}</div>
            {c.examples.map((x) => (
              <CodeLine key={x} text={x} label={t(`${k}.copyExample`)} />
            ))}
            <CodeLine text={"mnemo wiki \"记忆检索与打分机制\""} label={t(`${k}.copyExample`)} />
          </div>
        </>
      )}
    </SettingsBlock>
  );
}
