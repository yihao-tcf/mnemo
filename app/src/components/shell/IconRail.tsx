// 最左侧常驻图标栏：顶部对齐，最上面是头像，点开右侧的身份面板（动态 / 身份）；
// 下面按组排菜单（首页、对话、主动 | 记忆、历史会话、笔记日历）；最下面是一个菜单按钮，鼠标移上去展开
// Dreaming和设置（Dreaming 运行时按钮带呼吸指示，有待确认提议时带小圆点）。
import {
  Brain,
  CalendarDays,
  LayoutDashboard,
  MessageCircle,
  MessagesSquare,
  Moon,
  Menu,
  Server,
  Settings,
  Sparkles,
  type LucideIcon,
} from "lucide-react";
import { SkillsIcon } from "@/components/BrandIcons";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AvatarFace, CARD_KEYS, useIdentityCards } from "@/components/profile/IdentityCards";
import { HoverTip } from "@/components/ui/hover-tip";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { isMac } from "@/lib/platform";
import { cn } from "@/lib/utils";

export type Page =
  | "dashboard"
  | "chat"
  | "proactive"
  | "daily"
  | "memory"
  | "dream"
  | "history"
  | "mcp"
  | "skills"
  | "settings";

type RailIcon = LucideIcon | ((props: { className?: string; strokeWidth?: number }) => JSX.Element);

/** Skills 图标（取自 cc-switch），和 lucide 图标同样接收 className */
function SkillsRailIcon({ className }: { className?: string; strokeWidth?: number }) {
  return <SkillsIcon className={className} />;
}

export const NAV_ITEMS: { page: Exclude<Page, "settings">; icon: RailIcon }[] = [
  { page: "dashboard", icon: LayoutDashboard },
  { page: "chat", icon: MessageCircle },
  { page: "proactive", icon: Sparkles },
  { page: "memory", icon: Brain },
  { page: "history", icon: MessagesSquare },
  { page: "daily", icon: CalendarDays },
  { page: "dream", icon: Moon },
  { page: "mcp", icon: Server },
  { page: "skills", icon: SkillsRailIcon },
];

/** 侧栏上直接显示的菜单分组（Dreaming 在底部菜单里） */
const NAV_GROUPS = [
  NAV_ITEMS.filter((i) => i.page === "dashboard" || i.page === "chat" || i.page === "proactive"),
  NAV_ITEMS.filter((i) => i.page === "memory" || i.page === "history" || i.page === "daily"),
  // MCP / Skills 管理（移植自 cc-switch）
  NAV_ITEMS.filter((i) => i.page === "mcp" || i.page === "skills"),
];

const railButton =
  "group relative flex h-10 w-10 items-center justify-center rounded-[12px] text-fg-2 transition-[background-color,color,transform] duration-200 hover:bg-subtle hover:text-fg-1 active:scale-[0.92] motion-reduce:active:scale-100";

/** 菜单图标的悬停动效：鼠标移上去带回弹地放大，移开缩回；系统开了「减少动态效果」时不动 */
const railIcon =
  "h-5 w-5 transition-transform duration-300 ease-spring group-hover:scale-[1.2] motion-reduce:transition-none motion-reduce:group-hover:scale-100";

function Badge({ n, className }: { n?: number; className?: string }) {
  if (!n) return null;
  return (
    <span
      className={cn(
        "flex h-4 min-w-4 items-center justify-center rounded-full bg-action px-1 text-[10px] font-semibold leading-none text-action-fg",
        className,
      )}
    >
      {n > 99 ? "99+" : n}
    </span>
  );
}

function PulseDot() {
  return (
    <span aria-hidden="true" className="absolute bottom-1 right-1 flex h-2 w-2">
      <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-action opacity-60" />
      <span className="relative inline-flex h-2 w-2 rounded-full bg-action" />
    </span>
  );
}

interface IconRailProps {
  page: Page;
  /** 图标右上角的数字（如待确认的提议数） */
  badges?: Partial<Record<Page, number>>;
  /** 图标带呼吸指示（Dreaming 运行中） */
  pulse?: Partial<Record<Page, boolean>>;
  onNavigate: (page: Page) => void;
  /** 身份面板是否开着 */
  profileOpen: boolean;
  onToggleProfile: () => void;
}

export function IconRail({ page, badges, pulse, onNavigate, profileOpen, onToggleProfile }: IconRailProps) {
  const { t } = useTranslation();
  return (
    <aside aria-label={t("mnemo.nav.main")} className="flex w-[60px] shrink-0 flex-col items-center pb-3 pt-2">
      {/* 顶部对齐，位置不随窗口高度变化：头像 → 入口 → 资料；Dreaming 和设置收进底部菜单 */}
      <Avatar open={profileOpen} onClick={onToggleProfile} />
      <Divider className="mb-2 mt-3" />
      <nav className="flex flex-col items-center gap-1.5">
        {NAV_GROUPS.map((group, i) => (
          <div key={i} className="contents">
            {i > 0 && <Divider className="my-1" />}
            {group.map(({ page: key, icon: Icon }) => {
              const active = page === key;
              const label = t(`mnemo.nav.${key}`);
              return (
                <HoverTip key={key} content={label} side="right">
                  <button
                    type="button"
                    aria-label={label}
                    aria-current={active ? "page" : undefined}
                    onClick={() => onNavigate(key)}
                    className={cn(railButton, active && "bg-selected text-fg-1 hover:bg-selected")}
                  >
                    <Icon className={railIcon} strokeWidth={1.6} />
                    <Badge n={badges?.[key]} className="absolute -right-0.5 -top-0.5" />
                  </button>
                </HoverTip>
              );
            })}
          </div>
        ))}
      </nav>
      <div className="flex-1" />
      <MoreMenu page={page} badges={badges} pulse={pulse} onNavigate={onNavigate} />
    </aside>
  );
}

function Divider({ className }: { className?: string }) {
  return <div aria-hidden="true" className={cn("h-px w-6 shrink-0 bg-border", className)} />;
}

/** 底部菜单：鼠标移上去（或点击）展开 Dreaming和设置。Dreaming 运行中 / 有待确认提议时按钮本身也带提示 */
function MoreMenu({
  page,
  badges,
  pulse,
  onNavigate,
}: Pick<IconRailProps, "page" | "badges" | "pulse" | "onNavigate">) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const closeTimer = useRef<number | undefined>(undefined);
  const cancelClose = () => window.clearTimeout(closeTimer.current);
  const show = () => {
    cancelClose();
    setOpen(true);
  };
  const hideSoon = () => {
    cancelClose();
    closeTimer.current = window.setTimeout(() => setOpen(false), 180);
  };
  useEffect(() => cancelClose, []);

  const running = !!pulse?.dream;
  const pending = badges?.dream ?? 0;
  const active = page === "dream" || page === "settings";
  const go = (p: Page) => {
    setOpen(false);
    onNavigate(p);
  };
  const triggerLabel = [t("mnemo.nav.more"), running ? `${t("mnemo.nav.dream")} · ${t("mnemo.nav.running")}` : ""]
    .filter(Boolean)
    .join(" · ");

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={triggerLabel}
          onPointerEnter={show}
          onPointerLeave={hideSoon}
          className={cn(railButton, (active || open) && "bg-selected text-fg-1 hover:bg-selected")}
        >
          <Menu className={railIcon} strokeWidth={1.6} />
          {running && <PulseDot />}
          {!running && pending > 0 && (
            <span aria-hidden="true" className="absolute right-1.5 top-1.5 h-2 w-2 rounded-full bg-action" />
          )}
        </button>
      </PopoverTrigger>
      <PopoverContent
        side="right"
        align="end"
        sideOffset={10}
        onPointerEnter={show}
        onPointerLeave={hideSoon}
        onOpenAutoFocus={(e) => e.preventDefault()}
        className="w-60 rounded-[14px] border-border bg-surface p-1.5 shadow-v7-md"
      >
        <MenuRow
          icon={Moon}
          label={t("mnemo.nav.dream")}
          active={page === "dream"}
          iconClassName={running ? "animate-pulse text-action-text" : undefined}
          onClick={() => go("dream")}
          trailing={
            running ? (
              <span className="text-xs text-action-text">{t("mnemo.nav.running")}</span>
            ) : (
              <Badge n={pending} />
            )
          }
        />
        <div aria-hidden="true" className="mx-2 my-1 h-px bg-border" />
        <MenuRow
          icon={Settings}
          label={t("mnemo.account.settings")}
          active={page === "settings"}
          onClick={() => go("settings")}
          trailing={<kbd className="font-sans text-xs text-fg-3">{isMac() ? "⌘," : "Ctrl+,"}</kbd>}
        />
      </PopoverContent>
    </Popover>
  );
}

function MenuRow({
  icon: Icon,
  label,
  active,
  iconClassName,
  trailing,
  onClick,
}: {
  icon: LucideIcon;
  label: string;
  active?: boolean;
  iconClassName?: string;
  trailing?: ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      className={cn(
        "flex h-9 w-full items-center gap-2.5 rounded-[10px] px-2.5 text-left text-sm text-fg-1 transition-colors hover:bg-subtle",
        active && "bg-selected hover:bg-selected",
      )}
    >
      <Icon className={cn("h-4 w-4 shrink-0 text-fg-2", iconClassName)} strokeWidth={1.7} />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {trailing}
    </button>
  );
}

/** 菜单组最上面的头像：IDENTITY.md 的 Emoji；有待确认的身份提议时带角标 */
function Avatar({ open, onClick }: { open: boolean; onClick: () => void }) {
  const { t } = useTranslation();
  const { pendingOf, identity } = useIdentityCards();
  const pending = CARD_KEYS.reduce((n, k) => n + pendingOf(k), 0);
  const label = [t("mnemo.account.menu"), identity.name, pending ? t("brain.profile.identityCard.pending", { count: pending }) : ""].filter(Boolean).join(" · ");
  return (
    <HoverTip content={label} side="right">
      <button
        type="button"
        aria-label={label}
        aria-expanded={open}
        aria-controls="profile-panel"
        onClick={onClick}
        className={cn(
          "relative flex h-11 w-11 items-center justify-center rounded-[14px] border border-border bg-subtle text-[22px] shadow-v7-sm transition-[box-shadow,transform] duration-300 ease-spring hover:scale-[1.08] active:scale-95 motion-reduce:transition-none motion-reduce:hover:scale-100",
          open && "ring-2 ring-action ring-offset-2 ring-offset-sidebar",
        )}
      >
        <span aria-hidden="true" className="flex h-full w-full items-center justify-center overflow-hidden rounded-[13px]">
          <AvatarFace emoji={identity.emoji} />
        </span>
        <Badge n={pending} className="absolute -right-1 -top-1" />
      </button>
    </HoverTip>
  );
}
