// 应用图标 + 角标，图标是内置的品牌 SVG。
import { Monitor, Terminal } from "lucide-react";
import type { AppId as SessionAppId } from "@/lib/api";
import type { AppId as ConfigAppId } from "@/lib/api/types";
import { cn } from "@/lib/utils";
import { BRAND_SVGS, type BrandIcon } from "./brandIcons";

/** 会话页的 Agent 和 MCP / Skill 管理页的应用（cc-switch 的应用 ID）合在一起 */
type AppId = SessionAppId | ConfigAppId;

/** 应用名：品牌名不翻译 */
export const APP_DISPLAY_NAME: Record<AppId, string> = {
  claude: "Claude Code",
  codex: "Codex",
  dsh: "DeepSeek Harness",
  opencode: "OpenCode",
  openclaw: "OpenClaw",
  hermes: "Hermes",
  agy: "Antigravity",
  qoder: "Qoder (Global)",
  qoder_cn: "Qoder CN",
  workbuddy: "WorkBuddy",
  qwenwork: "千问办公",
  kimi: "Kimi Code",
  qwen: "Qwen Code",
  cursor: "Cursor",
  copilot: "GitHub Copilot",
  kiro: "Kiro",
  pi: "Pi",
  mcode: "MiniMax Code",
  octop: "Octop",
  zcode: "ZCode",
  muse: "Muse",
  cma: "Claude Managed Agents",
  // MCP / Skill 管理页另外用到的
  "claude-desktop": "Claude Desktop",
  gemini: "Gemini CLI",
  grokbuild: "Grok Build",
  omp: "Oh My Pi",
  codebuddy: "CodeBuddy",
};

const APP_ICON: Record<AppId, BrandIcon> = {
  claude: "claude",
  codex: "openai",
  dsh: "deepseek",
  opencode: "opencode",
  openclaw: "openclaw",
  hermes: "hermes",
  agy: "antigravity",
  qoder: "qoder",
  qoder_cn: "qoder",
  workbuddy: "workbuddy",
  qwenwork: "qwenwork",
  kimi: "kimi",
  qwen: "qwen",
  cursor: "cursor",
  copilot: "copilot",
  kiro: "kiro",
  pi: "pi",
  mcode: "minimax",
  octop: "octop",
  zcode: "zhipu",
  muse: "muse",
  cma: "claude",
  "claude-desktop": "claude",
  gemini: "gemini",
  grokbuild: "grok",
  omp: "omp",
  codebuddy: "codebuddy",
};

// Claude Code 的右下角小角标表示终端版
const APP_BADGE_ICON: Partial<Record<AppId, typeof Terminal>> = {
  claude: Terminal,
  "claude-desktop": Monitor,
};

interface AppGlyphProps {
  app: AppId;
  /** 图标边长：侧栏 16，页头 20 */
  size?: number;
  /** 角标底色要和所在的行一致，否则看起来像缺了一块 */
  badgeClassName?: string;
  className?: string;
}

/** 应用图标 + 角标（装饰性，名称由旁边的文字或按钮的 aria-label 提供）。 */
export function AppGlyph({ app, size = 16, badgeClassName, className }: AppGlyphProps) {
  const BadgeIcon = APP_BADGE_ICON[app];
  const svg = BRAND_SVGS[APP_ICON[app]];
  return (
    <span
      aria-hidden="true"
      className={cn("relative inline-flex shrink-0 items-center justify-center", className)}
      style={{ width: size + 2, height: size + 2 }}
    >
      {svg && (
        <span
          className="inline-flex items-center justify-center text-fg-1 [&>svg]:h-full [&>svg]:w-full"
          style={{ width: size, height: size }}
          // 内置静态 SVG，见 brandIcons.ts
          dangerouslySetInnerHTML={{ __html: svg }}
        />
      )}
      {BadgeIcon && (
        <span
          className={cn(
            "absolute -bottom-1 -right-1 flex h-[11px] w-[11px] items-center justify-center rounded-[3px] bg-sidebar text-fg-2",
            badgeClassName,
          )}
        >
          <BadgeIcon className="h-[9px] w-[9px]" strokeWidth={3} />
        </span>
      )}
    </span>
  );
}
