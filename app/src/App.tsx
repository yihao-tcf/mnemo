import { WindowsTitleBar } from "@/components/shell/WindowsTitleBar";
// 智忆主界面：
//   顶栏（后退 / 前进 / 收起侧栏 + 页面标题与操作）
//   左侧图标栏（头像 → 身份面板；首页、对话、主动、记忆、历史会话、笔记日历；底部菜单：Dreaming、设置）
//   可收起的二级侧栏（会话树 / 记忆树 / 设置目录）
//   圆角内容区
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { Brain, Check, ChevronDown, ChevronsDownUp, LayoutGrid, MessagesSquare, Puzzle, RefreshCw } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { MemoryReader } from "@/components/memory/MemoryReader";
import { ChatPage, type ChatIntent } from "@/components/chat/ChatPage";
import { HomeAttention } from "@/components/proactive/HomeAttention";
import { ProactivePage, type ProactiveFocus } from "@/components/proactive/ProactivePage";
import { proactiveApi } from "@/lib/api/proactive";
import { requestRolesView } from "@/components/models/ModelSettings";
import { MemoryTree } from "@/components/memory/MemoryTree";
import { MemoryPage, MemoryTabs, type MemoryTab } from "@/components/memories/MemoryPage";
import { useDreamStatus, useNativeMismatches } from "@/components/brain/hooks";
import { DailyPage, type DailyView } from "@/components/daily/DailyPage";
import { ReportJobWatcher } from "@/components/reports/ReportsView";
import { DreamPage } from "@/components/dream/DreamPage";
import { SessionReader } from "@/components/sessions/reader/SessionReader";
import { sessionMenuItemClass } from "@/components/sessions/SessionItem";
import { identityOf, parentKeyOf, SessionTree, treeTitle, type GroupMode } from "@/components/sessions/SessionTree";
import { getSessionKey, SESSION_APP_IDS, sessionAppOf, type SessionAppId } from "@/components/sessions/utils";
import { useExtraSourceNames } from "@/components/sessions/extraSources";
import { SETTINGS_SECTIONS, SettingsContent, SettingsNav, useApplyUiPrefs, type SettingsRequest, type SettingsSection } from "@/components/settings/SettingsPage";
import type { ChatTarget } from "@/lib/api/chat";
import { Dashboard } from "@/components/dashboard/Dashboard";
import { TrajectoryView } from "@/components/trace/TrajectoryView";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { IconRail, type Page } from "@/components/shell/IconRail";
import { ProfilePanel } from "@/components/profile/ProfilePanel";
import { AllMemoryFilters, AllMemorySiderBody, useAllMemories } from "@/components/memories/AllMemoryTree";
import { TopBar, TopBarNavigation, TopBarSlotContext, TopBarTitle } from "@/components/shell/TopBar";
import { closeTopPanel, useHasOpenPanel } from "@/components/common/FullScreenPanel";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { MEMORY_APP_IDS, sessionsApi, type AppId } from "@/lib/api";
import { copyText } from "@/lib/clipboard";
import { isMac } from "@/lib/platform";
import { useMemoryList } from "@/lib/query/memory";
import { sessionKeys, useSessionTranscript } from "@/lib/query/sessions";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { SessionMeta } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";

// MCP / Skills 管理（移植自 cc-switch）
const UnifiedMcpPanel = lazy(() => import("@/components/mcp/UnifiedMcpPanel"));
const UnifiedSkillsPanel = lazy(() => import("@/components/skills/UnifiedSkillsPanel"));

/** "all"、内置应用，或自定义会话来源 / 钩子回写的 provider id（不在 SESSION_APP_IDS 里） */
type AgentFilter = string;

/** 后退 / 前进的一步：页面 + 当时看的会话或设置分区 */
interface NavEntry {
  page: Page;
  session?: string;
  /** 记忆页：选中的记忆文件路径 */
  memory?: string;
  section?: SettingsSection;
  /** 每日笔记：打开的日期（空 = 月历） */
  date?: string;
}

// 界面偏好存在本机（只存界面选择，不存会话内容）
const PREF_KEY = "mnemo.ui.v3";
type ReaderView = "chat" | "trace";
interface Prefs {
  agent: AgentFilter;
  /** 记忆页的 Agent 筛选 */
  memAgent: AgentFilter;
  group: GroupMode;
  session?: string;
  memory?: string;
  siderCollapsed: boolean;
  view: ReaderView;
}
function loadPrefs(): Prefs {
  try {
    const raw = JSON.parse(localStorage.getItem(PREF_KEY) ?? "{}");
    return {
      // 自定义来源 / 钩子回写的 provider id 也能记住（列表里没有了就显示 0 条，换一个即可）
      agent: typeof raw.agent === "string" && raw.agent ? raw.agent : "all",
      memAgent: ["all", ...MEMORY_APP_IDS].includes(raw.memAgent) ? raw.memAgent : "all",
      group: raw.group === "workspace" ? "workspace" : "project",
      session: typeof raw.session === "string" ? raw.session : undefined,
      memory: typeof raw.memory === "string" ? raw.memory : undefined,
      siderCollapsed: raw.siderCollapsed === true,
      view: raw.view === "trace" ? "trace" : "chat",
    };
  } catch {
    return { agent: "all", memAgent: "all", group: "project", siderCollapsed: false, view: "chat" };
  }
}

const sameEntry = (a: NavEntry, b: NavEntry) =>
  a.page === b.page && a.session === b.session && a.memory === b.memory && a.section === b.section && a.date === b.date;

export default function App() {
  const { t } = useTranslation();
  const initial = useMemo(loadPrefs, []);
  const queryClient = useQueryClient();
  const [agent, setAgent] = useState<AgentFilter>(initial.agent);
  const extraSourceNames = useExtraSourceNames();
  const [memAgent, setMemAgent] = useState<AgentFilter>(initial.memAgent);
  const [memQuery, setMemQuery] = useState("");
  // 记忆页的标签：Agent 原始记忆（打开应用时默认，带侧栏）/ Wiki / 全部记忆
  const [memTab, setMemTabState] = useState<MemoryTab>("native");
  const setMemTab = useCallback((v: MemoryTab) => {
    setMemTabState(v);
  }, []);
  // 笔记日历：月历 / 工作报告
  const [dailyView, setDailyViewState] = useState<DailyView>(() => (localStorage.getItem("mnemo.daily.view") === "reports" ? "reports" : "calendar"));
  const setDailyView = useCallback((v: DailyView) => {
    setDailyViewState(v);
    localStorage.setItem("mnemo.daily.view", v);
  }, []);
  const [memOverrides, setMemOverrides] = useState<Map<string, boolean>>(new Map());
  const [lastMemory, setLastMemory] = useState<string | undefined>(initial.memory);
  const memorySearchRef = useRef<HTMLInputElement>(null);
  // 首页输入框带到「对话」页的消息
  const [chatIntent, setChatIntent] = useState<ChatIntent>();
  // 主动页：从对话链接 / 首页 / 动态跳进来时要打开的事或分页
  const [proFocus, setProFocus] = useState<ProactiveFocus>();
  // 对话助手的「查看报告」按钮：打开笔记日历 → 报告里的某份
  const [reportFocus, setReportFocus] = useState<{ id: string; nonce: number }>();
  // 设置页：从身份面板跳进「设置 → 身份」的某个分页
  const [settingsRequest, setSettingsRequest] = useState<SettingsRequest>();
  // 头像点开的身份面板（右侧）
  const [profileOpen, setProfileOpen] = useState(false);
  const closeProfile = useCallback(() => setProfileOpen(false), []);
  // 记忆页「全部记忆」：左侧树里选中的条目（别处打开某条记忆也走这里）
  const [allMemSel, setAllMemSel] = useState<string | null>(null);
  const [allMemOverrides, setAllMemOverrides] = useState<Map<string, boolean>>(new Map());
  const allMemSearchRef = useRef<HTMLInputElement>(null);
  const dream = useDreamStatus();
  const [group, setGroup] = useState<GroupMode>(initial.group);
  const [siderCollapsed, setSiderCollapsed] = useState(initial.siderCollapsed);
  const [view, setView] = useState<ReaderView>(initial.view);
  useApplyUiPrefs();
  const [nav, setNav] = useState<{ stack: NavEntry[]; index: number }>({
    stack: [{ page: "history", session: initial.session }],
    index: 0,
  });
  const [lastSession, setLastSession] = useState<string | undefined>(initial.session);
  const [lastSection, setLastSection] = useState<SettingsSection>("general");
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [overrides, setOverrides] = useState<Map<string, boolean>>(new Map());
  const [initialFind, setInitialFind] = useState<{ query: string; messageIndex?: number }>();
  const [slot, setSlot] = useState<HTMLDivElement | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const panelOpen = useHasOpenPanel();
  const current = nav.stack[nav.index];
  const page = current.page;
  const selected = page === "history" ? (current.session ?? lastSession) : lastSession;
  const section = current.section ?? lastSection;
  const selectedMemory = page === "memory" ? (current.memory ?? lastMemory) : lastMemory;

  const go = useCallback((entry: NavEntry, replace = false) => {
    setNav((n) => {
      const here = n.stack[n.index];
      if (sameEntry(here, entry)) return n;
      if (replace) {
        const stack = [...n.stack];
        stack[n.index] = entry;
        return { stack, index: n.index };
      }
      const stack = [...n.stack.slice(0, n.index + 1), entry].slice(-100);
      return { stack, index: stack.length - 1 };
    });
    if (entry.session) setLastSession(entry.session);
    if (entry.memory) setLastMemory(entry.memory);
    if (entry.section) setLastSection(entry.section);
  }, []);

  const step = useCallback((delta: number) => {
    // 二级页（FullScreenPanel）不进页面历史，页头里的返回按钮也让给了顶栏：后退先关它
    if (delta < 0 && closeTopPanel()) return;
    setNav((n) => {
      const index = Math.min(n.stack.length - 1, Math.max(0, n.index + delta));
      return index === n.index ? n : { ...n, index };
    });
  }, []);

  useEffect(() => {
    if (current.session) setLastSession(current.session);
    if (current.memory) setLastMemory(current.memory);
    if (current.section) setLastSection(current.section);
  }, [current]);

  const navigate = useCallback(
    (target: Page) => {
      go(
        target === "history"
          ? { page: "history", session: lastSession }
          : target === "memory"
            ? { page: "memory", memory: lastMemory }
            : target === "daily"
            ? { page: "daily", date: page === "daily" ? undefined : current.date }
            : target === "settings"
            ? { page: "settings", section: lastSection }
            : { page: target },
      );
    },
    [go, lastSession, lastMemory, lastSection, page, current.date],
  );

  useEffect(() => {
    localStorage.setItem(
      PREF_KEY,
      JSON.stringify({ agent, memAgent, group, session: lastSession, memory: lastMemory, siderCollapsed, view }),
    );
  }, [agent, memAgent, group, lastSession, lastMemory, siderCollapsed, view]);

  // ── 会话数据 ──
  // 刷新时机：30 秒内视为新鲜，过期后切回窗口时自动重新扫描；另有「重新扫描」按钮
  const list = useQuery({
    queryKey: ["sessions", "list"],
    queryFn: sessionsApi.list,
    staleTime: 30 * 1000,
    refetchOnWindowFocus: true,
  });
  const sessions = list.data?.sessions ?? [];
  const workspaces = list.data?.workspaces ?? {};
  const byKey = useMemo(() => new Map(sessions.map((s) => [getSessionKey(s), s])), [sessions]);
  const byIdentity = useMemo(() => new Map(sessions.map((s) => [identityOf(s), s])), [sessions]);

  // 首次扫描后建立正文索引（后台），没有可用的会话时选中最新的一个
  useEffect(() => {
    if (!list.data) return;
    void sessionsApi.syncContentIndex().catch(() => undefined);
    if (!lastSession || !list.data.sessions.some((s) => getSessionKey(s) === lastSession)) {
      const first = list.data.sessions[0];
      if (first) {
        const key = getSessionKey(first);
        setLastSession(key);
        if (page === "history") go({ page: "history", session: key }, true);
      }
    }
  }, [list.data]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedQuery(query.trim()), 250);
    return () => window.clearTimeout(timer);
  }, [query]);

  // 正文检索：用会话正文的全文索引
  const contentSearch = useQuery({
    queryKey: ["sessions", "content", debouncedQuery, agent],
    queryFn: () => sessionsApi.searchContent(debouncedQuery, agent === "all" ? undefined : [agent]),
    enabled: debouncedQuery.length >= 2,
    staleTime: 10_000,
  });
  // 正文索引每前进一批就重查一次：后台建索引时，搜索结果边建边更新
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    listen("session-index-status", () => {
      void queryClient.invalidateQueries({ queryKey: ["sessions", "content"] });
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else off = unlisten;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
  }, [queryClient]);

  const contentHits = useMemo(() => {
    const map = new Map<string, number>();
    for (const hit of contentSearch.data?.hits ?? [])
      map.set(`${hit.providerId}:${hit.sourcePath}`, hit.snippets[0]?.messageIndex ?? 0);
    return map;
  }, [contentSearch.data]);

  const trimmed = query.trim();
  const filtered = useMemo(() => {
    const phrase = trimmed.toLowerCase();
    const inScope = (s: SessionMeta) => agent === "all" || sessionAppOf(s) === agent;
    if (!phrase) return sessions.filter(inScope);
    const matched = new Set<string>();
    for (const s of sessions) {
      if (!inScope(s)) continue;
      const info = s.projectDir ? workspaces[s.projectDir] : undefined;
      const text = [treeTitle(s), s.summary, s.projectDir, info?.projectName, info?.workspaceName, s.sessionId, s.agentRole]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();
      if (!text.includes(phrase) && !contentHits.has(`${s.providerId}:${s.sourcePath}`)) continue;
      // 命中子会话时连同父会话一起保留，树里仍能看出它挂在哪里
      let node: SessionMeta | undefined = s;
      while (node && !matched.has(identityOf(node))) {
        matched.add(identityOf(node));
        const parent = parentKeyOf(node);
        node = parent ? byIdentity.get(parent) : undefined;
      }
    }
    return sessions.filter((s) => matched.has(identityOf(s)));
  }, [sessions, workspaces, agent, trimmed, contentHits, byIdentity]);

  const session = selected ? byKey.get(selected) : undefined;
  const transcript = useSessionTranscript(
    page === "history" ? session?.providerId : undefined,
    page === "history" ? session?.sourcePath : undefined,
  );

  // 重新扫描后，正在看的会话有了新消息（最后活跃时间变了）就重新读取它
  const watched = useRef<{ key?: string; at?: number }>({});
  useEffect(() => {
    const key = session ? getSessionKey(session) : undefined;
    const at = session?.lastActiveAt;
    const prev = watched.current;
    watched.current = { key, at };
    if (!session || key !== prev.key || at === prev.at) return;
    const transcriptKey = sessionKeys.transcript(session.providerId, session.sourcePath);
    // 切回窗口时阅读页可能已经和列表一起刷新过了，读到的内容比最后活跃时间新就不再读
    const state = queryClient.getQueryState(transcriptKey);
    if (state?.fetchStatus === "fetching" || (at && state && state.dataUpdatedAt >= at)) return;
    void queryClient.invalidateQueries({ queryKey: transcriptKey });
  }, [session, queryClient]);

  const counts = useMemo(() => {
    const map = new Map<string, number>();
    for (const s of sessions) map.set(sessionAppOf(s), (map.get(sessionAppOf(s)) ?? 0) + 1);
    return map;
  }, [sessions]);
  // 「全部应用」也算进了自定义来源和钩子回写的会话：菜单里同样列出来，能按它们筛选
  const extraApps = useMemo(
    () =>
      [...counts.keys()]
        .filter((id) => !(SESSION_APP_IDS as readonly string[]).includes(id))
        .map((id) => ({ id, name: extraSourceNames[id] ?? id }))
        .sort((a, b) => a.name.localeCompare(b.name)),
    [counts, extraSourceNames],
  );

  // ── Agent 记忆 ──
  const memoryList = useMemoryList(page === "memory" && memTab === "native");
  const memoryFiles = memoryList.data?.files ?? [];
  const memoryWorkspaces = memoryList.data?.workspaces ?? {};
  const memoryTrimmed = memQuery.trim();
  const memoryFiltered = useMemo(() => {
    const phrase = memoryTrimmed.toLowerCase();
    return memoryFiles.filter((f) => {
      if (memAgent !== "all" && f.providerId !== memAgent) return false;
      if (!phrase) return true;
      const info = f.projectDir ? memoryWorkspaces[f.projectDir] : undefined;
      return [f.title, f.description, f.relPath, f.projectDir, f.projectLabel, info?.projectName, f.memoryType, f.group, ...(f.keywords ?? [])]
        .filter(Boolean)
        .join(" ")
        .toLowerCase()
        .includes(phrase);
    });
  }, [memoryFiles, memoryWorkspaces, memAgent, memoryTrimmed]);
  const memoryCounts = useMemo(() => {
    const map = new Map<string, number>();
    for (const f of memoryFiles) map.set(f.providerId, (map.get(f.providerId) ?? 0) + 1);
    return map;
  }, [memoryFiles]);
  const memoryFile = selectedMemory ? memoryFiles.find((f) => f.path === selectedMemory) : undefined;
  const nativeMismatches = useNativeMismatches(page === "memory" && memTab === "native");
  const mismatchedFiles = useMemo(() => new Set(nativeMismatches.keys()), [nativeMismatches]);
  const originSession =
    memoryFile?.originSessionId ? byIdentity.get(`${memoryFile.providerId}:${memoryFile.originSessionId}`) : undefined;
  // 记忆删掉了或第一次进来：选中筛选结果里最新的一条
  useEffect(() => {
    if (page !== "memory" || memTab !== "native" || !memoryList.data || memoryFile) return;
    const first = memoryFiltered[0] ?? memoryList.data.files[0];
    if (first) go({ page: "memory", memory: first.path }, true);
  }, [page, memTab, memoryList.data, memoryFile]); // eslint-disable-line react-hooks/exhaustive-deps

  const rescanMemory = async () => {
    const result = await memoryList.refetch();
    if (!result.error) toast.success(t("mnemo.memory.rescanned"));
  };

  const open = useCallback(
    (key: string) => {
      const target = byKey.get(key);
      if (!target) return;
      const hit = trimmed ? contentHits.get(`${target.providerId}:${target.sourcePath}`) : undefined;
      setInitialFind(hit !== undefined ? { query: trimmed, messageIndex: hit } : undefined);
      go({ page: "history", session: key });
    },
    [byKey, contentHits, trimmed, go],
  );

  // 从检索结果、待复核、调用记录、记忆证据打开会话：跳到那一段，有查询词时一并高亮
  const openAt = useCallback(
    (key: string, messageIndex?: number, findQuery?: string) => {
      if (!byKey.has(key)) return;
      setInitialFind(findQuery || messageIndex !== undefined ? { query: findQuery ?? "", messageIndex } : undefined);
      go({ page: "history", session: key });
    },
    [byKey, go],
  );
  const hasSession = useCallback((key: string) => byKey.has(key), [byKey]);
  const sessionKeyOf = useCallback((identity: string) => {
    const s = byIdentity.get(identity);
    return s ? getSessionKey(s) : undefined;
  }, [byIdentity]);
  const opener = useMemo(() => ({ hasSession, sessionKeyOf, onOpenSession: (key: string, index?: number) => openAt(key, index) }), [hasSession, sessionKeyOf, openAt]);
  const openMemory = useCallback(
    (id: string) => {
      setMemTab("all");
      setAllMemSel(id);
      go({ page: "memory" });
    },
    [go, setMemTab],
  );
  // 对话助手回答正文里的应用内链接（mnemo:go/… / mnemo:memory/…）
  const runChatTarget = useCallback(
    (a: ChatTarget) => {
      switch (a.page) {
        case "dashboard":
        case "dream":
        case "chat":
          go({ page: a.page });
          break;
        case "history": {
          const key = a.session ? sessionKeyOf(a.session) : undefined;
          if (key) openAt(key);
          else {
            if (a.session) toast.info(t("work.chat.sessionMissing"));
            navigate("history");
          }
          break;
        }
        case "memory":
          if (a.memoryId) openMemory(a.memoryId);
          else {
            setMemTab(a.tab ?? "all");
            go({ page: "memory" });
          }
          break;
        case "daily":
          setDailyView("calendar");
          go({ page: "daily", date: a.date && /^\d{4}-\d{2}-\d{2}$/.test(a.date) ? a.date : undefined });
          break;
        case "reports":
          setDailyView("reports");
          if (a.reportId) setReportFocus({ id: a.reportId, nonce: Date.now() });
          go({ page: "daily" });
          break;
        case "settings": {
          const known = SETTINGS_SECTIONS.find((x) => x.section === a.section);
          if (known && a.settingsTab && known.tabs?.includes(a.settingsTab)) setSettingsRequest({ tab: a.settingsTab, nonce: Date.now() });
          go({ page: "settings", section: known ? known.section : "general" });
          break;
        }
        case "profile":
          setProfileOpen(true);
          break;
        case "proactive":
          if (a.thread || a.proTab) setProFocus({ thread: a.thread, tab: a.proTab, nonce: Date.now() });
          go({ page: "proactive" });
          break;
      }
    },
    [go, navigate, openMemory, openAt, sessionKeyOf, setMemTab, setDailyView, t],
  );

  // 后台报告生成好了，提示里点「查看」
  const openReport = useCallback(
    (id: string) => {
      setDailyView("reports");
      setReportFocus({ id, nonce: Date.now() });
      go({ page: "daily" });
    },
    [go, setDailyView],
  );

  const nativeMemory = page === "memory" && memTab === "native";
  const allMemory = page === "memory" && memTab === "all";
  const allMem = useAllMemories(allMemory);
  const hasSider = page === "history" || nativeMemory || allMemory || page === "settings";
  const wideSider = page === "history" || nativeMemory || allMemory;
  const toggleSider = useCallback(() => hasSider && setSiderCollapsed((v) => !v), [hasSider]);

  // 快捷键：⌘[ 后退、⌘] 前进、⌘B 收起侧栏、⌘, 设置、⌘K 搜索会话
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey) return;
      const key = e.key.toLowerCase();
      if (key === "[") step(-1);
      else if (key === "]") step(1);
      else if (key === "b") toggleSider();
      else if (key === ",") navigate("settings");
      else if (key === "k") {
        // 在记忆页搜记忆，其他页面搜会话
        if (page !== "memory") navigate("history");
        setSiderCollapsed(false);
        window.setTimeout(() => (page === "memory" ? (memTab === "all" ? allMemSearchRef : memorySearchRef) : searchRef).current?.focus(), 0);
      } else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [step, toggleSider, navigate, page, memTab]);

  const copy = useCallback(
    async (text: string, message: string) => {
      try {
        await copyText(text);
        toast.success(message);
      } catch (error) {
        toast.error(extractErrorMessage(error) || t("common.error", { defaultValue: "复制失败" }));
      }
    },
    [t],
  );

  const launch = async (target: SessionMeta) => {
    const command = target.resumeCommand;
    if (!command) return;
    if (!isMac()) {
      void copy(command, t("sessionManager.resumeCopiedNoLaunch", { defaultValue: "已复制恢复命令" }));
      return;
    }
    try {
      await sessionsApi.launchTerminal({ command, cwd: target.projectDir ?? undefined });
      toast.success(t("sessionManager.launchedIn", { defaultValue: "已在 {{terminal}} 中运行恢复命令", terminal: t("mnemo.terminalApp") }));
    } catch (error) {
      await copyText(command).catch(() => undefined);
      toast.error(
        t("sessionManager.launchFailed", {
          defaultValue: "无法打开 {{terminal}}：{{error}}。恢复命令已复制，可以粘贴到任意终端运行。",
          terminal: t("mnemo.terminalApp"),
          error: extractErrorMessage(error) || t("common.unknown", { defaultValue: "未知" }),
        }),
      );
    }
  };

  // 主动层：会话 ID 是 `<agent>:<id>`（和 identityOf 一样）
  const openByIdentity = useCallback(
    (identity: string) => {
      const key = sessionKeyOf(identity);
      if (key) openAt(key);
      else {
        toast.info(t("work.chat.sessionMissing"));
        navigate("history");
      }
    },
    [sessionKeyOf, openAt, navigate, t],
  );
  const resumeByIdentity = async (identity: string) => {
    const target = byIdentity.get(identity);
    if (!target?.resumeCommand) return false;
    await launch(target);
    return true;
  };
  // 「主动」的角标：需要你里 60 分以上的张数（安静时段后端不更新）
  const proBadge = useQuery({ queryKey: ["proactive", "badge"], queryFn: proactiveApi.badge, refetchInterval: 60_000 });

  const rescan = async () => {
    const result = await list.refetch();
    if (!result.error) toast.success(t("mnemo.rescanned"));
  };

  const index = filtered.findIndex((s) => getSessionKey(s) === selected);
  const parent = session && parentKeyOf(session) ? byIdentity.get(parentKeyOf(session)!) : undefined;

  return (
    <TopBarSlotContext.Provider value={slot}>
      {/* relative：给无障碍用的绝对定位文字（sr-only）一个定位容器，否则它们挂到整页上把页面撑高，出现第二条滚动条 */}
      <div className="relative flex h-screen w-screen flex-col overflow-hidden bg-sidebar text-body text-fg-1">
        <WindowsTitleBar onAbout={() => go({ page: "settings", section: "about" })}>
          <TopBarNavigation canBack={panelOpen || nav.index > 0} canForward={nav.index < nav.stack.length - 1} onBack={() => step(-1)} onForward={() => step(1)} siderCollapsed={hasSider ? siderCollapsed : null} onToggleSider={toggleSider} />
        </WindowsTitleBar>
        <TopBar
          canBack={panelOpen || nav.index > 0}
          canForward={nav.index < nav.stack.length - 1}
          onBack={() => step(-1)}
          onForward={() => step(1)}
          siderCollapsed={hasSider ? siderCollapsed : null}
          onToggleSider={toggleSider}
          setSlot={setSlot}
          tabs={
            page === "history" && session ? (
              <SegmentedControl<ReaderView>
                size="sm"
                aria-label={t("mnemo.view.aria")}
                value={view}
                onValueChange={setView}
                items={[
                  { value: "chat", label: t("mnemo.view.chat") },
                  { value: "trace", label: t("mnemo.view.trace") },
                ]}
              />
            ) : undefined
          }
        />
        <div className="relative flex min-h-0 flex-1">
          <IconRail
            page={page}
            badges={{ dream: dream.data?.pendingProposals, proactive: proBadge.data }}
            pulse={{ dream: dream.data?.running?.status === "running" }}
            onNavigate={navigate}
            profileOpen={profileOpen}
            onToggleProfile={() => setProfileOpen((v) => !v)}
          />

          {/* 可收起的二级侧栏 */}
          {hasSider && (
            <aside
              aria-hidden={siderCollapsed || undefined}
              className={cn(
                "shrink-0 overflow-hidden transition-[width,opacity] duration-200 ease-out",
                siderCollapsed ? "pointer-events-none w-0 opacity-0" : "opacity-100",
                !siderCollapsed && (wideSider ? "w-[288px]" : "w-[208px]"),
              )}
            >
              <div className={cn("flex h-full flex-col pb-2", wideSider ? "w-[288px]" : "w-[208px]")}>
                {page === "history" ? (
                  <>
                    <div className="flex shrink-0 flex-col gap-2 px-3 pb-2 pt-1">
                      <div className="flex items-center gap-1.5">
                        <AgentFilterMenu apps={SESSION_APP_IDS} extras={extraApps} agent={agent} counts={counts} total={sessions.length} onChange={setAgent} />
                        <HoverTip content={t("mnemo.collapseAll")}>
                          <button
                            type="button"
                            aria-label={t("mnemo.collapseAll")}
                            onClick={() => setOverrides(new Map())}
                            disabled={![...overrides.values()].some(Boolean)}
                            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
                          >
                            <ChevronsDownUp className="h-4 w-4" strokeWidth={1.5} />
                          </button>
                        </HoverTip>
                        <HoverTip content={t("mnemo.rescan")}>
                          <button
                            type="button"
                            aria-label={t("mnemo.rescan")}
                            onClick={() => void rescan()}
                            disabled={list.isFetching}
                            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
                          >
                            <RefreshCw className={cn("h-4 w-4", list.isFetching && "animate-spin")} strokeWidth={1.5} />
                          </button>
                        </HoverTip>
                      </div>
                      <SearchField
                        ref={searchRef}
                        value={query}
                        onValueChange={setQuery}
                        busy={contentSearch.isFetching}
                        clearLabel={t("sessionManager.clearSearch", { defaultValue: "清空搜索" })}
                        aria-label={t("sessionManager.searchSessions", { defaultValue: "搜索会话" })}
                        placeholder={t("mnemo.searchPlaceholder")}
                        autoComplete="off"
                      />
                      <SegmentedControl<GroupMode>
                        size="sm"
                        aria-label={t("sessionManager.groupBy", { defaultValue: "分组方式" })}
                        value={group}
                        onValueChange={(value) => {
                          setGroup(value);
                          setOverrides(new Map());
                        }}
                        items={[
                          { value: "project", label: t("mnemo.groupProject") },
                          { value: "workspace", label: t("mnemo.groupWorkspace") },
                        ]}
                        className="w-full [&>button]:flex-1"
                      />
                    </div>
                    <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden" aria-label={t("mnemo.history")}>
                      {list.isError ? (
                        <p className="px-4 py-6 text-caption text-danger-text">
                          {t("mnemo.scanFailed", { error: extractErrorMessage(list.error) })}
                        </p>
                      ) : list.isLoading ? (
                        <p className="px-4 py-6 text-caption text-fg-2">{t("mnemo.scanning")}</p>
                      ) : !filtered.length ? (
                        <p className="px-4 py-6 text-caption text-fg-2">{trimmed ? t("mnemo.noMatch") : t("mnemo.noSessions")}</p>
                      ) : (
                        <SessionTree
                          sessions={filtered}
                          workspaces={workspaces}
                          agent={agent}
                          group={group}
                          query={trimmed}
                          selected={selected}
                          overrides={overrides}
                          onToggle={(key, value) => setOverrides((map) => new Map(map).set(key, value))}
                          onSelect={open}
                          extraNames={extraSourceNames}
                        />
                      )}
                    </div>
                    <div className="flex h-7 shrink-0 items-center gap-3 whitespace-nowrap px-4 text-caption text-fg-3">
                      <span className="shrink-0">{t("mnemo.sessionCount", { count: filtered.length })}</span>
                      <span className="ms-auto min-w-0 truncate" title={t("mnemo.readOnly")}>{t("mnemo.readOnly")}</span>
                    </div>
                  </>
                ) : nativeMemory ? (
                  <>
                    <div className="flex shrink-0 flex-col gap-2 px-3 pb-2 pt-1">
                      <div className="flex items-center gap-1.5">
                        <AgentFilterMenu
                          apps={MEMORY_APP_IDS}
                          agent={memAgent}
                          counts={memoryCounts}
                          total={memoryFiles.length}
                          onChange={(value) => {
                            setMemAgent(value);
                            setMemOverrides(new Map());
                          }}
                        />
                        <HoverTip content={t("mnemo.collapseAll")}>
                          <button
                            type="button"
                            aria-label={t("mnemo.collapseAll")}
                            onClick={() => setMemOverrides(new Map())}
                            disabled={![...memOverrides.values()].some(Boolean)}
                            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
                          >
                            <ChevronsDownUp className="h-4 w-4" strokeWidth={1.5} />
                          </button>
                        </HoverTip>
                        <HoverTip content={t("mnemo.memory.rescan")}>
                          <button
                            type="button"
                            aria-label={t("mnemo.memory.rescan")}
                            onClick={() => void rescanMemory()}
                            disabled={memoryList.isFetching}
                            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
                          >
                            <RefreshCw className={cn("h-4 w-4", memoryList.isFetching && "animate-spin")} strokeWidth={1.5} />
                          </button>
                        </HoverTip>
                      </div>
                      <SearchField
                        ref={memorySearchRef}
                        value={memQuery}
                        onValueChange={setMemQuery}
                        clearLabel={t("sessionManager.clearSearch", { defaultValue: "清空搜索" })}
                        aria-label={t("mnemo.memory.searchPlaceholder")}
                        placeholder={t("mnemo.memory.searchPlaceholder")}
                        autoComplete="off"
                      />
                    </div>
                    <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden" aria-label={t("mnemo.memory.title")}>
                      {memoryList.isError ? (
                        <p className="px-4 py-6 text-caption text-danger-text">
                          {t("mnemo.memory.scanFailed", { error: extractErrorMessage(memoryList.error) })}
                        </p>
                      ) : memoryList.isLoading ? (
                        <p className="px-4 py-6 text-caption text-fg-2">{t("mnemo.memory.scanning")}</p>
                      ) : !memoryFiltered.length ? (
                        <p className="px-4 py-6 text-caption text-fg-2">{memoryTrimmed ? t("mnemo.memory.noMatch") : t("mnemo.memory.empty")}</p>
                      ) : (
                        <MemoryTree
                          files={memoryFiltered}
                          workspaces={memoryWorkspaces}
                          agent={memAgent}
                          query={memoryTrimmed}
                          selected={selectedMemory}
                          overrides={memOverrides}
                          onToggle={(key, value) => setMemOverrides((map) => new Map(map).set(key, value))}
                          onSelect={(path) => go({ page: "memory", memory: path })}
                          mismatched={mismatchedFiles}
                        />
                      )}
                    </div>
                    <div className="flex h-7 shrink-0 items-center gap-3 whitespace-nowrap px-4 text-caption text-fg-3">
                      <span className="shrink-0">{t("mnemo.memory.count", { count: memoryFiltered.length })}</span>
                      <span className="ms-auto min-w-0 truncate" title={t("mnemo.memory.readOnly")}>{t("mnemo.memory.readOnly")}</span>
                    </div>
                  </>
                ) : allMemory ? (
                  <>
                    <AllMemoryFilters ref={allMemSearchRef} state={allMem} />
                    <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden" aria-label={t("mem.page.tabs.all")}>
                      <AllMemorySiderBody
                        state={allMem}
                        selected={allMemSel}
                        overrides={allMemOverrides}
                        onToggle={(key, value) => setAllMemOverrides((map) => new Map(map).set(key, value))}
                        onSelect={setAllMemSel}
                      />
                    </div>
                    <div className="flex h-7 shrink-0 items-center gap-3 whitespace-nowrap px-4 text-caption text-fg-3">
                      <span className="shrink-0">{t("mnemo.memory.count", { count: allMem.items.length })}</span>
                    </div>
                  </>
                ) : (
                  <SettingsNav section={section} onSelect={(s) => go({ page: "settings", section: s })} />
                )}
              </div>
            </aside>
          )}

          {/* 圆角内容区 */}
          <main
            id="content-area"
            className={cn(
              "relative mb-2 me-2 flex min-w-0 flex-1 flex-col overflow-hidden rounded-[10px] border border-border bg-app shadow-v7-sm",
              (!hasSider || siderCollapsed) && "ms-0",
            )}
          >
            {page === "history" ? (
              session ? (
                <>
                  {/* 轨迹视图：阅读页仍挂着（隐藏），顶栏里的标题和按钮照常可用 */}
                  {view === "trace" && (
                    <TrajectoryView
                      session={session}
                      messages={transcript.messages}
                      turnIndex={transcript.header?.turns ?? []}
                      loading={transcript.isLoading || transcript.isStreaming}
                      listQuery={trimmed}
                    />
                  )}
                  <div className={cn("flex min-h-0 flex-1 flex-col", view === "trace" && "hidden")}>
                    <SessionReader
                      key={getSessionKey(session)}
                      session={session}
                      appName={APP_DISPLAY_NAME[sessionAppOf(session) as SessionAppId] ?? extraSourceNames[session.providerId] ?? session.providerId}
                      transcript={transcript}
                      listQuery={trimmed}
                      initialFind={initialFind}
                      launchTerminal={isMac() ? t("mnemo.terminalApp") : null}
                      hasPrev={index > 0}
                      hasNext={index >= 0 && index < filtered.length - 1}
                      onPrev={() => index > 0 && open(getSessionKey(filtered[index - 1]))}
                      onNext={() => index >= 0 && index < filtered.length - 1 && open(getSessionKey(filtered[index + 1]))}
                      onBack={() => step(-1)}
                      onLaunch={() => void launch(session)}
                      onCopy={(text, message) => void copy(text, message)}
                      onOpenTerminalSettings={() => undefined}
                      onReload={async () => {
                        const result = (await transcript.refetch()) as { error?: unknown };
                        if (!result.error) toast.success(t("sessionManager.reloaded", { defaultValue: "已重新读取这个会话" }));
                      }}
                      onDelete={async () => {
                        if (!session.sourcePath) return;
                        try {
                          const saved = await sessionsApi.exportRaw(session.providerId, session.sourcePath);
                          if (saved) toast.success(t("mnemo.savedTo", { path: saved }));
                        } catch (error) {
                          toast.error(extractErrorMessage(error));
                        }
                      }}
                    />
                  </div>
                  {parent && <ParentBanner parent={parent} role={session.agentRole} onOpen={() => open(getSessionKey(parent))} />}
                </>
              ) : (
                <>
                  <TopBarTitle icon={<MessagesSquare className="h-4 w-4" strokeWidth={1.6} />} title={t("mnemo.history")} />
                  <div className="flex flex-1 items-center justify-center text-body text-fg-3">
                    {list.isLoading ? t("mnemo.scanning") : t("mnemo.pickSession")}
                  </div>
                </>
              )
            ) : page === "memory" && memTab !== "native" ? (
              <MemoryPage tab={memTab} onTabChange={setMemTab} opener={opener} selected={allMemSel} onSelect={setAllMemSel} />
            ) : page === "memory" ? (
              memoryFile ? (
                <MemoryReader
                  tabs={<MemoryTabs value={memTab} onChange={setMemTab} />}
                  key={memoryFile.path}
                  file={memoryFile}
                  workspaces={memoryWorkspaces}
                  originSession={originSession}
                  originTitle={originSession ? treeTitle(originSession) : undefined}
                  onOpenSession={(target) => open(getSessionKey(target))}
                  onCopy={(text, message) => void copy(text, message)}
                  mismatches={nativeMismatches.get(memoryFile.path)}
                  onOpenMemory={openMemory}
                />
              ) : (
                <>
                  <TopBarTitle icon={<Brain className="h-4 w-4" strokeWidth={1.6} />} title={t("mnemo.memory.title")} tabs={<MemoryTabs value={memTab} onChange={setMemTab} />} />
                  <div className="flex flex-1 items-center justify-center text-body text-fg-3">
                    {memoryList.isLoading ? t("mnemo.memory.scanning") : memoryFiles.length ? t("mnemo.memory.pick") : t("mnemo.memory.empty")}
                  </div>
                </>
              )
            ) : page === "daily" ? (
              <DailyPage opener={opener} date={current.date ?? null} onDateChange={(d) => go({ page: "daily", date: d ?? undefined })} view={dailyView} onViewChange={setDailyView} reportFocus={reportFocus}
                onOpenModels={() => {
                  requestRolesView();
                  go({ page: "settings", section: "models" });
                }}
              />
            ) : page === "dream" ? (
              <DreamPage opener={opener} />
            ) : page === "mcp" ? (
              <Suspense fallback={null}>
                <UnifiedMcpPanel />
              </Suspense>
            ) : page === "skills" ? (
              <Suspense fallback={null}>
                <UnifiedSkillsPanel />
              </Suspense>
            ) : page === "settings" ? (
              <SettingsContent
                section={section}
                request={section === "profile" ? settingsRequest : undefined}
                onSelect={(s) => go({ page: "settings", section: s })}
                retrieval={{ hasSession, sessionKeyOf, onOpenSession: openAt, onNavigate: runChatTarget }}
              />
            ) : page === "dashboard" ? (
              <Dashboard
                sessions={sessions}
                workspaces={workspaces}
                loading={list.isLoading}
                onOpenSession={open}
                onOpenHistory={() => navigate("history")}
                onOpenAllMemories={() => {
                  setMemTab("all");
                  go({ page: "memory" });
                }}
                onAsk={(text) => {
                  setChatIntent({ text, nonce: Date.now() });
                  go({ page: "chat" });
                }}
                attention={<HomeAttention onNavigate={runChatTarget} onOpenSession={openByIdentity} onResume={resumeByIdentity} />}
              />
            ) : page === "proactive" ? (
              <ProactivePage
                focus={proFocus}
                onNavigate={runChatTarget}
                onOpenSession={openByIdentity}
                onResume={resumeByIdentity}
                onAsk={(text) => {
                  setChatIntent({ text, nonce: Date.now() });
                  go({ page: "chat" });
                }}
              />
            ) : (
              <ChatPage
                initial={chatIntent}
                onNavigate={runChatTarget}
                onOpenModels={() => {
                  requestRolesView();
                  go({ page: "settings", section: "models" });
                }}
              />
            )}
          </main>
          <ReportJobWatcher onOpen={openReport} />
          <ProfilePanel
            open={profileOpen}
            onClose={closeProfile}
            onOpenDaily={(date) => {
              setProfileOpen(false);
              go({ page: "daily", date });
            }}
            onOpenSettings={() => {
              setProfileOpen(false);
              setSettingsRequest({ tab: "space", nonce: Date.now() });
              go({ page: "settings", section: "profile" });
            }}
            onNavigate={(target) => {
              setProfileOpen(false);
              runChatTarget(target);
            }}
            onDraftChat={(text) => {
              setProfileOpen(false);
              setChatIntent({ text, nonce: Date.now(), draft: true });
              go({ page: "chat" });
            }}
          />
        </div>
      </div>
    </TopBarSlotContext.Provider>
  );
}

/** 会话树顶部的 Agent 筛选 */
function AgentFilterMenu({
  apps,
  extras = [],
  agent,
  counts,
  total,
  onChange,
}: {
  /** 菜单里列出的 Agent（会话页列全部，记忆页只列支持记忆的） */
  apps: readonly AppId[];
  /** 自定义会话来源、钩子回写的来源（没有品牌图标） */
  extras?: { id: string; name: string }[];
  agent: AgentFilter;
  counts: Map<string, number>;
  total: number;
  onChange: (agent: AgentFilter) => void;
}) {
  const { t } = useTranslation();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="neutral" size="regular" className="min-w-0 flex-1 justify-start gap-2 pe-2 ps-2.5">
          {agent === "all" ? (
            <LayoutGrid aria-hidden="true" className="h-4 w-4 text-fg-2" strokeWidth={2} />
          ) : agent in APP_DISPLAY_NAME ? (
            <AppGlyph app={agent as AppId} size={16} badgeClassName="bg-surface" />
          ) : (
            <Puzzle aria-hidden="true" className="h-4 w-4 text-fg-2" strokeWidth={1.5} />
          )}
          <span className="min-w-0 flex-1 truncate text-start">
            {agent === "all"
              ? t("sessionManager.allApps", { defaultValue: "全部应用" })
              : (APP_DISPLAY_NAME[agent as AppId] ?? extras.find((x) => x.id === agent)?.name ?? agent)}
          </span>
          <span className="text-caption font-normal tabular-nums text-fg-2">{agent === "all" ? total : (counts.get(agent) ?? 0)}</span>
          <ChevronDown aria-hidden="true" className="h-3.5 w-3.5 text-fg-2" strokeWidth={2} />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-[264px] rounded-panel p-1 shadow-v7-md">
        <AgentMenuItem
          pressed={agent === "all"}
          icon={<LayoutGrid className="h-4 w-4 text-fg-2" strokeWidth={1.5} />}
          label={t("sessionManager.allApps", { defaultValue: "全部应用" })}
          count={String(total)}
          onSelect={() => onChange("all")}
        />
        <DropdownMenuSeparator />
        {apps.map((app) => (
          <AgentMenuItem
            key={app}
            pressed={agent === app}
            dimmed={!counts.get(app)}
            icon={<AppGlyph app={app} size={16} badgeClassName="bg-popover" />}
            label={APP_DISPLAY_NAME[app]}
            count={String(counts.get(app) ?? 0)}
            onSelect={() => onChange(app)}
          />
        ))}
        {extras.length > 0 && <DropdownMenuSeparator />}
        {extras.map((x) => (
          <AgentMenuItem
            key={x.id}
            pressed={agent === x.id}
            dimmed={!counts.get(x.id)}
            icon={<Puzzle className="h-4 w-4 text-fg-2" strokeWidth={1.5} />}
            label={x.name}
            count={String(counts.get(x.id) ?? 0)}
            onSelect={() => onChange(x.id)}
          />
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** 子 Agent 会话：在阅读页下方提示父会话，可一键跳回 */
function ParentBanner({ parent, role, onOpen }: { parent: SessionMeta; role?: string; onOpen: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex h-9 shrink-0 items-center gap-2 border-t border-border bg-subtle px-6 text-caption text-fg-2">
      <span>{role ? t("mnemo.subagentRole", { role }) : t("mnemo.subagent")}</span>
      <span aria-hidden="true">·</span>
      <span>{t("mnemo.parentSession")}</span>
      <button type="button" onClick={onOpen} className="min-w-0 truncate font-medium text-fg-1 underline-offset-2 hover:underline">
        {treeTitle(parent)}
      </button>
    </div>
  );
}

function AgentMenuItem({
  pressed,
  dimmed = false,
  icon,
  label,
  count,
  onSelect,
}: {
  pressed: boolean;
  dimmed?: boolean;
  icon: React.ReactNode;
  label: string;
  count: string;
  onSelect: () => void;
}) {
  return (
    <DropdownMenuItem
      role="menuitemradio"
      aria-checked={pressed}
      onSelect={onSelect}
      className={cn(sessionMenuItemClass, "gap-2 pe-2", pressed && "font-medium", dimmed && "text-fg-3")}
    >
      {icon}
      <span className="min-w-0 flex-1 truncate">{label}</span>
      <span className={cn("text-caption font-normal tabular-nums", dimmed ? "text-fg-3" : "text-fg-2")}>{count}</span>
      <Check aria-hidden="true" strokeWidth={1.5} className={cn("h-3.5 w-3.5 shrink-0", !pressed && "invisible")} />
    </DropdownMenuItem>
  );
}
