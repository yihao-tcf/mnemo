// 设置 → 向量模型 & 索引（MCP 的设置在 McpSettings.tsx）：
//   检索索引 —— 会话 / 片段数、上次同步、立即同步、重建；自动增量同步与间隔、启动时同步；
//               分段参数（静默切分间隔、续段长度）、排序参数（默认条数、同会话前排上限、半衰期、本项目加权）
//   记忆检索优化（08 第七节）—— 时间路线、实体路线、一跳扩展、折叠、规则重排、术语扩展各自开关；术语对照编辑；回放对比
//   向量模型 —— 已登记的向量模型的状态（启用、指纹检测、删除）。向量只用于记忆条目，历史会话只走关键字；
//               向量模型在「模型 → 模型服务」里添加（类型选「向量」），在「模型分工 → 向量检索模型」里选用
import { Check, Copy, FlaskConical, Loader2, RefreshCw, RotateCcw, Save, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { SettingsBlock, SettingsCard, SettingsRow, SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { useRetrievalSettings } from "@/components/settings/useAppSettings";
import { formatRelativeTime } from "@/components/sessions/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { Switch } from "@/components/ui/switch";
import { copyText } from "@/lib/clipboard";
import { retrievalApi, type EmbeddingModel } from "@/lib/api/retrieval";
import { memoriesApi, type FeatureEval, type FeatureScore } from "@/lib/api/memories";
import type { RetrievalFeatures, RetrievalSettings } from "@/lib/api/settings";
import { fieldClass } from "@/components/ui/input";
import { retrievalKeys, useRetrievalStatus } from "@/lib/query/retrieval";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export const run = async (fn: () => Promise<unknown>, ok?: string) => {
  try {
    await fn();
    if (ok) toast.success(ok);
    return true;
  } catch (e) {
    toast.error(extractErrorMessage(e));
    return false;
  }
};

/** 设置 → 向量模型 & 索引 → 向量模型 */
export function VectorModelSettings({ onOpenRoles }: { onOpenRoles?: () => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useRetrievalStatus();
  const refresh = () => queryClient.invalidateQueries({ queryKey: retrievalKeys.all });
  if (status.isLoading) return <Loader2 className="h-4 w-4 animate-spin text-fg-3" />;
  if (status.isError || !status.data) return <p className="text-body text-danger-text">{extractErrorMessage(status.error)}</p>;
  const { models } = status.data;
  return (
    <>
      <Notice
        tone="neutral"
        title={t("brain.vectorIndex.movedTitle")}
        actions={
          onOpenRoles ? (
            <Button size="compact" variant="neutral" onClick={onOpenRoles}>
              {t("brain.vectorIndex.openRoles")}
            </Button>
          ) : undefined
        }
      >
        {t("brain.vectorIndex.movedBody")}
      </Notice>
      <SettingsBlock title={t("mnemo.retrieval.settings.models")} help={{ title: t("mnemo.retrieval.settings.models"), body: t("mnemo.retrieval.settings.modelsDesc") }}>
        <SettingsCard>
          {models.map((m) => (
            <ModelRow key={m.modelId} model={m} onChanged={refresh} />
          ))}
          {models.length === 0 && <div className="px-4 py-4 text-caption text-fg-3">{t("brain.vectorIndex.none")}</div>}
        </SettingsCard>
      </SettingsBlock>

    </>
  );
}

/** 数字输入：失焦或回车时提交；超出范围按范围收紧，没改不提交 */
export function NumberField({
  value,
  min,
  max,
  step = 1,
  suffix,
  disabled,
  label,
  onCommit,
}: {
  value: number;
  min: number;
  max: number;
  step?: number;
  suffix?: string;
  disabled?: boolean;
  label: string;
  onCommit: (value: number) => unknown;
}) {
  const [draft, setDraft] = useState(String(value));
  useEffect(() => setDraft(String(value)), [value]);
  const commit = () => {
    const n = Number(draft);
    if (!draft.trim() || !Number.isFinite(n)) return setDraft(String(value));
    const clamped = Math.min(max, Math.max(min, step < 1 ? n : Math.round(n)));
    setDraft(String(clamped));
    if (clamped !== value) void onCommit(clamped);
  };
  return (
    <div className="flex items-center gap-2">
      <Input
        type="number"
        inputMode="decimal"
        aria-label={label}
        className="h-control-sm w-24 text-end tabular-nums"
        min={min}
        max={max}
        step={step}
        value={draft}
        disabled={disabled}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") (e.target as HTMLInputElement).blur();
          if (e.key === "Escape") setDraft(String(value));
        }}
      />
      <span className="w-14 truncate text-caption text-fg-3">{suffix}</span>
    </div>
  );
}

/** 设置 → 向量模型 & 索引 → 检索索引：状态、同步 / 重建、自动同步、分段与排序参数 */
/** 记忆条目 / 笔记 Wiki 的「重建」：写入时已自动更新，只在索引坏了或分词规则变了时用 */
function RebuildButton({ which, onDone }: { which: "memories" | "notes"; onDone: () => void }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  return (
    <Button
      variant="neutral"
      size="compact"
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void run(async () => {
          const r = await memoriesApi.rebuildIndex(which);
          toast.success(t("mnemo.retrieval.indexSettings.rebuilt", { count: r.count }));
        }).finally(() => {
          setBusy(false);
          onDone();
        });
      }}
    >
      {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RotateCcw className="h-3.5 w-3.5" />}
      {t("mnemo.retrieval.indexSettings.rebuild")}
    </Button>
  );
}

export function IndexSettings() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useRetrievalStatus();
  const { query, retrieval, update } = useRetrievalSettings();
  const refresh = () => queryClient.invalidateQueries({ queryKey: retrievalKeys.all });
  const [confirmRebuild, setConfirmRebuild] = useState(false);
  // 记忆条目、笔记 / Wiki 的索引随写入自动更新，这里只看规模
  const stats = useQuery({ queryKey: ["memory", "indexStats"], queryFn: memoriesApi.indexStats, refetchOnMount: "always" });
  const viking = useQuery({ queryKey: ["memory", "viking"], queryFn: memoriesApi.vikingStatus, refetchInterval: 4000 });
  const vk = "mnemo.retrieval.viking";
  const initial = { name: "", url: "http://localhost:1933", managed: false, account: "default", user: "default", api_key: "" };
  const [draft, setDraft] = useState<typeof initial | null>(null);
  const profiles = viking.data?.profiles ?? [];
  const current = profiles.find(p => p.id === viking.data?.current)?.info;
  const [savingViking, setSavingViking] = useState(false);
  const changeViking = (action: () => Promise<unknown>) => run(async () => {
    setSavingViking(true);
    try {
      await action();
      setDraft(null);
      await viking.refetch();
    } finally {
      setSavingViking(false);
    }
  });
  const configureViking = (enabled: boolean) => changeViking(() => memoriesApi.configureViking(enabled));
  if (status.isLoading || query.isLoading) return <Loader2 className="h-4 w-4 animate-spin text-fg-3" />;
  if (status.isError || !status.data) return <p className="text-body text-danger-text">{extractErrorMessage(status.error)}</p>;
  if (!retrieval) return <p className="text-body text-danger-text">{extractErrorMessage(query.error)}</p>;
  const { index } = status.data;
  const save = (patch: Parameters<typeof update>[0]) => run(() => update(patch), t("mnemo.settings.saved"));
  const k = "mnemo.retrieval.indexSettings";
  return (
    <>
      <SettingsBlock title="OpenViking">
        <SettingsCard>
          <SettingsRow label={t(`${vk}.connection`)}
            description={<span className="break-all">{current?.url ?? "http://localhost:1933 · ~/.openviking/ovcli.conf"}<br />{t(`${vk}.help`)}</span>}
            control={<div className="flex flex-wrap gap-2">
              {profiles.length > 0 && <select className={cn(fieldClass, "max-w-40")} aria-label={t(`${vk}.connection`)}
                disabled={savingViking || viking.data?.enabled || !!draft} value={viking.data?.current}
                onChange={e => { const id = e.target.value; void changeViking(() => memoriesApi.switchViking(id)); }}>
                {profiles.map(p => <option key={p.id} value={p.id}>{p.info.name ?? "ovcli.conf"}</option>)}
              </select>}
              {!draft && !viking.data?.enabled && <>
                {current?.name && <Button disabled={savingViking} onClick={() => setDraft({ ...initial, ...current })}>{t(`${vk}.edit`)}</Button>}
                <Button disabled={savingViking} onClick={() => setDraft(initial)}>{t(`${vk}.add`)}</Button>
              </>}
            </div>} />
          {draft && <fieldset disabled={savingViking} className="grid gap-3 p-4 text-body">
            <label>{t(`${vk}.type`)}
              <select className={fieldClass} value={draft.managed ? "managed" : "oss"} onChange={e => {
                const managed = e.target.value === "managed";
                setDraft({ ...initial, name: draft.name, managed, ...(managed ? { url: "https://api.vikingdb.cn-beijing.volces.com/openviking", account: "", user: "" } : {}) });
              }}>
                <option value="oss">{t(`${vk}.oss`)}</option>
                <option value="managed">{t(`${vk}.managed`)}</option>
              </select>
            </label>
            {(["name", "url", "api_key", "account", "user"] as const).map(field =>
              draft.managed && (field === "account" || field === "user") ? null :
              <label key={field}>{t(`${vk}.${field === "api_key" ? "key" : field}`)}
                <Input type={field === "api_key" ? "password" : "text"} autoComplete="off" value={draft[field]}
                  onChange={e => setDraft({ ...draft, [field]: e.target.value })} />
              </label>)}
            <div className="flex justify-end gap-2">
              <Button onClick={() => setDraft(null)}>{t(`${vk}.cancel`)}</Button>
              <Button disabled={!draft.name.trim() || !draft.api_key.trim() || !draft.url.trim()}
                onClick={() => changeViking(() => memoriesApi.saveViking(draft))}>{t(`${vk}.save`)}</Button>
            </div>
          </fieldset>}
          <SettingsSwitchRow
            label={t("mnemo.retrieval.vikingEnable")}
            description={t("mnemo.retrieval.vikingHelp")}
            checked={viking.data?.enabled ?? false}
            disabled={savingViking || !!draft || !viking.data}
            onCheckedChange={configureViking}
          />
          {viking.data?.enabled && viking.data.current && (
            <SettingsRow label={t("mnemo.retrieval.vikingMode")} description={t("mnemo.retrieval.vikingModeHelp")}
              control={<select className={fieldClass} aria-label={t("mnemo.retrieval.vikingMode")}
                disabled={savingViking || !!draft} value={viking.data.mode ?? "hybrid"}
                onChange={e => {
                  const id = viking.data?.current;
                  const mode = e.target.value;
                  if (id && (mode === "local" || mode === "openviking" || mode === "hybrid"))
                    void changeViking(() => memoriesApi.vikingMode(id, mode));
                }}>
                <option value="local">{t("mnemo.retrieval.vikingLocalSearch")}</option>
                <option value="openviking">OpenViking</option>
                <option value="hybrid">{t("mnemo.retrieval.vikingHybrid")}</option>
              </select>} />
          )}
          {viking.data?.enabled && viking.data.current && viking.data.mode !== "local" && (
            <SettingsSwitchRow
              label={t("mnemo.retrieval.vikingHook")}
              description={t("mnemo.retrieval.vikingHookHelp")}
              checked={!!viking.data.hook}
              disabled={savingViking || !!draft}
              onCheckedChange={(allow) => {
                const id = viking.data?.current;
                if (id) changeViking(() => memoriesApi.vikingHook(id, allow));
              }}
            />
          )}
          {viking.error && <p role="alert">{extractErrorMessage(viking.error)}</p>}
          {viking.data?.enabled && (
            <SettingsRow
              label={t("mnemo.retrieval.vikingCounts", { synced: viking.data.synced, pending: viking.data.pending })}
              description={<span className="break-all">{viking.data.root}{viking.data.error && <span className="block text-danger-text" role="alert">{viking.data.error}</span>}</span>}
              control={<Button disabled={savingViking} onClick={() => configureViking(true)}>{t("mnemo.retrieval.vikingVerify")}</Button>}
            />
          )}
        </SettingsCard>
      </SettingsBlock>
      <SettingsBlock title={t("mnemo.retrieval.settings.index")} help={{ title: t("mnemo.retrieval.settings.index"), body: t(`${k}.overviewHelp`) }}>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.history`)}
            description={
              <>
                {index.running ? t("mnemo.retrieval.syncing", { done: index.done, total: index.total }) : t("mnemo.retrieval.indexStatus", { sessions: index.sessions, segments: index.segments })}
                {" · "}
                {index.lastSyncAt ? t("mnemo.retrieval.lastSync", { time: formatRelativeTime(index.lastSyncAt, t) }) : t("mnemo.retrieval.neverSynced")}
                {index.lastSyncMs != null && !index.running && <> · {t(`${k}.took`, { s: (index.lastSyncMs / 1000).toFixed(1) })}</>}
                {index.lastError && <span className="text-danger-text"> · {index.lastError}</span>}
              </>
            }
            help={{ title: t(`${k}.history`), body: t("mnemo.retrieval.settings.indexDesc") }}
            control={
              <div className="flex shrink-0 items-center gap-2">
                <Button variant="neutral" size="compact" disabled={index.running} onClick={() => setConfirmRebuild(true)}>
                  <RotateCcw className="h-3.5 w-3.5" />
                  {t(`${k}.rebuild`)}
                </Button>
                <Button variant="neutral" size="compact" disabled={index.running} onClick={() => void run(retrievalApi.sync, t("mnemo.retrieval.syncStarted")).then(refresh)}>
                  <RefreshCw className={cn("h-3.5 w-3.5", index.running && "animate-spin")} />
                  {t("mnemo.retrieval.sync")}
                </Button>
              </div>
            }
          />
          {confirmRebuild && (
            <SettingsRow label={t(`${k}.rebuildConfirmTitle`)} description={t(`${k}.rebuildConfirmBody`)}>
              <div className="mt-2 flex gap-2">
                <Button
                  variant="solid"
                  size="compact"
                  onClick={() => {
                    setConfirmRebuild(false);
                    void run(retrievalApi.rebuild, t(`${k}.rebuildStarted`)).then(refresh);
                  }}
                >
                  {t(`${k}.rebuild`)}
                </Button>
                <Button variant="quiet" size="compact" onClick={() => setConfirmRebuild(false)}>
                  {t("mnemo.retrieval.settings.form.cancel")}
                </Button>
              </div>
            </SettingsRow>
          )}
          <SettingsRow
            label={t(`${k}.memories`)}
            description={stats.data ? t(`${k}.memoriesStatus`, { count: stats.data.memories, active: stats.data.activeMemories }) : stats.isError ? extractErrorMessage(stats.error) : "…"}
            help={{ title: t(`${k}.memories`), body: t(`${k}.memoriesHelp`) }}
            control={<RebuildButton which="memories" onDone={() => void stats.refetch()} />}
          />
          <SettingsRow
            label={t(`${k}.notes`)}
            description={stats.data ? t(`${k}.notesStatus`, { days: stats.data.noteDays, pages: stats.data.wikiPages, chunks: stats.data.noteChunks }) : stats.isError ? extractErrorMessage(stats.error) : "…"}
            help={{ title: t(`${k}.notes`), body: t(`${k}.notesHelp`) }}
            control={<RebuildButton which="notes" onDone={() => void stats.refetch()} />}
          />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.syncTitle`)}>
        <SettingsCard>
          <SettingsSwitchRow
            label={t(`${k}.autoSync`)}
            help={{ title: t(`${k}.autoSync`), body: t(`${k}.autoSyncHelp`) }}
            checked={retrieval.autoSync}
            onCheckedChange={(v) => void save({ autoSync: v })}
          />
          <SettingsRow
            label={t(`${k}.interval`)}
            help={{ title: t(`${k}.interval`), body: t(`${k}.intervalHelp`) }}
            control={
              <NumberField
                label={t(`${k}.interval`)}
                value={retrieval.syncIntervalMinutes}
                min={1}
                max={1440}
                suffix={t(`${k}.minutes`)}
                onCommit={(v) => save({ syncIntervalMinutes: v })}
              />
            }
          />
          <SettingsSwitchRow
            label={t(`${k}.onStartup`)}
            checked={retrieval.syncOnStartup}
            onCheckedChange={(v) => void save({ syncOnStartup: v })}
          />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.segmentTitle`)} help={{ title: t(`${k}.segmentTitle`), body: t(`${k}.segmentHelp`) }}>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.gap`)}
            help={{ title: t(`${k}.gap`), body: t(`${k}.gapHelp`) }}
            control={<NumberField label={t(`${k}.gap`)} value={retrieval.gapMinutes} min={5} max={1440} suffix={t(`${k}.minutes`)} onCommit={(v) => save({ gapMinutes: v })} />}
          />
          <SettingsRow
            label={t(`${k}.part`)}
            help={{ title: t(`${k}.part`), body: t(`${k}.partHelp`) }}
            control={<NumberField label={t(`${k}.part`)} value={retrieval.partChars} min={1000} max={50000} step={500} suffix={t(`${k}.chars`)} onCommit={(v) => save({ partChars: v })} />}
          />
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock title={t(`${k}.rankTitle`)}>
        <SettingsCard>
          <SettingsRow
            label={t(`${k}.topK`)}
            help={{ title: t(`${k}.topK`), body: t(`${k}.topKHelp`) }}
            control={<NumberField label={t(`${k}.topK`)} value={retrieval.defaultTopK} min={1} max={50} suffix={t(`${k}.items`)} onCommit={(v) => save({ defaultTopK: v })} />}
          />
          <SettingsRow
            label={t(`${k}.perSession`)}
            help={{ title: t(`${k}.perSession`), body: t(`${k}.perSessionHelp`) }}
            control={<NumberField label={t(`${k}.perSession`)} value={retrieval.perSession} min={1} max={50} suffix={t(`${k}.items`)} onCommit={(v) => save({ perSession: v })} />}
          />
          <SettingsRow
            label={t(`${k}.halfLife`)}
            help={{ title: t(`${k}.halfLife`), body: t(`${k}.halfLifeHelp`) }}
            control={<NumberField label={t(`${k}.halfLife`)} value={retrieval.halfLifeDays} min={1} max={3650} suffix={t(`${k}.days`)} onCommit={(v) => save({ halfLifeDays: v })} />}
          />
          <SettingsRow
            label={t(`${k}.boost`)}
            help={{ title: t(`${k}.boost`), body: t(`${k}.boostHelp`) }}
            control={<NumberField label={t(`${k}.boost`)} value={retrieval.sameProjectBoost} min={1} max={3} step={0.1} suffix="×" onCommit={(v) => save({ sameProjectBoost: v })} />}
          />
        </SettingsCard>
      </SettingsBlock>
      <MemorySearchTuning retrieval={retrieval} save={save} />
    </>
  );
}

const FEATURES: (keyof RetrievalFeatures)[] = ["timeRoute", "entityRoute", "expand", "fold", "rerank", "glossary"];
/** 后端评测里的名字（蛇形）→ 设置键 */
const camel = (s: string) => s.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase()) as keyof RetrievalFeatures;

/** 08 第七节：记忆检索的规则优化——逐项开关、术语对照、回放对比 */
function MemorySearchTuning({ retrieval, save }: { retrieval: RetrievalSettings; save: (patch: Partial<RetrievalSettings>) => Promise<boolean> }) {
  const { t } = useTranslation();
  const k = "eng.retr";
  const features: RetrievalFeatures = retrieval.features ?? { timeRoute: true, entityRoute: true, expand: true, fold: true, rerank: true, glossary: true };
  const info = useQuery({ queryKey: ["memory", "glossaryInfo"], queryFn: memoriesApi.glossaryInfo, staleTime: Infinity });
  const savedText = (retrieval.glossary ?? []).join("\n");
  const [glossary, setGlossary] = useState(savedText);
  useEffect(() => setGlossary(savedText), [savedText]);
  const [ev, setEv] = useState<FeatureEval | null>(null);
  const [running, setRunning] = useState(false);
  const runEval = async () => {
    setRunning(true);
    try {
      setEv(await memoriesApi.retrievalEval());
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setRunning(false);
    }
  };
  const label = (name: string) => t(`${k}.feat.${camel(name)}`, { defaultValue: name });
  const configName = (name: string) => (name === "all_on" || name === "all_off" ? t(`${k}.evalConfigs.${name}`) : t(`${k}.evalConfigs.off`, { name: label(name) }));
  const fmt = (s: FeatureScore) => (s.total ? `${s.hit}/${s.total}` : "—");
  const base = ev?.runs[0];
  const recommend = ev?.recommend ? (Object.fromEntries(Object.entries(ev.recommend).map(([key, v]) => [camel(key), v])) as unknown as RetrievalFeatures) : null;
  return (
    <>
      <SettingsBlock title={t(`${k}.features`)} help={{ title: t(`${k}.features`), body: t(`${k}.featuresHelp`) }}>
        <SettingsCard>
          {FEATURES.map((f) => (
            <SettingsSwitchRow
              key={f}
              label={t(`${k}.feat.${f}`)}
              help={{ title: t(`${k}.feat.${f}`), body: t(`${k}.feat.${f}Help`) }}
              checked={features[f]}
              onCheckedChange={(v) => void save({ features: { ...features, [f]: v } })}
            />
          ))}
        </SettingsCard>
      </SettingsBlock>

      <SettingsBlock
        title={t(`${k}.glossary`)}
        help={{ title: t(`${k}.glossary`), body: t(`${k}.glossaryHelp`, { count: info.data?.builtin ?? 0 }) }}
        actions={
          <Button
            size="compact"
            variant="neutral"
            disabled={glossary === savedText}
            onClick={() => void save({ glossary: glossary.split("\n").map((l) => l.trim()).filter(Boolean) })}
          >
            <Save className="h-3.5 w-3.5" />
            {t(`${k}.save`)}
          </Button>
        }
      >
        <textarea
          className={cn(fieldClass, "min-h-[110px] py-2 font-mono text-caption")}
          aria-label={t(`${k}.glossary`)}
          value={glossary}
          placeholder={t(`${k}.glossaryPlaceholder`)}
          onChange={(e) => setGlossary(e.target.value)}
        />
        <p className="m-0 text-caption text-fg-3">{t(`${k}.glossaryCount`, { builtin: info.data?.builtin ?? 0, count: (retrieval.glossary ?? []).length })}</p>
      </SettingsBlock>

      <SettingsBlock
        title={t(`${k}.eval`)}
        help={{ title: t(`${k}.eval`), body: t(`${k}.evalHelp`) }}
        actions={
          <Button size="compact" variant="neutral" disabled={running} onClick={() => void runEval()}>
            {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <FlaskConical className="h-3.5 w-3.5" />}
            {t(`${k}.evalRun`)}
          </Button>
        }
      >
        {ev?.skipped && <Notice tone="neutral" title={ev.skipped} />}
        {ev && !ev.skipped && base && (
          <div className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-2 text-caption text-fg-2">
              <span>{t(`${k}.evalSummary`, { total: ev.total, time: ev.timeQuestions, entity: ev.entityQuestions })}</span>
              <span className={ev.harmful.length ? "text-warning-text" : "text-success-text"}>{ev.harmful.length ? t(`${k}.harmful`, { names: ev.harmful.map(label).join("、") }) : t(`${k}.noHarm`)}</span>
              {ev.harmful.length > 0 && recommend && (
                <Button size="compact" variant="neutral" className="ms-auto" onClick={() => void save({ features: recommend })}>
                  {t(`${k}.applyRecommend`)}
                </Button>
              )}
            </div>
            <div className="overflow-x-auto rounded-panel border border-border">
              <table className="w-full border-collapse text-caption">
                <thead>
                  <tr className="bg-subtle text-start text-fg-3">
                    {(["config", "hit", "rank", "time", "entity", "lost", "gained", "tokens"] as const).map((c) => (
                      <th key={c} className={cn("px-3 py-1.5 font-medium", c === "config" ? "text-start" : "text-end")}>
                        {t(`${k}.evalCols.${c}`)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {ev.runs.map((r) => {
                    const worse = r.score.hit < base.score.hit;
                    const better = r.score.hit > base.score.hit || (r.score.hit === base.score.hit && r.score.meanRank + 0.05 < base.score.meanRank);
                    return (
                      <tr key={r.name} className="border-t border-border">
                        <td className="px-3 py-1.5 text-fg-1">{configName(r.name)}</td>
                        <td className={cn("px-3 py-1.5 text-end tabular-nums", r.name !== "all_on" && worse && "text-fg-3", r.name !== "all_on" && better && "font-medium text-warning-text")}>{fmt(r.score)}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{r.score.total ? r.score.meanRank.toFixed(2) : "—"}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{fmt(r.time)}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{fmt(r.entity)}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{r.lost || "—"}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{r.gained || "—"}</td>
                        <td className="px-3 py-1.5 text-end tabular-nums">{r.tokens}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </SettingsBlock>
    </>
  );
}

export function CommandLine({ label, text, copy, multiline }: { label: string; text: string; copy?: () => Promise<string>; multiline?: boolean }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex min-w-0 items-center gap-2">
      <span className="w-[84px] shrink-0 text-caption text-fg-3">{label}</span>
      <code
        className={cn(
          "min-w-0 flex-1 rounded-control border border-border bg-subtle px-2 py-1 font-mono text-caption text-fg-1",
          multiline ? "whitespace-pre-wrap break-all" : "truncate",
        )}
        title={multiline ? undefined : text}
      >
        {text}
      </code>
      <button
        type="button"
        aria-label={t("mnemo.retrieval.settings.copy")}
        onClick={() => void (copy ? copy() : Promise.resolve(text)).then(copyText).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        })}
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-control text-fg-2 hover:bg-subtle hover:text-fg-1"
      >
        {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
      </button>
    </div>
  );
}

function ModelRow({ model: m, onChanged }: { model: EmbeddingModel; onChanged: () => void }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState<string>();
  const act = async (name: string, fn: () => Promise<unknown>, ok?: string) => {
    setBusy(name);
    await run(fn, ok);
    setBusy(undefined);
    onChanged();
  };
  return (
    <SettingsRow
      label={
        <span className="flex items-center gap-2">
          {m.name}
          <span className="rounded-full border border-border px-1.5 text-badge text-fg-3">
            {m.local ? t("mnemo.retrieval.settings.local") : t("mnemo.retrieval.settings.remote", { host: m.host })}
          </span>
          <span className={cn("text-badge", m.status === "error" || m.status === "changed" ? "text-danger-text" : m.status === "ready" ? "text-success-text" : "text-fg-3")}>
            {t(`mnemo.retrieval.settings.status.${m.status}`)}
          </span>
        </span>
      }
      description={
        <span className="flex flex-col gap-1">
          <span>
            {m.dims ? t("mnemo.retrieval.settings.dims", { dims: m.dims }) : ""}
            {!m.local && m.usedTokens ? ` · ${t("mnemo.retrieval.settings.usedTokens", { tokens: m.usedTokens.toLocaleString() })}` : ""}
          </span>
          {m.lastError && <span className="text-danger-text">{m.lastError}</span>}
        </span>
      }
    >
      {!m.local && !m.consentAt && (
        <div className="flex flex-col gap-2 rounded-control border border-warning bg-warning-soft px-3 py-2.5 text-caption text-warning-text">
          <strong>{t("mnemo.retrieval.settings.consentTitle", { host: m.host })}</strong>
          <span>{t("mnemo.retrieval.settings.consentBody")}</span>
          <div>
            <Button variant="solid" size="compact" disabled={!!busy} onClick={() => void act("consent", () => retrievalApi.updateModel(m.modelId, { consent: true }))}>
              {t("mnemo.retrieval.settings.consent")}
            </Button>
          </div>
        </div>
      )}
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <label className="me-2 flex items-center gap-1.5 text-caption text-fg-2">
          <Switch
            size="sm"
            aria-label={m.name}
            checked={m.enabled}
            disabled={!m.local && !m.consentAt}
            onCheckedChange={(v) => void act("enable", () => retrievalApi.updateModel(m.modelId, { enabled: v }))}
          />
        </label>
        <Button
          variant="neutral"
          size="compact"
          disabled={!!busy}
          onClick={() =>
            void act("check", async () => {
              const r = await retrievalApi.checkModel(m.modelId);
              const sim = r.similarity.toFixed(3);
              if (r.similarity >= 0.98) toast.success(t("mnemo.retrieval.settings.checkOk", { sim }));
              else toast.warning(t("mnemo.retrieval.settings.checkChanged", { sim }));
            })
          }
        >
          {busy === "check" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
          {t("mnemo.retrieval.settings.check")}
        </Button>
        <Button
          variant="quiet"
          size="compact"
          disabled={!!busy}
          className="text-danger-text"
          onClick={() => {
            if (window.confirm(t("mnemo.retrieval.settings.removeConfirm", { name: m.name }))) void act("remove", () => retrievalApi.removeModel(m.modelId), t("mnemo.retrieval.settings.removed"));
          }}
        >
          <Trash2 className="h-3.5 w-3.5" />
          {t("mnemo.retrieval.settings.remove")}
        </Button>
      </div>
    </SettingsRow>
  );
}
