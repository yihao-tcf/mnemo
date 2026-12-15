// 身份卡片：头像（Emoji 或本地图片，可换）+ 名字 + 一句气质描述，下面是 USER / IDENTITY / SOUL / AGENTS 四份档案
// （头像面板里是四宫格：图标、名称、最近更新时间；「设置 → 身份」概览是列表行：图标、名称、一句摘要、修改日期）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { BadgeCheck, ChevronRight, Compass, ImageUp, Loader2, Pencil, ScrollText, Trash2, UserRound, type LucideIcon } from "lucide-react";
import { useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { brainApi, type DreamProposal, type ProfileCard } from "@/lib/api/brain";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export type CardKey = "user" | "identity" | "soul" | "agents";
export const CARD_KEYS: CardKey[] = ["user", "identity", "soul", "agents"];

export const PROPOSAL_KIND: Record<CardKey, DreamProposal["kind"]> = { user: "user_md", identity: "identity_md", soul: "soul_md", agents: "agents_md" };

/** 每份档案的图标和语义色（用应用自己的色板） */
export const CARD_LOOK: Record<CardKey, { icon: LucideIcon; tone: string }> = {
  user: { icon: UserRound, tone: "bg-direct-soft text-direct-text" },
  identity: { icon: BadgeCheck, tone: "bg-action-soft text-action-text" },
  soul: { icon: Compass, tone: "bg-route-soft text-route-text" },
  agents: { icon: ScrollText, tone: "bg-stack-soft text-stack-text" },
};

export interface Identity {
  name: string;
  character: string;
  vibe: string;
  emoji: string;
}

// 只在同一行里匹配（\s 会跨行吃到下一行）
const FIELD = (label: string) => new RegExp(`^[ \\t]*[-*][ \\t]*${label}[ \\t]*[：:][ \\t]*(.*)$`, "im");
/** 占位说明（例如 …）不算填了 */
const filled = (v?: string) => {
  const s = (v ?? "").trim();
  return s && !/^[（(]/.test(s) ? s : "";
};

/** IDENTITY.md 里的 Name / Character / Vibe / Emoji */
export function parseIdentity(content: string): Identity {
  const get = (label: string) => filled(content.match(FIELD(label))?.[1]);
  return { name: get("Name"), character: get("Character"), vibe: get("Vibe"), emoji: get("Emoji") };
}

/** 改 IDENTITY.md 里的一项（「- Emoji：🧠」）；没有这一项就加在末尾 */
export function setIdentityField(content: string, label: string, value: string): string {
  const re = FIELD(label);
  if (re.test(content)) return content.replace(re, (line) => line.replace(/([：:][ \t]*).*$/, `$1${value}`));
  const base = content.trimEnd() || "# IDENTITY — 身份名片";
  return `${base}\n- ${label}：${value}\n`;
}

/** 卡片上的一句摘要：第一条填了值的列表项（「称呼：小李」），没有就取第一段正文 */
export function cardSummary(content: string): string {
  const body = content.replace(/^---\n[\s\S]*?\n---\n/, "");
  for (const line of body.split("\n")) {
    const m = line.match(/^[ \t]*[-*][ \t]*(.+?)[ \t]*[：:][ \t]*(.+)$/);
    if (m && filled(m[2])) return `${m[1]}：${m[2].trim()}`;
  }
  const para = body.split("\n").find((l) => l.trim() && !l.trim().startsWith("#") && !l.trim().startsWith("<!--"));
  return filled(para?.replace(/^\s*[-*]\s*/, "")) || "";
}

const fmtCardDate = (ms?: number | null) => {
  if (!ms) return "—";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getMonth() + 1)}.${p(d.getDate())}.${String(d.getFullYear()).slice(2)}`;
};

export function useIdentityCards() {
  const cards = useQuery({ queryKey: ["brain", "profile", "cards"], queryFn: brainApi.profileCards, staleTime: 10_000 });
  const proposals = useQuery({ queryKey: ["brain", "proposals", "pending", ""], queryFn: () => brainApi.dreamProposals("pending"), staleTime: 10_000 });
  const byKey = new Map((cards.data?.cards ?? []).map((c) => [c.key, c]));
  const pendingOf = (key: CardKey) => (proposals.data ?? []).filter((p) => p.kind === PROPOSAL_KIND[key]).length;
  const identity = parseIdentity(byKey.get("identity")?.content ?? "");
  return { cards, byKey, pendingOf, identity };
}

export function useProfileAvatar() {
  return useQuery({ queryKey: ["brain", "profile", "avatar"], queryFn: brainApi.profileAvatar, staleTime: 60_000 });
}

/** 头像内容：换过本地图片用图片，否则用 IDENTITY.md 的 Emoji。外层负责尺寸、圆角和 overflow-hidden */
export function AvatarFace({ emoji }: { emoji?: string }) {
  const avatar = useProfileAvatar();
  const url = avatar.data?.dataUrl;
  if (url) return <img src={url} alt="" draggable={false} className="h-full w-full object-cover" />;
  return <span aria-hidden="true">{emoji || "🧠"}</span>;
}

const EMOJIS = ["🧠", "🐱", "🦊", "🐼", "🦉", "🐳", "🐙", "🦄", "🌱", "🌙", "⚡", "🔥", "🚀", "🪐", "🧭", "🎯", "🧩", "🔧", "📚", "✨", "🍵", "🎧", "👾", "🤖"];

/** 本地图片 → 居中裁成正方形、最长 512px 的 data URL（PNG 保留透明，其他转 JPEG） */
async function toAvatarDataUrl(file: File): Promise<string> {
  const bitmap = await createImageBitmap(file);
  const side = Math.min(bitmap.width, bitmap.height);
  const size = Math.min(512, side);
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("canvas");
  ctx.drawImage(bitmap, (bitmap.width - side) / 2, (bitmap.height - side) / 2, side, side, 0, 0, size, size);
  bitmap.close();
  return file.type === "image/png" ? canvas.toDataURL("image/png") : canvas.toDataURL("image/jpeg", 0.9);
}

/** 头像右下角的铅笔：上传本地图片 / 选 Emoji / 移除图片 */
export function AvatarEditor({ identityCard, emoji, className }: { identityCard?: ProfileCard; emoji?: string; className?: string }) {
  const { t } = useTranslation();
  const k = "brain.profile.panel.avatar";
  const queryClient = useQueryClient();
  const avatar = useProfileAvatar();
  const hasImage = !!avatar.data?.dataUrl;
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
      toast.success(t(`${k}.saved`));
      setOpen(false);
      void queryClient.invalidateQueries({ queryKey: ["brain", "profile"] });
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const onFile = (f?: File) => {
    if (!f) return;
    if (!f.type.startsWith("image/")) {
      toast.error(t(`${k}.notImage`));
      return;
    }
    void run(async () => brainApi.profileAvatarSet(await toAvatarDataUrl(f)));
  };
  const pickEmoji = (e: string) =>
    run(async () => {
      if (identityCard && e !== emoji) await brainApi.saveProfileCard("identity", setIdentityField(identityCard.content, "Emoji", e), identityCard.hash);
      if (hasImage) await brainApi.profileAvatarClear();
    });
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={t(`${k}.change`)}
          title={t(`${k}.change`)}
          className={cn("flex h-6 w-6 items-center justify-center rounded-full border border-border bg-surface text-fg-2 shadow-v7-sm transition-colors hover:text-fg-1", className)}
        >
          <Pencil className="h-3 w-3" strokeWidth={2} />
        </button>
      </PopoverTrigger>
      <PopoverContent side="bottom" align="center" sideOffset={8} className="w-64 rounded-[14px] border-border bg-surface p-2 shadow-v7-md">
        <input ref={file} type="file" accept="image/png,image/jpeg,image/webp,image/gif" className="hidden" onChange={(e) => onFile(e.target.files?.[0] ?? undefined)} />
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            if (file.current) file.current.value = "";
            file.current?.click();
          }}
          className="flex w-full items-center gap-2.5 rounded-[10px] px-2 py-2 text-start transition-colors hover:bg-subtle disabled:opacity-60"
        >
          <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-[9px] bg-subtle text-fg-2">
            {busy ? <Loader2 className="h-4 w-4 animate-spin" /> : <ImageUp className="h-4 w-4" strokeWidth={1.7} />}
          </span>
          <span className="min-w-0 flex-1">
            <span className="block text-body font-medium text-fg-1">{t(`${k}.upload`)}</span>
            <span className="block text-caption text-fg-3">{t(`${k}.uploadHint`)}</span>
          </span>
        </button>
        <div className="px-2 pb-1 pt-2 text-caption text-fg-3">{t(`${k}.emoji`)}</div>
        <div className="grid grid-cols-8 gap-0.5 px-1">
          {EMOJIS.map((e) => (
            <button
              key={e}
              type="button"
              disabled={busy || !identityCard}
              aria-label={e}
              aria-pressed={!hasImage && e === emoji}
              onClick={() => void pickEmoji(e)}
              className={cn("flex h-7 w-7 items-center justify-center rounded-[7px] text-[17px] transition-colors hover:bg-subtle disabled:opacity-60", !hasImage && e === emoji && "bg-selected ring-1 ring-action")}
            >
              {e}
            </button>
          ))}
        </div>
        {hasImage && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void run(() => brainApi.profileAvatarClear())}
            className="mt-1.5 flex w-full items-center gap-2 rounded-[10px] px-2 py-1.5 text-start text-caption text-fg-2 transition-colors hover:bg-subtle hover:text-danger-text disabled:opacity-60"
          >
            <Trash2 className="h-3.5 w-3.5" />
            {t(`${k}.remove`)}
          </button>
        )}
      </PopoverContent>
    </Popover>
  );
}

/** 居中的身份头部：头像（点了打开身份名片，右下角铅笔换头像）、名字、角色 / 气质 */
export function IdentityHero({ identity, identityCard, onOpen, children, className }: { identity: Identity; identityCard?: ProfileCard; onOpen?: () => void; children?: ReactNode; className?: string }) {
  const { t } = useTranslation();
  const k = "brain.profile.identityCard";
  const sub = [identity.character, identity.vibe].filter(Boolean).join(" · ");
  const face = "flex h-16 w-16 items-center justify-center overflow-hidden rounded-[20px] border border-border bg-subtle text-[34px] shadow-v7-sm";
  return (
    <div className={cn("flex flex-col items-center text-center", className)}>
      <div className="relative">
        {onOpen ? (
          <button type="button" onClick={onOpen} aria-label={t("brain.profile.panel.avatar.openCard")} className={cn(face, "transition-transform hover:scale-[1.03] focus-visible:outline focus-visible:outline-2 focus-visible:outline-action")}>
            <AvatarFace emoji={identity.emoji} />
          </button>
        ) : (
          <span className={face}>
            <AvatarFace emoji={identity.emoji} />
          </span>
        )}
        <AvatarEditor identityCard={identityCard} emoji={identity.emoji} className="absolute -bottom-1 -end-1.5" />
      </div>
      <div className="mt-2.5 max-w-full truncate text-title font-semibold text-fg-1">{identity.name || t(`${k}.unnamed`)}</div>
      <div className="mt-0.5 line-clamp-2 max-w-full text-caption text-fg-2">{sub || t(`${k}.noVibe`)}</div>
      {children}
    </div>
  );
}

/** 四份档案：一行一份（图标、名称、一句摘要、修改日期 / 待确认数），点开看全文 */
export function IdentityCardList({
  byKey,
  pendingOf,
  onOpen,
  active,
}: {
  byKey: Map<string, ProfileCard>;
  pendingOf: (key: CardKey) => number;
  onOpen: (key: CardKey) => void;
  /** 正在右侧打开的那份 */
  active?: CardKey;
}) {
  const { t } = useTranslation();
  const k = "brain.profile.identityCard";
  return (
    <ul className="m-0 flex list-none flex-col overflow-hidden rounded-[12px] border border-border bg-surface p-0">
      {CARD_KEYS.map((key, i) => {
        const card = byKey.get(key);
        const summary = card ? cardSummary(card.content) : "";
        const pending = pendingOf(key);
        const title = t(`${k}.cards.${key}`);
        const { icon: Icon, tone } = CARD_LOOK[key];
        return (
          <li key={key} className={cn(i > 0 && "border-t border-border")}>
            <button
              type="button"
              onClick={() => onOpen(key)}
              aria-current={active === key ? "true" : undefined}
              aria-label={pending ? t(`${k}.openPending`, { title, count: pending }) : t(`${k}.open`, { title })}
              className={cn("group flex w-full items-start gap-3 px-3 py-3 text-start transition-colors hover:bg-subtle", active === key && "bg-selected hover:bg-selected")}
            >
              <span aria-hidden="true" className={cn("mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px]", tone)}>
                <Icon className="h-[18px] w-[18px]" strokeWidth={1.7} />
              </span>
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-2">
                  <span className="text-body font-medium text-fg-1">{title}</span>
                  <span className="font-mono text-[10px] text-fg-3">{card?.rel.split("/").pop() ?? `${key}.md`}</span>
                </span>
                <span className={cn("mt-0.5 line-clamp-2 text-caption", summary ? "text-fg-2" : "text-fg-3")}>{summary || t(`${k}.empty`)}</span>
              </span>
              <span className="flex shrink-0 flex-col items-end gap-1 pt-0.5">
                {pending > 0 ? (
                  <span className="whitespace-nowrap rounded-full bg-action px-1.5 text-[10px] font-semibold leading-[18px] text-action-fg">{t(`${k}.pendingShort`, { count: pending })}</span>
                ) : (
                  <span className="font-mono text-[11px] tabular-nums text-fg-3">{fmtCardDate(card?.updatedAt)}</span>
                )}
                <ChevronRight className="h-3.5 w-3.5 text-fg-3 opacity-0 transition-opacity group-hover:opacity-100" />
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** 最近一次更新时间：今天 / 昨天只显示时分，今年显示月日，更早带年份 */
function fmtUpdated(ms: number | null | undefined, t: (k: string, o?: Record<string, unknown>) => string): string {
  if (!ms) return t("brain.profile.identityCard.never");
  const d = new Date(ms);
  const now = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  const hm = `${p(d.getHours())}:${p(d.getMinutes())}`;
  const dayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  if (ms >= dayStart) return t("brain.profile.identityCard.updatedToday", { time: hm });
  if (ms >= dayStart - 86_400_000) return t("brain.profile.identityCard.updatedYesterday", { time: hm });
  const date = d.getFullYear() === now.getFullYear() ? `${p(d.getMonth() + 1)}-${p(d.getDate())}` : `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
  return t("brain.profile.identityCard.updatedOn", { time: date });
}

/** 四份档案的四宫格：图标、名称、最近一次更新时间；有待确认提议时描边高亮并带数字 */
export function IdentityCardGrid({
  byKey,
  pendingOf,
  onOpen,
  active,
}: {
  byKey: Map<string, ProfileCard>;
  pendingOf: (key: CardKey) => number;
  onOpen: (key: CardKey) => void;
  /** 正在右侧打开的那份 */
  active?: CardKey;
}) {
  const { t } = useTranslation();
  const k = "brain.profile.identityCard";
  return (
    <ul className="m-0 grid list-none grid-cols-2 gap-2 p-0">
      {CARD_KEYS.map((key) => {
        const card = byKey.get(key);
        const pending = pendingOf(key);
        const title = t(`${k}.cards.${key}`);
        const { icon: Icon, tone } = CARD_LOOK[key];
        return (
          <li key={key}>
            <button
              type="button"
              onClick={() => onOpen(key)}
              aria-current={active === key ? "true" : undefined}
              aria-label={pending ? t(`${k}.openPending`, { title, count: pending }) : t(`${k}.open`, { title })}
              className={cn(
                "flex w-full flex-col items-start gap-2 rounded-[12px] border bg-surface p-3 text-start transition-colors hover:bg-subtle",
                pending > 0 ? "border-action/40" : "border-border",
                active === key && "bg-selected hover:bg-selected",
              )}
            >
              <span className="flex w-full items-start justify-between">
                <span aria-hidden="true" className={cn("flex h-8 w-8 items-center justify-center rounded-[9px]", tone)}>
                  <Icon className="h-4 w-4" strokeWidth={1.7} />
                </span>
                {pending > 0 && <span className="rounded-full bg-action px-1.5 text-[10px] font-semibold leading-[18px] text-action-fg tabular-nums">{pending}</span>}
              </span>
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="truncate text-body font-medium text-fg-1">{title}</span>
                <span className="truncate text-caption tabular-nums text-fg-3">{card?.content.trim() ? fmtUpdated(card.updatedAt, t) : t(`${k}.notFilled`)}</span>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
