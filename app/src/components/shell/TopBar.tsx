// 统一顶栏：左边固定「后退 / 前进 / 收起侧栏」，右边是页面插槽——
// 各页面把自己的标题和操作按钮投射进来，内容区不再有第二行页头。
import { ChevronLeft, ChevronRight } from "lucide-react";
import { createContext, useContext, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { createPortal } from "react-dom";
import { HoverTip } from "@/components/ui/hover-tip";
import { DRAG_REGION_ATTR, DRAG_REGION_STYLE, isMac, isWindowsDesktop } from "@/lib/platform";
import { cn } from "@/lib/utils";

/** 顶栏插槽的 DOM 节点；为 null 时页面照常在内容区渲染自己的页头 */
export const TopBarSlotContext = createContext<HTMLElement | null>(null);

/** 把子元素投射到顶栏插槽 */
export function TopBarSlot({ children }: { children: ReactNode }) {
  const el = useContext(TopBarSlotContext);
  return el ? createPortal(children, el) : null;
}

const NO_DRAG = { WebkitAppRegion: "no-drag" } as React.CSSProperties;
const MOD = isMac() ? "⌘" : "Ctrl+";

/** 侧栏图标：圆角窗口 + 左侧竖线，展开时左栏填色 */
function SiderIcon({ collapsed }: { collapsed: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2.25" stroke="currentColor" strokeWidth="1.25" />
      <path d="M5.75 3v10" stroke="currentColor" strokeWidth="1.25" />
      {!collapsed && <rect x="2.5" y="3.5" width="2.6" height="9" rx="1" fill="currentColor" opacity="0.22" />}
    </svg>
  );
}

const topbarButton =
  "flex h-7 w-[30px] items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:pointer-events-none disabled:opacity-35";

interface TopBarProps {
  canBack: boolean;
  canForward: boolean;
  onBack: () => void;
  onForward: () => void;
  /** 当前页面没有可收起的侧栏时为 null */
  siderCollapsed: boolean | null;
  onToggleSider: () => void;
  setSlot: (el: HTMLDivElement | null) => void;
  /** 页面标题前的切换（会话页的「对话 / 轨迹」） */
  tabs?: ReactNode;
}

export function TopBarNavigation({ canBack, canForward, onBack, onForward, siderCollapsed, onToggleSider }: Omit<TopBarProps, "setSlot" | "tabs">) {
  const { t } = useTranslation();
  const hasSider = siderCollapsed !== null;
  const siderLabel = !hasSider
    ? t("mnemo.topbar.noSider")
    : siderCollapsed
      ? t("mnemo.topbar.expandSider")
      : t("mnemo.topbar.collapseSider");
  return (
      <div className="flex shrink-0 items-center gap-0.5" style={NO_DRAG}>
        {isWindowsDesktop() && <HoverTip content={siderLabel} side="bottom"><button type="button" aria-label={siderLabel} aria-pressed={hasSider ? !siderCollapsed : undefined} disabled={!hasSider} onClick={onToggleSider} className={cn(topbarButton, hasSider && !siderCollapsed && "text-fg-1")}><SiderIcon collapsed={!hasSider || Boolean(siderCollapsed)} /></button></HoverTip>}
        <HoverTip content={`${t("mnemo.topbar.back")}（${MOD}[）`} side="bottom">
          <button type="button" aria-label={t("mnemo.topbar.back")} disabled={!canBack} onClick={onBack} className={topbarButton}>
            <ChevronLeft className="h-[15px] w-[15px]" strokeWidth={1.6} />
          </button>
        </HoverTip>
        <HoverTip content={`${t("mnemo.topbar.forward")}（${MOD}]）`} side="bottom">
          <button type="button" aria-label={t("mnemo.topbar.forward")} disabled={!canForward} onClick={onForward} className={topbarButton}>
            <ChevronRight className="h-[15px] w-[15px]" strokeWidth={1.6} />
          </button>
        </HoverTip>
        {!isWindowsDesktop() && <HoverTip content={hasSider ? `${siderLabel}（${MOD}B）` : siderLabel} side="bottom">
          <button
            type="button"
            aria-label={siderLabel}
            aria-pressed={hasSider ? !siderCollapsed : undefined}
            disabled={!hasSider}
            onClick={onToggleSider}
            className={cn(topbarButton, hasSider && !siderCollapsed && "text-fg-1")}
          >
            <SiderIcon collapsed={!hasSider || Boolean(siderCollapsed)} />
          </button>
        </HoverTip>}
      </div>
  );
}

export function TopBar({ setSlot, tabs, ...navigation }: TopBarProps) {
  return (
    <header className={cn("relative z-30 flex h-11 shrink-0 select-none items-center gap-1.5 bg-sidebar", isMac() ? "pe-2 ps-[84px]" : "pe-2 ps-2.5")} {...DRAG_REGION_ATTR} style={DRAG_REGION_STYLE as React.CSSProperties}>
      {!isWindowsDesktop() && <><TopBarNavigation {...navigation} /><span aria-hidden="true" className="mx-1.5 h-[15px] w-px shrink-0 bg-border-strong opacity-60" /></>}
      {tabs && (
        <div className="me-2 flex shrink-0 items-center" style={NO_DRAG}>
          {tabs}
        </div>
      )}
      <div ref={setSlot} className="mnemo-topbar-slot flex h-full min-w-0 flex-1 items-center" {...DRAG_REGION_ATTR} />
    </header>
  );
}

/** 顶栏里的页面标题（没有专属页头的页面用）；`tabs` 放在标题后面（如设置页的分页滑块） */
export function TopBarTitle({ icon, title, sub, tabs, actions }: { icon?: ReactNode; title: ReactNode; sub?: ReactNode; tabs?: ReactNode; actions?: ReactNode }) {
  return (
    <TopBarSlot>
      <div className="flex h-full min-w-0 flex-1 items-center gap-2.5 ps-1" {...DRAG_REGION_ATTR}>
        {icon && <span className="pointer-events-none flex shrink-0 items-center text-fg-2">{icon}</span>}
        <span className="pointer-events-none truncate text-strong font-semibold text-fg-1">{title}</span>
        {sub && <span className="pointer-events-none truncate text-caption text-fg-3">{sub}</span>}
        {tabs && (
          <div className="ms-1.5 flex shrink-0 items-center" style={NO_DRAG}>
            {tabs}
          </div>
        )}
        <div className="flex-1" {...DRAG_REGION_ATTR} />
        {actions && (
          <div className="flex shrink-0 items-center gap-1.5" style={NO_DRAG}>
            {actions}
          </div>
        )}
      </div>
    </TopBarSlot>
  );
}
