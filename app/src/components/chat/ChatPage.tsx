// 「对话」页：和智忆助手的单一对话。
//   - 一条对话一直往下接；「新话题」插一条分隔线，之后模型不再看到之前的内容；「清空记录」删掉全部
//   - 发出后后台回答，正文流式出现（轮询 chatPoll）；离开页面也会跑完，回来接着看；回答中可以停止
//   - 往上滚能看历史；接近模型上下文上限时后端自动把较早的消息压缩成摘要（只显示一条小提示，不显示上下文大小）
//   - 助手调用的工具默认收起，展开每一项能看输入和结果
//   - 回答里的页面 / 记忆 / 报告 / 会话写成高亮链接（mnemo:go/…），点了跳转
//   - 首页顶部输入框带过来的消息（initial）进来就发，同一条只发一次（返回到这页不会再发）
//   - 距上次对话超过 30 分钟再发消息，后端自动开新话题（插一条分隔）
//   - 每条回答下面：用量（悬停看缓存命中、输入 / 输出明细）和发送时间
//   - 输入框底部切换对话模型和思考强度（ChatModelBar）
//   - 智忆主动推送的消息（定时简报、即时的待你拍板）以「智忆主动」样式出现，和回答区分开（09）
//   - 输入框上方的快捷问句：回答末尾的追问 + 按状态生成的问句，点了直接发，输入时收起（09）
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowUp, Check, ChevronRight, Copy, Database, Loader2, MessageCircle, MessageSquarePlus, Sparkles, Square, Trash2, Wrench, X } from "lucide-react";
import { forwardRef, useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ChatModelBar } from "@/components/chat/ChatModelBar";
import { ProposalById } from "@/components/dream/Proposals";
import { QuickPrompts, useStatePrompts } from "@/components/proactive/QuickPrompts";
import { openSessionLink, SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { TopBarTitle } from "@/components/shell/TopBar";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import { chatApi, parseMnemoLink, type ChatHistory, type ChatLive, type ChatMessage, type ChatTarget, type ChatTool, type ChatUsage } from "@/lib/api/chat";
import type { Followup } from "@/lib/api/proactive";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const KEY = ["chat", "history"] as const;
const LIVE_KEY = ["chat", "live"] as const;
const SUGGESTIONS = ["today", "weekly", "dream", "status", "models"] as const;

export interface ChatIntent {
  text: string;
  nonce: number;
  /** 只放进输入框、不直接发 */
  draft?: boolean;
}

/** 已经发过的首页消息（模块级：页面卸载再挂载也记得，返回时不会重发） */
let sentNonce: number | null = null;

export function ChatPage({ initial, onNavigate, onOpenModels }: { initial?: ChatIntent; onNavigate: (t: ChatTarget) => void; onOpenModels: () => void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  // 不在回答时每 30 秒看一眼：定时推送的「智忆主动」消息会自己出现
  const [watching, setWatching] = useState(false);
  const history = useQuery({ queryKey: KEY, queryFn: () => chatApi.history(), refetchInterval: watching ? false : 30_000 });
  const [older, setOlder] = useState<ChatMessage[]>([]);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [more, setMore] = useState<boolean | null>(null);
  // 点了发送、后端还没收下的消息
  const [sending, setSending] = useState<string | null>(null);
  const [input, setInput] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const stick = useRef(true);

  // 正在进行的回答：进页面时从历史里带出来，之后轮询（先写入 LIVE_KEY 防止上次残留的 running:false 立刻停掉轮询）
  useEffect(() => {
    if (history.data?.live.running) {
      queryClient.setQueryData<ChatLive>(LIVE_KEY, history.data.live);
      setWatching(true);
    }
  }, [history.data?.live, queryClient]);
  const live = useQuery({ queryKey: LIVE_KEY, queryFn: chatApi.poll, enabled: watching, refetchInterval: watching ? 250 : false });
  const liveData: ChatLive | undefined = watching ? (live.data ?? history.data?.live) : undefined;
  const running = !!liveData?.running || sending !== null;
  useEffect(() => {
    if (!watching || !live.data || live.data.running) return;
    setWatching(false);
    void queryClient.invalidateQueries({ queryKey: KEY });
    // 回答里可能在后台开始生成了报告或身份卡片修改提议
    void queryClient.invalidateQueries({ queryKey: ["memory", "reportJobs"] });
    void queryClient.invalidateQueries({ queryKey: ["brain", "proposals"] });
    // 问过的状态问句 24 小时内不再出
    void queryClient.invalidateQueries({ queryKey: ["proactive", "quick"] });
  }, [watching, live.data, queryClient]);

  const messages = (() => {
    const merged = new Map<number, ChatMessage>();
    for (const m of older) merged.set(m.id, m);
    for (const m of history.data?.messages ?? []) merged.set(m.id, m);
    return [...merged.values()].sort((a, b) => a.id - b.id);
  })();
  const canLoadMore = more ?? history.data?.more ?? false;
  const noModel = history.isSuccess && !history.data.model;

  const send = useCallback(
    async (raw: string) => {
      const text = raw.trim();
      if (!text || running) return;
      setSending(text);
      setInput("");
      stick.current = true;
      try {
        const r = await chatApi.send(text);
        const added = r.topicMessage ? [r.topicMessage, r.user] : [r.user];
        queryClient.setQueryData<ChatHistory>(KEY, (h) => (h ? { ...h, topic: r.user.topic, messages: [...h.messages, ...added] } : h));
        if (r.topicMessage) toast.info(t("work.chat.autoTopic"));
        queryClient.setQueryData<ChatLive>(LIVE_KEY, { running: true, userId: r.user.id, text: "", tools: [] });
        setWatching(true);
      } catch (e) {
        toast.error(extractErrorMessage(e));
        setInput(text);
      } finally {
        setSending(null);
        window.setTimeout(() => inputRef.current?.focus(), 0);
      }
    },
    [running, queryClient, t],
  );

  // 首页带过来的消息：历史加载完再发，同一个 nonce 只发一次；正在回答时先等它结束，不丢消息
  useEffect(() => {
    if (!initial || sentNonce === initial.nonce || !history.isSuccess) return;
    if (!initial.draft && running) return;
    sentNonce = initial.nonce;
    if (initial.draft) {
      setInput(initial.text);
      window.setTimeout(() => {
        const el = inputRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
      }, 0);
      return;
    }
    void send(initial.text);
  }, [initial, history.isSuccess, running, send]);

  // 新内容时滚到底（用户往上翻着看历史时不打扰）
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [messages.length, sending, liveData?.text, liveData?.tools?.length]);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const openLink = useCallback(
    (url: string) => {
      const target = parseMnemoLink(url);
      if (target) onNavigate(target);
      else if (/^mnemo:/i.test(url)) toast.error(t("work.chat.badLink"));
      else void openSessionLink(url).catch((e) => toast.error(extractErrorMessage(e)));
    },
    [onNavigate, t],
  );

  const loadOlder = async () => {
    const first = messages[0];
    if (!first || loadingOlder) return;
    setLoadingOlder(true);
    const el = scroller.current;
    const before = el ? el.scrollHeight - el.scrollTop : 0;
    try {
      const r = await chatApi.history(first.id, 100);
      // 把当前 history 里的消息也并进 older 快照，防止之后 history 窗口前移时边界消息丢失
      setOlder((o) => [...r.messages, ...o, ...(history.data?.messages ?? [])]);
      setMore(r.more);
      stick.current = false;
      requestAnimationFrame(() => {
        if (el) el.scrollTop = el.scrollHeight - before;
      });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setLoadingOlder(false);
    }
  };

  const newTopic = async () => {
    try {
      const r = await chatApi.newTopic();
      if (r.created && r.message) queryClient.setQueryData<ChatHistory>(KEY, (h) => (h ? { ...h, topic: r.topic, messages: [...h.messages, r.message!] } : h));
      else toast.info(t("work.chat.alreadyNew"));
      stick.current = true;
      inputRef.current?.focus();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  const clear = async () => {
    setConfirmClear(false);
    try {
      await chatApi.clear();
      setOlder([]);
      setMore(null);
      await queryClient.invalidateQueries({ queryKey: KEY });
      toast.success(t("work.chat.cleared"));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };

  const stop = () => void chatApi.stop().catch((e) => toast.error(extractErrorMessage(e)));

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void send(input);
    }
  };

  const empty = !history.isLoading && messages.length === 0 && sending === null;
  // 意图问句：当前话题最后一条是回答 / 推送消息时，用它下面的问句；新话题、空对话只放状态问句
  const lastMsg = messages[messages.length - 1];
  const intent: Followup[] = lastMsg && (lastMsg.role === "assistant" || lastMsg.role === "proactive") && !lastMsg.error ? (lastMsg.followups ?? []) : [];
  const statePrompts = useStatePrompts();
  return (
    <>
      <TopBarTitle
        icon={<MessageCircle className="h-4 w-4" strokeWidth={1.6} />}
        title={t("mnemo.nav.chat")}
        actions={
          <>
            <Button size="compact" variant="neutral" disabled={running} onClick={() => void newTopic()}>
              <MessageSquarePlus className="h-3.5 w-3.5" />
              {t("work.chat.newTopic")}
            </Button>
            <HoverTip content={t("work.chat.clear")}>
              <Button size="icon-compact" variant="ghost" aria-label={t("work.chat.clear")} disabled={running || messages.length === 0} onClick={() => setConfirmClear(true)}>
                <Trash2 className="h-4 w-4" />
              </Button>
            </HoverTip>
          </>
        }
      />
      <div className="flex min-h-0 flex-1 flex-col">
        <div
          ref={scroller}
          className="min-h-0 flex-1 overflow-y-auto"
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <div role="log" aria-label={t("mnemo.nav.chat")} className="mx-auto flex w-full max-w-[780px] flex-col gap-5 px-6 pb-6 pt-5">
            {canLoadMore && (
              <button type="button" onClick={() => void loadOlder()} className="self-center rounded-full px-3 py-1 text-caption text-fg-2 hover:bg-subtle">
                {t("work.chat.loadOlder")}
              </button>
            )}
            {empty && <Welcome onPick={(text) => void send(text)} showSuggestions={!statePrompts.data?.prompts.length} />}
            {messages.map((m, i) => (
              <MessageView key={m.id} m={m} sentAt={sentAtOf(messages, i)} onOpenLink={openLink} />
            ))}
            {sending !== null && <UserBubble text={sending} />}
            {(sending !== null || liveData?.running) && <LiveAnswer live={liveData} onOpenLink={openLink} />}
          </div>
        </div>
        <div className="shrink-0 px-6 pb-5 pt-2">
          <div className="mx-auto w-full max-w-[780px]">
            {noModel && (
              <Notice
                tone="warning"
                title={t("work.chat.noModel")}
                className="mb-2"
                actions={
                  <Button size="compact" variant="neutral" onClick={onOpenModels}>
                    {t("work.chat.openModels")}
                  </Button>
                }
              />
            )}
            <QuickPrompts intent={sending !== null || liveData?.running ? [] : intent} hidden={!!input.trim()} disabled={running} onPick={(text) => void send(text)} onLink={openLink} />
            <ChatInput
              ref={inputRef}
              value={input}
              onChange={setInput}
              onKeyDown={onKey}
              onSend={() => void send(input)}
              running={running}
              onStop={stop}
              toolbar={<ChatModelBar disabled={running} />}
            />
          </div>
        </div>
      </div>
      <ConfirmDialog
        isOpen={confirmClear}
        title={t("work.chat.clearConfirm")}
        message={t("work.chat.clearConfirmBody")}
        confirmText={t("work.chat.clear")}
        onCancel={() => setConfirmClear(false)}
        onConfirm={() => void clear()}
      />
    </>
  );
}

/** 输入框：Enter 发送、Shift+Enter 换行，高度随内容增长；回答中发送键变成停止 */
export const ChatInput = forwardRef<
  HTMLTextAreaElement,
  {
    value: string;
    onChange: (v: string) => void;
    onKeyDown: (e: KeyboardEvent<HTMLTextAreaElement>) => void;
    onSend: () => void;
    running?: boolean;
    onStop?: () => void;
    placeholder?: string;
    autoFocus?: boolean;
    /** 输入框底部一行（模型、思考设置），放在发送键左边；有它时输入框分两行 */
    toolbar?: ReactNode;
  }
>(function ChatInput({ value, onChange, onKeyDown, onSend, running, onStop, placeholder, autoFocus, toolbar }, ref) {
  const { t } = useTranslation();
  const stoppable = running && onStop;
  const label = stoppable ? t("work.chat.stop") : t("work.chat.send");
  const sendButton = (
    <HoverTip content={label}>
      <button
        type="button"
        aria-label={label}
        disabled={stoppable ? false : running || !value.trim()}
        onClick={stoppable ? onStop : onSend}
        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-action text-action-fg transition-opacity disabled:opacity-40"
      >
        {stoppable ? <Square className="h-3 w-3 fill-current" /> : running ? <Loader2 className="h-4 w-4 animate-spin" /> : <ArrowUp className="h-4 w-4" strokeWidth={2} />}
      </button>
    </HoverTip>
  );
  const box = toolbar ? "flex flex-col gap-1 py-2.5 pe-2.5 ps-4" : "flex items-end gap-2 py-2 pe-2 ps-4";
  return (
    <div className={cn("rounded-[18px] border border-border bg-surface shadow-v7-sm focus-within:border-action focus-within:ring-2 focus-within:ring-action/15", box)}>
      <textarea
        ref={ref}
        rows={1}
        value={value}
        autoFocus={autoFocus}
        onChange={(e) => {
          onChange(e.target.value);
          const el = e.currentTarget;
          el.style.height = "auto";
          el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
        }}
        onKeyDown={onKeyDown}
        placeholder={placeholder ?? t("work.chat.placeholder")}
        aria-label={placeholder ?? t("work.chat.placeholder")}
        className={cn(
          "block max-h-[200px] min-h-[32px] flex-1 resize-none bg-transparent py-1 text-body leading-6 text-fg-1 outline-none placeholder:text-fg-3 focus-visible:outline-none",
          toolbar && "w-full pe-1.5",
        )}
      />
      {toolbar ? (
        <div className="flex items-center justify-end gap-2">
          {toolbar}
          {sendButton}
        </div>
      ) : (
        sendButton
      )}
    </div>
  );
});

function Welcome({ onPick, showSuggestions }: { onPick: (text: string) => void; showSuggestions: boolean }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col items-center gap-4 py-16 text-center">
      <div className="flex h-12 w-12 items-center justify-center rounded-full bg-subtle text-[24px]">🧠</div>
      <div>
        <h2 className="m-0 text-[18px] font-semibold text-fg-1">{t("work.chat.welcome")}</h2>
        <p className="mt-1 text-body text-fg-3">{t("work.chat.welcomeHint")}</p>
      </div>
      {/* 主动层有状态问句时，输入框上方的问句取代这些写死的示例 */}
      <div className={cn("flex max-w-[560px] flex-wrap justify-center gap-2", !showSuggestions && "hidden")}>
        {SUGGESTIONS.map((k) => (
          <button key={k} type="button" onClick={() => onPick(t(`work.chat.suggest.${k}`))} className="rounded-full border border-border px-3 py-1.5 text-body text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1">
            {t(`work.chat.suggest.${k}`)}
          </button>
        ))}
      </div>
    </div>
  );
}

function UserBubble({ text }: { text: string }) {
  return <div className="max-w-[80%] self-end whitespace-pre-wrap break-words rounded-[16px] rounded-ee-[4px] bg-selected px-4 py-2.5 text-body text-fg-1">{text}</div>;
}

/** 回答对应的发送时间：它前面最近一条用户消息的时间 */
function sentAtOf(messages: ChatMessage[], i: number): number | undefined {
  if (messages[i].role !== "assistant") return undefined;
  for (let j = i - 1; j >= 0; j--) {
    if (messages[j].role === "user") return messages[j].createdAt;
    if (messages[j].role === "topic") break;
  }
  return undefined;
}

function MessageView({ m, sentAt, onOpenLink }: { m: ChatMessage; sentAt?: number; onOpenLink: (url: string) => void }) {
  const { t } = useTranslation();
  if (m.role === "topic")
    return (
      <div className="flex items-center gap-3 text-caption text-fg-3" role="separator">
        <span className="h-px flex-1 bg-border" />
        {t("work.chat.topicDivider", { time: new Date(m.createdAt).toLocaleString() })}
        <span className="h-px flex-1 bg-border" />
      </div>
    );
  if (m.role === "summary")
    return (
      <details className="group self-center text-caption text-fg-3">
        <summary className="cursor-pointer list-none rounded-full px-3 py-1 hover:bg-subtle">{t("work.chat.compressed")}</summary>
        <div className="mt-2 max-w-[640px] whitespace-pre-wrap rounded-panel border border-border bg-subtle px-4 py-3 text-start text-fg-2">{m.content}</div>
      </details>
    );
  if (m.role === "user") return <UserBubble text={m.content} />;
  if (m.role === "proactive") return <ProactiveMessage m={m} onOpenLink={onOpenLink} />;
  return <AssistantMessage m={m} sentAt={sentAt} onOpenLink={onOpenLink} />;
}

/** 智忆主动推送的消息：左边一道操作色，标题写推送名和时间；正文里的 mnemo: 链接照常能点 */
function ProactiveMessage({ m, onOpenLink }: { m: ChatMessage; onOpenLink: (url: string) => void }) {
  const { t } = useTranslation();
  const time = new Date(m.createdAt).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  return (
    <div className="flex flex-col gap-2 rounded-[12px] border border-border border-s-[3px] border-s-action bg-surface px-4 py-3">
      <div className="flex items-center gap-1.5 text-caption font-semibold text-action-text">
        <Sparkles className="h-3.5 w-3.5" strokeWidth={1.8} />
        {[t("pro.chat.label"), m.usage?.model, time].filter(Boolean).join(" · ")}
      </div>
      <div className="text-body text-fg-1">
        <SessionMarkdown content={m.content} onOpenLink={onOpenLink} />
      </div>
    </div>
  );
}

/** 流式正文里回答末尾的 <followups>（可能还没写完）：不显示 */
const FOLLOWUPS_TAG = "<followups>";
function hideFollowups(text: string) {
  const i = text.indexOf(FOLLOWUPS_TAG);
  if (i >= 0) return text.slice(0, i).trimEnd();
  // 标签还没写完（「<fol」）也先藏起来
  const j = text.lastIndexOf("<");
  if (j >= 0 && text.length - j < FOLLOWUPS_TAG.length && FOLLOWUPS_TAG.startsWith(text.slice(j))) return text.slice(0, j).trimEnd();
  return text;
}

/** 正在生成的回答：工具调用 + 流式正文 */
function LiveAnswer({ live, onOpenLink }: { live?: ChatLive; onOpenLink: (url: string) => void }) {
  const { t } = useTranslation();
  const tools = live?.tools ?? [];
  const text = hideFollowups(live?.text ?? "");
  const current = tools.find((x) => x.status === "running");
  return (
    <div className="flex flex-col gap-2" aria-busy="true">
      {tools.length > 0 && <ToolList tools={tools} />}
      {text && (
        <div className="text-body text-fg-1">
          <SessionMarkdown content={text} onOpenLink={onOpenLink} />
          {!current && <span className="ms-0.5 inline-block h-4 w-1.5 animate-pulse rounded-sm bg-fg-3 align-[-2px]" aria-hidden="true" />}
        </div>
      )}
      {(!text || current) && (
        <div className="flex items-center gap-2 text-body text-fg-3" role="status">
          <Loader2 className="h-4 w-4 animate-spin" />
          {current ? t("work.chat.usingTool", { name: current.name }) : t("work.chat.thinking")}
        </div>
      )}
    </div>
  );
}

function ToolList({ tools }: { tools: ChatTool[] }) {
  const { t } = useTranslation();
  return (
    <details className="group/tools self-stretch text-caption text-fg-3">
      <summary className="flex w-fit cursor-pointer list-none items-center gap-1 rounded-control px-1.5 py-0.5 hover:bg-subtle [&::-webkit-details-marker]:hidden">
        <Wrench className="h-3 w-3" strokeWidth={1.8} />
        {t("work.chat.toolsUsed", { count: tools.length })}
        <ChevronRight className="h-3 w-3 transition-transform group-open/tools:rotate-90" />
      </summary>
      <ul className="mt-1 flex flex-col gap-1 border-s border-border ps-3">
        {tools.map((x, i) => (
          <ToolItem key={i} tool={x} />
        ))}
      </ul>
    </details>
  );
}

const pretty = (v: unknown) => {
  if (typeof v === "string") {
    try {
      return JSON.stringify(JSON.parse(v), null, 2);
    } catch {
      return v;
    }
  }
  return JSON.stringify(v ?? {}, null, 2);
};

/** 一次工具调用：一行摘要，点开看输入和结果 */
function ToolItem({ tool }: { tool: ChatTool }) {
  const { t } = useTranslation();
  const running = tool.status === "running";
  return (
    <li>
      <details className="group/tool">
        <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-control px-1 py-0.5 hover:bg-subtle [&::-webkit-details-marker]:hidden">
          {running ? <Loader2 className="h-3 w-3 animate-spin" /> : tool.ok === false ? <X className="h-3 w-3 text-danger-text" /> : <Check className="h-3 w-3 text-success-text" />}
          <span className="font-mono text-fg-2">{tool.name}</span>
          {tool.arg && <span className="min-w-0 truncate">{tool.arg}</span>}
          <ChevronRight className="h-3 w-3 shrink-0 transition-transform group-open/tool:rotate-90" />
        </summary>
        <div className="mb-1 ms-4 mt-1 flex flex-col gap-2">
          <ToolBlock label={t("work.chat.toolInput")} text={pretty(tool.args)} />
          {running ? (
            <p className="text-fg-3">{t("work.chat.toolRunning")}</p>
          ) : tool.result != null ? (
            <ToolBlock label={t("work.chat.toolResult")} text={pretty(tool.result)} danger={tool.ok === false} />
          ) : (
            <p className="text-fg-3">{t("work.chat.toolNoResult")}</p>
          )}
        </div>
      </details>
    </li>
  );
}

function ToolBlock({ label, text, danger }: { label: string; text: string; danger?: boolean }) {
  return (
    <div className="flex flex-col gap-1">
      <span className="font-medium text-fg-2">{label}</span>
      <pre className={cn("max-h-[260px] overflow-auto whitespace-pre-wrap break-all rounded-control border border-border bg-subtle px-3 py-2 font-mono text-[11px] leading-[17px] text-fg-1", danger && "text-danger-text")}>{text}</pre>
    </div>
  );
}

/** 这条回答里生成的身份卡片修改提议 ID */
function proposalIds(tools: ChatTool[]): string[] {
  return tools
    .filter((x) => x.name === "propose_profile_edit" && x.ok && x.result)
    .map((x) => {
      try {
        return (JSON.parse(x.result!) as { proposalId?: string }).proposalId ?? "";
      } catch {
        return "";
      }
    })
    .filter(Boolean);
}

/** 回答下面：身份卡片的修改提议（Diff + 采纳 / 先编辑 / 忽略），确认后才写进卡片 */
function ChatProposals({ tools }: { tools: ChatTool[] }) {
  const ids = proposalIds(tools);
  if (!ids.length) return null;
  return (
    <div className="flex max-w-[720px] flex-col gap-2">
      {ids.map((id) => (
        <ProposalById key={id} id={id} />
      ))}
    </div>
  );
}

/** Token 数的简写：9.8M / 12.3K / 860 */
const compact = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e4 ? `${(n / 1e3).toFixed(1)}K` : n.toLocaleString());

/** 发送时间：今年的不写年份 */
function fmtSent(ms: number) {
  const d = new Date(ms);
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleString(undefined, { ...(sameYear ? {} : { year: "numeric" }), month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

/** 回答下面的用量：简写一个总数，悬停看模型、缓存命中和明细（接口没报缓存时不显示缓存几行） */
function UsageChip({ u }: { u: ChatUsage }) {
  const { t } = useTranslation();
  const k = "work.chat.usage";
  const total = u.input + u.output;
  const cached = u.cacheRead > 0 || u.cacheWrite > 0;
  const rows: [string, string][] = [];
  if (u.model) rows.push([t(`${k}.model`), u.model]);
  if (u.thinking && u.thinking !== "off") rows.push([t(`${k}.thinking`), u.thinking === "on" ? t("work.chat.model.thinkingOn") : t(`work.chat.model.effort.${u.thinking}`)]);
  if (cached) {
    if (u.input > 0) rows.push([t(`${k}.cacheHit`), `${((u.cacheRead / u.input) * 100).toFixed(1)}%`]);
    rows.push([t(`${k}.uncached`), `${Math.max(0, u.input - u.cacheRead - u.cacheWrite).toLocaleString()} tok`]);
    rows.push([t(`${k}.cacheRead`), `${u.cacheRead.toLocaleString()} tok`]);
    if (u.cacheWrite > 0) rows.push([t(`${k}.cacheWrite`), `${u.cacheWrite.toLocaleString()} tok`]);
  } else {
    rows.push([t(`${k}.input`), `${u.input.toLocaleString()} tok`]);
  }
  rows.push([t(`${k}.output`), `${u.output.toLocaleString()} tok`]);
  const card = (
    <div className="flex w-[280px] flex-col gap-2 py-1">
      <div className="flex items-center gap-2 border-b border-border pb-2 font-medium text-fg-1">
        <Database className="h-3.5 w-3.5" strokeWidth={1.7} />
        <span className="flex-1">{t(`${k}.title`)}</span>
        <span className="tabular-nums">{total.toLocaleString()} tok</span>
      </div>
      {rows.map(([label, value]) => (
        <div key={label} className="flex items-baseline gap-3">
          <span className="shrink-0 text-fg-3">{label}</span>
          <span className="min-w-0 flex-1 truncate text-end tabular-nums text-fg-1">{value}</span>
        </div>
      ))}
    </div>
  );
  if (total === 0) return null;
  return (
    <HoverTip content={card} side="top" variant="card">
      <span tabIndex={0} className="flex h-7 cursor-default items-center gap-1 rounded-control px-2 text-caption text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1 focus-visible:bg-subtle">
        <Database className="h-3.5 w-3.5" strokeWidth={1.7} />
        {t(`${k}.chip`, { total: `${compact(total)} tok` })}
        {cached && u.input > 0 && <span className="text-fg-3">· {Math.round((u.cacheRead / u.input) * 100)}%</span>}
      </span>
    </HoverTip>
  );
}

function AssistantMessage({ m, sentAt, onOpenLink }: { m: ChatMessage; sentAt?: number; onOpenLink: (url: string) => void }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <div className="group flex flex-col gap-2">
      {m.tools.length > 0 && <ToolList tools={m.tools} />}
      {m.error ? (
        <p className="rounded-panel border border-danger/30 bg-danger/5 px-4 py-2.5 text-body text-danger-text">{m.content}</p>
      ) : (
        <div className="text-body text-fg-1">
          <SessionMarkdown content={m.content} onOpenLink={onOpenLink} />
        </div>
      )}
      <ChatProposals tools={m.tools} />
      <div className="flex items-center gap-1">
        {!m.error && (
          <HoverTip content={t("work.chat.copy")}>
            <button
              type="button"
              aria-label={t("work.chat.copy")}
              className="flex h-7 w-7 items-center justify-center rounded-control text-fg-3 hover:bg-subtle hover:text-fg-1"
              onClick={() =>
                void copyText(m.content).then(() => {
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1500);
                })
              }
            >
              {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
            </button>
          </HoverTip>
        )}
        {m.usage && <UsageChip u={m.usage} />}
        {sentAt && (
          <HoverTip content={t("work.chat.usage.sentAt", { time: new Date(sentAt).toLocaleString() })}>
            <span className="px-1 text-caption tabular-nums text-fg-3">{fmtSent(sentAt)}</span>
          </HoverTip>
        )}
      </div>
    </div>
  );
}
