// 设置页：
//   身份 —— 身份卡片（USER / IDENTITY / SOUL / AGENTS）/ 空间规则 / 跨 Agent 同步 / 待确认提议（头像面板里也能看和编辑四张卡片）
//   通用 —— 界面语言、明暗主题、开机自启、关闭时最小化到托盘
//   应用配置 —— 每个 Agent 一节，配置会话所在目录；支持读取记忆的 Agent 再多一行「记忆目录」
//   Vault 与空间 —— Vault 目录、双向同步状态、空间管理
//   记忆 —— 写入与遗忘（敏感话题、遗忘曲线、自动清理）/ 自动召回（参数与记录）
//   连接器中心 —— MCP 服务 / 接入 Agent / 工具 / 本机 REST API / mnemo 命令行 / 生命周期钩子（各 Agent 的钩子开关与自检）
//   索引 —— 检索索引页：上面是向量模型的索引状态，下面是检索索引（同步、分段、排序参数）；另一页是检索测试。向量模型本身在「模型 → 模型分工」里选
//   数据 —— 数据目录（可换位置、可迁移）、各数据文件大小、诊断日志（自动清理、遗忘曲线挪到了「记忆」）
//   关于
// 有分页的菜单在顶栏标题后面放滑块切换。
import { Archive, Brain, ChevronRight, Cpu, IdCard, Database, ExternalLink, Folder, Github, HardDrive, Info, Loader2, Monitor, Moon, Plug, SlidersHorizontal, Sun } from "lucide-react";
import { ModelSettings, requestRolesView } from "@/components/models/ModelSettings";
import { HookSettings, MemoryRecallSettings } from "@/components/memories/MemorySettings";
import { GuideSettings, SkillSettings } from "@/components/memories/GuideSettings";
import { CliSettings, RestSettings } from "@/components/connectors/ConnectorSettings";
import { ConnectScopeSettings, OneClickConnect } from "@/components/connectors/OneClickConnect";
import { VaultSettings } from "@/components/settings/VaultSettings";
import { DataSettings } from "@/components/settings/DataSettings";
import { MemoryManageSettings } from "@/components/settings/MemoryManage";
import { CustomSourcesSettings } from "@/components/settings/CustomSources";
import appIcon from "@/assets/app-icon.png";
import { openSessionLink } from "@/components/sessions/reader/SessionMarkdown";
import pkg from "../../../package.json";
import { IndexSettings, VectorModelSettings } from "@/components/retrieval/RetrievalSettings";
import { McpConnectSettings, McpServiceSettings, McpToolsSettings } from "@/components/retrieval/McpSettings";
import { SearchView, TracesView, type RetrievalViewProps } from "@/components/retrieval/SearchPage";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ProfileSettings, type ProfileTab } from "@/components/profile/ProfilePage";
import type { CardKey } from "@/components/profile/IdentityCards";
import { DirectoryInput } from "@/components/settings/DirectorySettings";
import {
  SettingsBlock,
  SettingsBody,
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { applyLanguage, applyTheme, type ThemePref } from "@/i18n";
import { settingsApi, type AgentDirInfo, type AppSettings, type MemoryDirInfo } from "@/lib/api";
import { useAppSettings } from "@/components/settings/useAppSettings";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export type SettingsSection = "profile" | "general" | "appConfig" | "vault" | "memory" | "models" | "mcp" | "vectorIndex" | "data" | "about";

export const SETTINGS_SECTIONS: { section: SettingsSection; icon: typeof Folder; tabs?: string[] }[] = [
  { section: "profile", icon: IdCard, tabs: ["cards", "space", "sync", "proposals"] },
  { section: "general", icon: SlidersHorizontal },
  { section: "appConfig", icon: Folder },
  { section: "vault", icon: Archive },
  { section: "memory", icon: Brain, tabs: ["lifecycle", "recall"] },
  { section: "models", icon: Cpu },
  { section: "mcp", icon: Plug, tabs: ["service", "connect", "tools", "rest", "cli", "hooks", "guide", "traces"] },
  { section: "vectorIndex", icon: Database, tabs: ["index", "test"] },
  { section: "data", icon: HardDrive },
  { section: "about", icon: Info },
];

/** 各菜单上次看的分页（切走再回来还在原来的分页） */
const lastTab = new Map<SettingsSection, string>();


/** 设置页左侧的分区目录（放在可收起的侧栏里） */
export function SettingsNav({ section, onSelect }: { section: SettingsSection; onSelect: (s: SettingsSection) => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex h-full flex-col px-2 pt-1">
      <div className="px-2.5 pb-1.5 pt-1 text-badge text-fg-3">{t("mnemo.settings.title")}</div>
      {SETTINGS_SECTIONS.map(({ section: key, icon: Icon }) => (
        <button
          key={key}
          type="button"
          onClick={() => onSelect(key)}
          aria-current={section === key ? "page" : undefined}
          className={cn(
            "flex h-8 w-full items-center gap-2 rounded-control px-2.5 text-start text-body transition-colors hover:bg-subtle",
            section === key && "bg-selected font-medium hover:bg-selected",
          )}
        >
          <Icon className="h-4 w-4 text-fg-2" strokeWidth={1.5} />
          {t(`mnemo.settings.${key}`)}
        </button>
      ))}
      <div className="flex-1" />
      <div className="px-2.5 pb-3 text-caption text-fg-3">{t("mnemo.appFullName")} v1.0.0</div>
    </div>
  );
}

/** 从别处跳进设置某个分页（身份面板 → 设置 → 身份的空间规则等） */
export interface SettingsRequest {
  tab?: string;
  card?: CardKey;
  edit?: boolean;
  nonce: number;
}

export function SettingsContent({
  section,
  onSelect,
  request,
  retrieval,
}: {
  section: SettingsSection;
  onSelect?: (s: SettingsSection) => void;
  request?: SettingsRequest;
  /** 检索测试 / 调用记录里打开会话用 */
  retrieval: RetrievalViewProps;
}) {
  const { t } = useTranslation();
  const current = SETTINGS_SECTIONS.find((s) => s.section === section) ?? SETTINGS_SECTIONS[0];
  const [tabs, setTabs] = useState<Partial<Record<SettingsSection, string>>>({});
  useEffect(() => {
    if (!request?.tab) return;
    lastTab.set(section, request.tab);
    setTabs((s) => ({ ...s, [section]: request.tab }));
  }, [request?.nonce]); // eslint-disable-line react-hooks/exhaustive-deps
  // 记住的分页可能已经不存在了（如「向量模型」并进了「检索索引」）
  const remembered = tabs[current.section] ?? lastTab.get(current.section);
  const tab = current.tabs ? (remembered && current.tabs.includes(remembered) ? remembered : current.tabs[0]) : undefined;
  const selectTab = (value: string) => {
    lastTab.set(current.section, value);
    setTabs((s) => ({ ...s, [current.section]: value }));
  };
  return (
    <>
      <TopBarTitle
        icon={<current.icon className="h-4 w-4" strokeWidth={1.5} />}
        title={t(`mnemo.settings.${current.section}`)}
        tabs={
          current.tabs && tab ? (
            <SegmentedControl<string>
              size="sm"
              aria-label={t(`mnemo.settings.${current.section}`)}
              value={tab}
              onValueChange={selectTab}
              items={current.tabs.map((value) => ({ value, label: t(`mnemo.settings.tabs.${current.section}.${value}`) }))}
            />
          ) : undefined
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto">
        {current.section === "models" ? (
          <ModelSettings />
        ) : current.section === "vectorIndex" && tab === "test" ? (
          <div className="flex h-full min-h-0 flex-col">
            <SearchView {...retrieval} />
          </div>
        ) : current.section === "mcp" && tab === "traces" ? (
          <div className="flex h-full min-h-0 flex-col">
            <TracesView {...retrieval} />
          </div>
        ) : (
        <SettingsBody key={`${current.section}:${tab ?? ""}`}>
          {current.section === "profile" ? (
            <ProfileSettings
              tab={(tab ?? "cards") as ProfileTab}
              focusCard={request?.card && (request.tab ?? "cards") === tab ? { key: request.card, edit: request.edit, nonce: request.nonce } : undefined}
            />
          ) : current.section === "general" ? (
            <GeneralSection />
          ) : current.section === "appConfig" ? (
            <AppConfigSection />
          ) : current.section === "vault" ? (
            <VaultSettings />
          ) : current.section === "memory" ? (
            tab === "recall" ? (
              <MemoryRecallSettings
                onOpenHooks={() => {
                  lastTab.set("mcp", "hooks");
                  onSelect?.("mcp");
                }}
              />
            ) : (
              <MemoryManageSettings />
            )
          ) : current.section === "mcp" ? (
            tab === "connect" ? (
              <>
                <OneClickConnect />
                <ConnectScopeSettings />
                <McpConnectSettings />
              </>
            ) : tab === "tools" ? <McpToolsSettings /> : tab === "rest" ? <RestSettings /> : tab === "cli" ? <CliSettings /> : tab === "guide" ? (
              <>
                <GuideSettings />
                <SkillSettings />
              </>
            ) : tab === "hooks" ? (
              // 生命周期钩子：各 Agent 的召回 hook 开关与自检（自动召回的参数与记录在「设置 → 记忆 → 自动召回」）
              <HookSettings />
            ) : <McpServiceSettings />
          ) : current.section === "vectorIndex" ? (
            // 索引：向量模型在上，检索索引在下
            <>
              <VectorModelSettings
                onOpenRoles={() => {
                  requestRolesView();
                  onSelect?.("models");
                }}
              />
              <IndexSettings />
            </>
          ) : current.section === "data" ? (
            <DataSettings />
          ) : (
            <AboutSection />
          )}
        </SettingsBody>
        )}
      </div>
    </>
  );
}

function Loading() {
  return (
    <div className="flex justify-center py-16">
      <Loader2 className="h-6 w-6 animate-spin text-fg-3" />
    </div>
  );
}

function GeneralSection() {
  const { t } = useTranslation();
  const { query, save } = useAppSettings();
  if (query.isLoading) return <Loading />;
  if (query.isError) return <p className="text-body text-danger-text">{t("mnemo.settings.loadFailed", { error: extractErrorMessage(query.error) })}</p>;
  const settings = query.data!.settings;

  const update = async (patch: Partial<AppSettings>) => {
    try {
      await save({ ...settings, ...patch });
    } catch (error) {
      toast.error(extractErrorMessage(error) || t("mnemo.settings.saveFailed"));
    }
  };

  return (
    <>
      <SettingsBlock title={t("mnemo.settings.appearance")}>
        <SettingsCard>
          <SettingsRow
            label={t("settings.language")}
            control={
              <Select
                value={settings.language ?? "system"}
                onValueChange={(value) => {
                  const language = value === "system" ? undefined : value;
                  applyLanguage(language);
                  void update({ language });
                }}
              >
                <SelectTrigger className="w-[160px]" aria-label={t("settings.language")}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="system">{t("mnemo.settings.languageSystem")}</SelectItem>
                  <SelectItem value="zh">{t("mnemo.settings.languageZh")}</SelectItem>
                  <SelectItem value="en">{t("mnemo.settings.languageEn")}</SelectItem>
                </SelectContent>
              </Select>
            }
          />
          <SettingsRow
            label={t("settings.theme")}
            control={
              <SegmentedControl<ThemePref>
                size="sm"
                aria-label={t("settings.theme")}
                value={(settings.theme as ThemePref) ?? "system"}
                onValueChange={(theme) => {
                  applyTheme(theme);
                  void update({ theme });
                }}
                items={[
                  { value: "system", label: t("settings.themeSystem"), icon: Monitor },
                  { value: "light", label: t("settings.themeLight"), icon: Sun },
                  { value: "dark", label: t("settings.themeDark"), icon: Moon },
                ]}
              />
            }
          />
        </SettingsCard>
      </SettingsBlock>
      <SettingsBlock title={t("mnemo.settings.window")}>
        <SettingsCard>
          <SettingsSwitchRow
            label={t("settings.launchOnStartup")}
            help={{ title: t("settings.launchOnStartup"), body: t("mnemo.settings.launchOnStartupHelp") }}
            checked={!!settings.launchOnStartup}
            onCheckedChange={(value) => void update({ launchOnStartup: value })}
          />
          <SettingsSwitchRow
            label={t("settings.minimizeToTray")}
            help={{ title: t("settings.minimizeToTray"), body: t("mnemo.settings.minimizeToTrayHelp") }}
            checked={!!settings.minimizeToTrayOnClose}
            onCheckedChange={(value) => void update({ minimizeToTrayOnClose: value })}
          />
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}

function AppConfigSection() {
  const { t } = useTranslation();
  const { query, save, queryClient } = useAppSettings();
  // 草稿只放目录：Agent id → 目录（空 = 用默认）；会话目录和记忆目录各一份
  const [draft, setDraft] = useState<Record<string, string | undefined>>({});
  const [memDraft, setMemDraft] = useState<Record<string, string | undefined>>({});
  const [saving, setSaving] = useState(false);
  const [showHidden, setShowHidden] = useState(false);
  useEffect(() => {
    if (!query.data) return;
    setDraft({ ...(query.data.settings.agentDirs ?? {}) });
    setMemDraft({ ...(query.data.settings.memoryDirs ?? {}) });
  }, [query.data]);

  const saved = query.data?.settings ?? {};
  const norm = (v?: string) => (v ?? "").trim();
  const memoryOnly = useMemo(() => {
    const agentIds = new Set((query.data?.agents ?? []).map((a) => a.id as string));
    return (query.data?.memories ?? []).filter((m) => !agentIds.has(m.id as string));
  }, [query.data]);
  const allAppIds = useMemo(
    () => [...(query.data?.agents ?? []).map((a) => a.id as string), ...memoryOnly.map((m) => m.id as string)],
    [query.data, memoryOnly],
  );
  const dirty = useMemo(
    () =>
      allAppIds.filter(
        (id) => norm(draft[id]) !== norm(saved.agentDirs?.[id]) || norm(memDraft[id]) !== norm(saved.memoryDirs?.[id]),
      ),
    [draft, memDraft, saved, allAppIds],
  );
  const memoryOf = useMemo(() => new Map((query.data?.memories ?? []).map((m) => [m.id as string, m])), [query.data]);

  const onSave = async () => {
    setSaving(true);
    try {
      // 只提交目录；通用开关以已保存的为准
      const compact = (dirs: Record<string, string | undefined>) =>
        Object.fromEntries(Object.entries(dirs).flatMap(([id, dir]) => (norm(dir) ? [[id, norm(dir)]] : [])));
      const next = await save({ ...saved, agentDirs: compact(draft), memoryDirs: compact(memDraft) });
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["sessions"] }),
        queryClient.invalidateQueries({ queryKey: ["memory"] }),
      ]);
      // 只提示用户改过的目录不存在（没装的 Agent 本来就没有目录；只改记忆目录时不误报会话目录不存在）
      const memoryMissing = new Set(next.memories.filter((m) => !m.exists).map((m) => m.id as string));
      const agentMap = new Map(next.agents.map((a) => [a.id as string, a]));
      const missing = dirty
        .filter((id) => {
          const agentDirty = norm(draft[id]) !== norm(saved.agentDirs?.[id]);
          const memDirty = norm(memDraft[id]) !== norm(saved.memoryDirs?.[id]);
          const agent = agentMap.get(id);
          return (agentDirty && agent && !agent.exists) || (memDirty && norm(memDraft[id]) !== "" && memoryMissing.has(id));
        })
        .map((id) => APP_DISPLAY_NAME[id as keyof typeof APP_DISPLAY_NAME] ?? id);
      if (missing.length) toast.warning(t("mnemo.settings.savedMissing", { names: missing.join("、") }));
      else toast.success(t("mnemo.settings.saved"));
    } catch (error) {
      toast.error(extractErrorMessage(error) || t("mnemo.settings.saveFailed"));
    } finally {
      setSaving(false);
    }
  };

  if (query.isLoading) return <Loading />;
  if (query.isError) return <p className="text-body text-danger-text">{t("mnemo.settings.loadFailed", { error: extractErrorMessage(query.error) })}</p>;
  if (!query.data) return <Loading />;

  // 本机检测到的排前面；没检测到、也没改过目录的折叠起来（同时包含仅支持原生记忆的应用如 Muse / CMA）
  const detectedAgent = (a: AgentDirInfo) => a.exists || !!memoryOf.get(a.id)?.exists || !!norm(saved.agentDirs?.[a.id]) || !!norm(saved.memoryDirs?.[a.id]);
  const detectedMem = (m: MemoryDirInfo) => m.exists || !!norm(saved.memoryDirs?.[m.id]);
  const shown = query.data.agents.filter(detectedAgent);
  const hidden = query.data.agents.filter((a) => !detectedAgent(a));
  const shownMem = memoryOnly.filter(detectedMem);
  const hiddenMem = memoryOnly.filter((m) => !detectedMem(m));

  const renderAgent = (agent: AgentDirInfo) => {
        const field = agent.id;
        const memory = memoryOf.get(agent.id);
        return (
          <SettingsBlock
            key={agent.id}
            className="rounded-panel"
            title={
              <span className="flex items-center gap-2">
                <AppGlyph app={agent.id} size={16} badgeClassName="bg-app" />
                {APP_DISPLAY_NAME[agent.id]}
              </span>
            }
            actions={
              dirty.includes(field) ? (
                <Button variant="solid" size="compact" disabled={saving} onClick={() => void onSave()}>
                  {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {t("mnemo.settings.save")}
                </Button>
              ) : null
            }
          >
            <SettingsCard>
              <SettingsRow
                label={t("mnemo.settings.sessionDir")}
                description={agent.exists ? undefined : t("mnemo.settings.dirMissing")}
                help={{
                  title: t("mnemo.settings.sessionDir"),
                  body: (
                    <>
                      {t(`mnemo.settings.dirHelp.${agent.id}`)}
                      <span className="mt-1.5 block break-all">{t("mnemo.settings.reading", { paths: agent.sessionRoots.join(", ") })}</span>
                    </>
                  ),
                }}
              >
                <DirectoryInput
                  label=""
                  value={draft[field]}
                  resolvedValue={agent.resolvedDir}
                  placeholder={agent.defaultDir}
                  onChange={(value) => setDraft((d) => ({ ...d, [field]: value }))}
                  onBrowse={async () => {
                    const picked = await settingsApi.pickDirectory(draft[field] || agent.resolvedDir);
                    if (picked) setDraft((d) => ({ ...d, [field]: picked }));
                  }}
                  onReset={async () => setDraft((d) => ({ ...d, [field]: undefined }))}
                />
              </SettingsRow>
              {memory && (
                <SettingsRow
                  label={t("mnemo.settings.memoryDir")}
                  description={memory.exists ? undefined : t("mnemo.settings.memoryDirMissing")}
                  help={{
                    title: t("mnemo.settings.memoryDir"),
                    body: (
                      <>
                        {t(`mnemo.settings.memoryDirHelp.${agent.id}`)}
                        <span className="mt-1.5 block break-all">{t("mnemo.settings.reading", { paths: memory.reading.join(", ") })}</span>
                      </>
                    ),
                  }}
                >
                  <DirectoryInput
                    label=""
                    value={memDraft[field]}
                    resolvedValue={memory.resolvedDir}
                    placeholder={memory.defaultDir}
                    onChange={(value) => setMemDraft((d) => ({ ...d, [field]: value }))}
                    onBrowse={async () => {
                      const picked = await settingsApi.pickDirectory(memDraft[field] || memory.resolvedDir);
                      if (picked) setMemDraft((d) => ({ ...d, [field]: picked }));
                    }}
                    onReset={async () => setMemDraft((d) => ({ ...d, [field]: undefined }))}
                  />
                </SettingsRow>
              )}
            </SettingsCard>
          </SettingsBlock>
        );
  };

  const renderMemoryOnly = (memory: MemoryDirInfo) => {
    const field = memory.id;
    return (
      <SettingsBlock
        key={memory.id}
        className="rounded-panel"
        title={
          <span className="flex items-center gap-2">
            <AppGlyph app={memory.id} size={16} badgeClassName="bg-app" />
            {APP_DISPLAY_NAME[memory.id]}
          </span>
        }
        actions={
          dirty.includes(field) ? (
            <Button variant="solid" size="compact" disabled={saving} onClick={() => void onSave()}>
              {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {t("mnemo.settings.save")}
            </Button>
          ) : null
        }
      >
        <SettingsCard>
          <SettingsRow
            label={t("mnemo.settings.memoryDir")}
            description={memory.exists ? undefined : t("mnemo.settings.memoryDirMissing")}
            help={{
              title: t("mnemo.settings.memoryDir"),
              body: (
                <>
                  {t(`mnemo.settings.memoryDirHelp.${memory.id}`)}
                  <span className="mt-1.5 block break-all">{t("mnemo.settings.reading", { paths: memory.reading.join(", ") })}</span>
                </>
              ),
            }}
          >
            <DirectoryInput
              label=""
              value={memDraft[field]}
              resolvedValue={memory.resolvedDir}
              placeholder={memory.defaultDir}
              onChange={(value) => setMemDraft((d) => ({ ...d, [field]: value }))}
              onBrowse={async () => {
                const picked = await settingsApi.pickDirectory(memDraft[field] || memory.resolvedDir);
                if (picked) setMemDraft((d) => ({ ...d, [field]: picked }));
              }}
              onReset={async () => setMemDraft((d) => ({ ...d, [field]: undefined }))}
            />
          </SettingsRow>
        </SettingsCard>
      </SettingsBlock>
    );
  };

  const hiddenCount = hidden.length + hiddenMem.length;
  const hiddenNames = [...hidden.map((a) => APP_DISPLAY_NAME[a.id]), ...hiddenMem.map((m) => APP_DISPLAY_NAME[m.id])];

  return (
    <>
      {shown.map(renderAgent)}
      {shownMem.map(renderMemoryOnly)}
      {hiddenCount > 0 && (
        <button
          type="button"
          className="flex items-center gap-1.5 self-start px-1 text-caption text-fg-3 hover:text-fg-1"
          aria-expanded={showHidden}
          onClick={() => setShowHidden((v) => !v)}
        >
          <ChevronRight className={cn("h-3.5 w-3.5 transition-transform", showHidden && "rotate-90")} />
          {t("mnemo.settings.notDetected", { count: hiddenCount, names: hiddenNames.join("、") })}
        </button>
      )}
      {showHidden && (
        <>
          {hidden.map(renderAgent)}
          {hiddenMem.map(renderMemoryOnly)}
        </>
      )}
      <CustomSourcesSettings />
    </>
  );
}

/** 致谢的开源项目：名称、用在哪、仓库地址 */
const CREDITS: { key: string; name: string; url: string }[] = [
  { key: "ccSwitch", name: "CC Switch", url: "https://github.com/farion1231/cc-switch" },
  { key: "dsh", name: "DeepSeek Harness", url: "https://github.com/deepseek-ai/deepseek-harness" },
  { key: "jieba", name: "jieba-rs", url: "https://github.com/messense/jieba-rs" },
];

/** 打开外链：桌面端走后端 open_external（只放行 http/https），浏览器预览里直接新开页 */
const openLink = (url: string) =>
  openSessionLink(url).catch(() => {
    window.open(url, "_blank", "noopener");
  });

function AboutSection() {
  const { t } = useTranslation();
  return (
    <>
      <SettingsCard>
        <div className="flex items-center gap-4 px-5 py-5">
          <img src={appIcon} alt="" className="h-16 w-16 shrink-0" draggable={false} />
          <div className="min-w-0">
            <div className="text-title font-semibold text-fg-1">{t("mnemo.appFullName")}</div>
            <div className="mt-0.5 text-caption tabular-nums text-fg-3">{t("mnemo.settings.versionShort", { version: pkg.version })}</div>
          </div>
        </div>
      </SettingsCard>
      <SettingsBlock title={t("mnemo.settings.credits")}>
        <SettingsCard>
          {CREDITS.map((c) => (
            <SettingsRow
              key={c.key}
              label={c.name}
              description={t(`mnemo.settings.creditDesc.${c.key}`)}
              control={
                <Button variant="neutral" size="compact" onClick={() => void openLink(c.url)} title={c.url}>
                  <Github className="h-3.5 w-3.5" strokeWidth={1.6} />
                  GitHub
                  <ExternalLink className="h-3 w-3 text-fg-3" strokeWidth={1.8} />
                </Button>
              }
            />
          ))}
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}

/** 启动时把设置里的语言和主题应用到界面 */
export function useApplyUiPrefs() {
  const { query } = useAppSettings();
  useEffect(() => {
    if (!query.data) return;
    applyLanguage(query.data.settings.language);
    applyTheme(query.data.settings.theme);
  }, [query.data]);
}
