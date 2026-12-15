// 记忆相关页面共用的小件：徽章、Diff 视图、Markdown 编辑框、时间格式化、空状态。
import { Loader2 } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { fieldClass } from "@/components/ui/input";
import type { DiffLine } from "@/lib/api/brain";
import { cn } from "@/lib/utils";

export const pad2 = (n: number) => String(n).padStart(2, "0");
export const ymd = (d: Date) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
export const todayStr = () => ymd(new Date());
export const fmtTime = (ms?: number | null) => (ms ? new Date(ms).toLocaleString() : "—");
export const fmtClock = (ms?: number | null) => (ms ? new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : "");
export const baseName = (p?: string | null) => (p ? (p.split("/").filter(Boolean).pop() ?? p) : "");
export const fmtNum = (n?: number | null) => (n ?? 0).toLocaleString();

/** 相对时间：刚刚 / N 分钟前 / N 小时前 / 日期 */
export function useAgo() {
  const { t } = useTranslation();
  return (ms?: number | null) => {
    if (!ms) return "—";
    const s = Math.max(0, (Date.now() - ms) / 1000);
    if (s < 60) return t("brain.common.justNow");
    if (s < 3600) return t("brain.common.minutesAgo", { n: Math.floor(s / 60) });
    if (s < 86400) return t("brain.common.hoursAgo", { n: Math.floor(s / 3600) });
    return new Date(ms).toLocaleDateString();
  };
}

export type Tone = "neutral" | "action" | "success" | "warning" | "danger";
const TONE: Record<Tone, string> = {
  neutral: "bg-subtle text-fg-2",
  action: "bg-action/10 text-action-text",
  success: "bg-success-soft text-success-text",
  warning: "bg-warning-soft text-warning-text",
  danger: "bg-danger-soft text-danger-text",
};

export function Pill({ tone = "neutral", className, children, title }: { tone?: Tone; className?: string; children: ReactNode; title?: string }) {
  return (
    <span title={title} className={cn("inline-flex shrink-0 items-center gap-1 rounded-[4px] px-1.5 text-[11px] leading-[18px]", TONE[tone], className)}>
      {children}
    </span>
  );
}

/** 「与事实不符」红色徽章 */
export function MismatchBadge({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <Pill tone="danger" className={cn("font-medium", className)}>
      {t("brain.verify.mismatchBadge")}
    </Pill>
  );
}

/** 统一 Diff：+ 绿 - 红，空格行灰；行数多时折叠中间不变的部分 */
export function DiffView({ lines, className, maxHeight = "max-h-[420px]" }: { lines: DiffLine[]; className?: string; maxHeight?: string }) {
  const { t } = useTranslation();
  if (!lines.length) return <div className="px-3 py-2 text-caption text-fg-3">{t("brain.common.noChanges")}</div>;
  // 只保留改动附近 3 行上下文
  const keep = new Set<number>();
  lines.forEach((l, i) => {
    if (l.op !== " ") for (let j = Math.max(0, i - 3); j <= Math.min(lines.length - 1, i + 3); j++) keep.add(j);
  });
  const rows: (DiffLine | { gap: number })[] = [];
  let gap = 0;
  lines.forEach((l, i) => {
    if (keep.size && !keep.has(i)) {
      gap++;
      return;
    }
    if (gap) rows.push({ gap });
    gap = 0;
    rows.push(l);
  });
  if (gap) rows.push({ gap });
  return (
    <div className={cn("overflow-auto rounded-control border border-border bg-surface font-mono text-[12px] leading-[19px]", maxHeight, className)}>
      {rows.map((r, i) =>
        "gap" in r ? (
          <div key={i} className="select-none bg-subtle px-3 text-fg-3">
            {t("brain.common.unchangedLines", { n: r.gap })}
          </div>
        ) : (
          <div
            key={i}
            className={cn(
              "whitespace-pre-wrap break-all px-3",
              r.op === "+" && "bg-success-soft text-success-text",
              r.op === "-" && "bg-danger-soft text-danger-text line-through decoration-danger-text/40",
              r.op === " " && "text-fg-2",
            )}
          >
            <span className="me-2 inline-block w-3 select-none text-fg-3">{r.op}</span>
            {r.text || " "}
          </div>
        ),
      )}
    </div>
  );
}

/** Markdown 源码编辑框（等宽、可拉伸） */
export function MarkdownEditor({ value, onChange, className, ariaLabel, rows = 24 }: { value: string; onChange: (v: string) => void; className?: string; ariaLabel: string; rows?: number }) {
  return (
    <textarea
      aria-label={ariaLabel}
      spellCheck={false}
      value={value}
      rows={rows}
      onChange={(e) => onChange(e.target.value)}
      className={cn(fieldClass, "min-h-[240px] resize-y py-2 font-mono text-[13px] leading-[20px]", className)}
    />
  );
}

export function Loading({ className }: { className?: string }) {
  return <Loader2 aria-hidden="true" className={cn("mx-auto my-8 h-5 w-5 animate-spin text-fg-3", className)} />;
}

export function Empty({ title, hint, icon, action }: { title: ReactNode; hint?: ReactNode; icon?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex flex-col items-center gap-1.5 px-6 py-10 text-center">
      {icon && <div className="mb-1 text-fg-3">{icon}</div>}
      <div className="text-body text-fg-2">{title}</div>
      {hint && <div className="max-w-[420px] text-caption text-fg-3">{hint}</div>}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}

/** 面板卡片：标题行 + 内容 */
export function Panel({ title, icon, actions, children, className, bodyClassName }: { title: ReactNode; icon?: ReactNode; actions?: ReactNode; children: ReactNode; className?: string; bodyClassName?: string }) {
  return (
    <section className={cn("flex min-w-0 flex-col overflow-hidden rounded-panel border border-border bg-surface", className)}>
      <header className="flex h-10 shrink-0 items-center gap-2 border-b border-border px-3.5">
        {icon && <span className="flex shrink-0 text-fg-2">{icon}</span>}
        <h3 className="m-0 min-w-0 flex-1 truncate text-body font-semibold">{title}</h3>
        {actions && <div className="flex shrink-0 items-center gap-1">{actions}</div>}
      </header>
      <div className={cn("min-h-0", bodyClassName)}>{children}</div>
    </section>
  );
}

/** 统计小格 */
export function Stat({ label, value, tone }: { label: ReactNode; value: ReactNode; tone?: Tone }) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5 rounded-control bg-subtle px-3 py-2">
      <span className="truncate text-caption text-fg-3">{label}</span>
      <span className={cn("truncate text-section font-semibold tabular-nums", tone === "danger" && "text-danger-text", tone === "warning" && "text-warning-text", tone === "success" && "text-success-text")}>{value}</span>
    </div>
  );
}
