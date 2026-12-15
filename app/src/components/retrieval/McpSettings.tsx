// 设置 → MCP（顶栏滑块切换三个分页）：
//   服务 —— HTTP 方式的 MCP：开关、端口、局域网访问、认证与 Token（查看 / 复制 / 重新生成）、运行状态；
//           stdio 方式（Agent 自己拉起 mnemo-mcp）不需要端口，常开
//   接入 Agent —— Claude Code / Codex / 通用 JSON 的添加方式，HTTP 和 stdio 各一套；命令里的 Token 默认打码，复制时是真值
//   工具 —— 三个工具的说明，工具调用细节（tool_calls）默认返回到哪一档
import { Check, Copy, Eye, EyeOff, KeyRound, Loader2, RotateCcw } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useRetrievalSettings } from "@/components/settings/useAppSettings";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { copyText } from "@/lib/clipboard";
import { retrievalApi, type McpInfo } from "@/lib/api/retrieval";
import type { McpSettings, ToolCallsLevel } from "@/lib/api/settings";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { CommandLine, NumberField, run } from "./RetrievalSettings";

const mcpInfoKey = (reveal: boolean) => ["retrieval", "mcpInfo", reveal] as const;

/** 服务状态：后端改完设置后在后台线程里启停，稍等片刻再刷新 */
function useMcpInfo(reveal = false) {
  return useQuery({ queryKey: mcpInfoKey(reveal), queryFn: () => retrievalApi.mcpInfo(reveal), staleTime: 5_000, refetchOnWindowFocus: true });
}

function useMcpUpdate() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { query, retrieval, updateMcp } = useRetrievalSettings();
  const save = async (patch: Partial<McpSettings>) => {
    const ok = await run(() => updateMcp(patch), t("mnemo.settings.saved"));
    if (ok) {
      // HTTP 服务在后台重启（换端口时旧端口最多 1.5 秒释放）
      for (const delay of [300, 1200, 2500]) {
        setTimeout(() => void queryClient.invalidateQueries({ queryKey: ["retrieval", "mcpInfo"] }), delay);
      }
    }
  };
  return { query, mcp: retrieval?.mcp, save };
}

function Loading() {
  return <Loader2 className="h-4 w-4 animate-spin text-fg-3" />;
}

function StatusDot({ tone }: { tone: "ok" | "off" | "error" }) {
  return <span className={cn("inline-block h-2 w-2 shrink-0 rounded-full", tone === "ok" ? "bg-success" : tone === "error" ? "bg-danger" : "bg-fg-3")} />;
}

/** 设置 → MCP → 服务 */
export function McpServiceSettings() {
  const { t } = useTranslation();
  const info = useMcpInfo();
  const { query, mcp, save } = useMcpUpdate();
  if (query.isLoading || info.isLoading) return <Loading />;
  if (!mcp || !info.data) return <p className="text-body text-danger-text">{extractErrorMessage(query.error ?? info.error)}</p>;
  const k = "mnemo.mcp.service";
  const st = info.data.status;
  const tone = st.running ? "ok" : st.error ? "error" : "off";
  const authForced = mcp.allowLan;
  return (
    <>
      <SettingsBlock title={t(`${k}.httpTitle`)} help={{ title: t(`${k}.httpTitle`), body: t(`${k}.httpHelp`) }}>
        <SettingsCard>
          <SettingsSwitchRow
            label={t(`${k}.enable`)}
            description={
              <span className="inline-flex items-center gap-1.5">
                <StatusDot tone={tone} />
                {st.running
                  ? t(`${k}.running`, { url: `http://${st.bind}/mcp`, sessions: st.sessions })
                  : st.error
                    ? t(`${k}.failed`, { error: st.error })
                    : t(`${k}.stopped`)}
              </span>
            }
            checked={mcp.httpEnabled}
            onCheckedChange={(v) => void save({ httpEnabled: v })}
          />
          <SettingsRow
            label={t(`${k}.port`)}
            help={{ title: t(`${k}.port`), body: t(`${k}.portHelp`) }}
            control={<NumberField label={t(`${k}.port`)} value={mcp.port} min={1024} max={65535} onCommit={(v) => save({ port: v })} />}
          />
          <SettingsSwitchRow
            label={t(`${k}.lan`)}
            help={{ title: t(`${k}.lan`), body: t(`${k}.lanHelp`) }}
            checked={mcp.allowLan}
            onCheckedChange={(v) => void save({ allowLan: v, ...(v ? { authEnabled: true } : {}) })}
          />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.authTitle`)}>
        <SettingsCard>
          <SettingsSwitchRow
            label={t(`${k}.auth`)}
            help={{ title: t(`${k}.auth`), body: t(`${k}.authHelp`) }}
            checked={mcp.authEnabled || authForced}
            disabled={authForced}
            onCheckedChange={(v) => void save({ authEnabled: v })}
          />
          <TokenRow preview={info.data.tokenPreview} />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.stdioTitle`)}>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.stdio`)}
            help={{ title: t(`${k}.stdio`), body: t(`${k}.stdioHelp`) }}
            description={info.data.stdio ? <span className="break-all font-mono">{info.data.stdio.binary}</span> : <span className="text-warning-text">{t("mnemo.retrieval.settings.mcpMissing")}</span>}
          />
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}

/** Token：默认打码；「显示」时向后端要真值；复制总是真值；重新生成要再确认 */
function TokenRow({ preview }: { preview: string }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [shown, setShown] = useState(false);
  const [copied, setCopied] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const real = useMcpInfo(true);
  const k = "mnemo.mcp.service";
  const token = real.data?.token ?? "";
  const copy = async () => {
    const value = token || (await retrievalApi.mcpInfo(true)).token || "";
    await copyText(value);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  const regenerate = async () => {
    setConfirm(false);
    const ok = await run(retrievalApi.regenerateToken, t(`${k}.regenerated`));
    if (ok) await queryClient.invalidateQueries({ queryKey: ["retrieval", "mcpInfo"] });
  };
  return (
    <SettingsRow label={t(`${k}.token`)} help={{ title: t(`${k}.token`), body: t(`${k}.tokenHelp`) }}>
      <div className="mt-2 flex min-w-0 items-center gap-1.5">
        <KeyRound className="h-3.5 w-3.5 shrink-0 text-fg-3" strokeWidth={1.6} />
        <code className="min-w-0 flex-1 truncate rounded-control border border-border bg-subtle px-2 py-1 font-mono text-caption text-fg-1" data-testid="mcp-token">
          {shown && token ? token : preview.replace("…", "••••••••••••••••")}
        </code>
        <Button variant="quiet" size="compact" onClick={() => setShown((v) => !v)} aria-pressed={shown}>
          {shown ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
          {shown ? t(`${k}.hide`) : t(`${k}.show`)}
        </Button>
        <Button variant="quiet" size="compact" onClick={() => void copy().catch((e) => toast.error(extractErrorMessage(e)))}>
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {t("mnemo.retrieval.settings.copy")}
        </Button>
        <Button variant="quiet" size="compact" onClick={() => setConfirm(true)}>
          <RotateCcw className="h-3.5 w-3.5" />
          {t(`${k}.regenerate`)}
        </Button>
      </div>
      {confirm && (
        <div className="mt-2 flex flex-wrap items-center gap-2 rounded-control bg-warning-soft px-3 py-2 text-caption text-warning-text">
          <span className="min-w-0 flex-1">{t(`${k}.regenerateConfirm`)}</span>
          <Button variant="solid" size="compact" onClick={() => void regenerate()}>
            {t(`${k}.regenerate`)}
          </Button>
          <Button variant="quiet" size="compact" onClick={() => setConfirm(false)}>
            {t("mnemo.retrieval.settings.form.cancel")}
          </Button>
        </div>
      )}
    </SettingsRow>
  );
}

/** 设置 → MCP → 接入 Agent */
export function McpConnectSettings() {
  const { t } = useTranslation();
  const [reveal, setReveal] = useState(false);
  const info = useMcpInfo(reveal);
  if (info.isLoading) return <Loading />;
  if (!info.data) return <p className="text-body text-danger-text">{extractErrorMessage(info.error)}</p>;
  const d = info.data;
  const k = "mnemo.mcp.connect";
  // 复制时总用真值（界面上可以打码）
  const real = async (pick: (i: McpInfo) => string) => pick(await retrievalApi.mcpInfo(true));
  return (
    <>
      <SettingsBlock
        title={t(`${k}.httpTitle`)}
        help={{ title: t(`${k}.httpTitle`), body: t(`${k}.httpHelp`) }}
        actions={
          d.authRequired ? (
            <Button variant="quiet" size="compact" onClick={() => setReveal((v) => !v)} aria-pressed={reveal}>
              {reveal ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
              {reveal ? t("mnemo.mcp.service.hide") : t(`${k}.showToken`)}
            </Button>
          ) : null
        }
      >
        {!d.settings.httpEnabled && <p className="text-caption text-warning-text">{t(`${k}.httpOff`)}</p>}
        <SettingsCard>
          <SettingsRow label={t(`${k}.address`)} description={<span className="font-mono">{d.url}</span>} />
          <SettingsRow label="Claude Code">
            <div className="mt-2">
              <CommandLine label={t(`${k}.terminal`)} text={d.http.claude} copy={() => real((i) => i.http.claude)} multiline />
            </div>
          </SettingsRow>
          <SettingsRow label="Codex">
            <div className="mt-2">
              <CommandLine label="config.toml" text={d.http.codex} copy={() => real((i) => i.http.codex)} multiline />
            </div>
          </SettingsRow>
          <SettingsRow label={t(`${k}.generic`)} help={{ title: t(`${k}.generic`), body: t(`${k}.genericHelp`) }}>
            <div className="mt-2">
              <CommandLine label="JSON" text={JSON.stringify(d.http.json, null, 2)} copy={() => real((i) => JSON.stringify(i.http.json, null, 2))} multiline />
            </div>
          </SettingsRow>
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.stdioTitle`)} help={{ title: t(`${k}.stdioTitle`), body: t(`${k}.stdioHelp`) }}>
        <SettingsCard>
          {d.stdio ? (
            <SettingsRow label={t(`${k}.stdioCommands`)}>
              <div className="mt-2 flex flex-col gap-2">
                <CommandLine label="Claude Code" text={d.stdio.claude} />
                <CommandLine label="Codex" text={d.stdio.codex} />
                <CommandLine label="JSON" text={JSON.stringify(d.stdio.json)} />
              </div>
            </SettingsRow>
          ) : (
            <SettingsRow label={t(`${k}.stdioCommands`)} description={<span className="text-warning-text">{t("mnemo.retrieval.settings.mcpMissing")}</span>} />
          )}
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}

const TOOLS: { name: string; params: string[] }[] = [
  { name: "memory_search", params: ["query", "since", "kind", "agent", "project", "top_k", "cwd", "trace_id"] },
  { name: "memory_index", params: ["since", "kind", "agent", "project", "include_days", "limit"] },
  { name: "memory_get", params: ["ids", "trace_id"] },
  { name: "memory_write", params: ["items", "force", "trace_id"] },
  { name: "memory_annotate", params: ["memory_items", "trace_id"] },
  { name: "history_session_search", params: ["query", "trace_id", "tool_calls", "cwd", "project", "agent", "time_from", "top_k"] },
  { name: "history_session_inspect", params: ["target_id", "trace_id", "tool_calls", "include_raw"] },
  { name: "history_session_annotate", params: ["trace_id", "target_id", "verdict", "basis", "reason", "conclusion"] },
];

/** 设置 → MCP → 工具 */
export function McpToolsSettings() {
  const { t } = useTranslation();
  const { query, mcp, save } = useMcpUpdate();
  if (query.isLoading) return <Loading />;
  if (!mcp) return <p className="text-body text-danger-text">{extractErrorMessage(query.error)}</p>;
  const k = "mnemo.mcp.tools";
  const levels: ToolCallsLevel[] = ["none", "summary", "full"];
  return (
    <>
      <SettingsBlock title={t(`${k}.detailTitle`)} help={{ title: t(`${k}.detailTitle`), body: t(`${k}.detailHelp`) }}>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.default`)}
            help={{
              title: t(`${k}.default`),
              body: (
                <span className="flex flex-col gap-1">
                  {levels.map((v) => (
                    <span key={v}>
                      <b>{t(`${k}.level.${v}`)}</b>：{t(`${k}.levelDesc.${v}`)}
                    </span>
                  ))}
                </span>
              ),
            }}
            control={
              <SegmentedControl<ToolCallsLevel>
                size="sm"
                aria-label={t(`${k}.default`)}
                value={mcp.toolCallsDefault}
                onValueChange={(v) => void save({ toolCallsDefault: v })}
                items={levels.map((v) => ({ value: v, label: t(`${k}.level.${v}`) }))}
              />
            }
          />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.listTitle`)}>
        <SettingsCard>
          {TOOLS.map((tool) => (
            <SettingsRow key={tool.name} label={<span className="font-mono">{tool.name}</span>} help={{ title: tool.name, body: t(`${k}.desc.${tool.name}`) }}>
              <dl className="mt-2 grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1 text-caption">
                {tool.params.map((p) => (
                  <div key={p} className="contents">
                    <dt className={cn("font-mono", p === "tool_calls" ? "text-action-text" : "text-fg-2")}>{p === "memory_items" ? "items" : p}</dt>
                    <dd className="text-fg-3">{t(`${k}.param.${p}`)}</dd>
                  </div>
                ))}
              </dl>
            </SettingsRow>
          ))}
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}
