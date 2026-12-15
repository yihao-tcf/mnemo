// 检索相关页面共用的小组件：续段标签、链路结果、Agent 名
import { useTranslation } from "react-i18next";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { isSessionAppId } from "@/components/sessions/utils";
import type { SearchHit, TraceSummary } from "@/lib/api/retrieval";
import { cn } from "@/lib/utils";

const pill = "inline-flex h-5 shrink-0 items-center gap-1 rounded-full border px-2 text-badge leading-none";

/** 续段 / 没信息量的追问：标题前的小标签，悬停说明标题为什么是另一个问题 */
export function FollowUpTag({ hit }: { hit: Pick<SearchHit, "followUp" | "continued"> }) {
  const { t } = useTranslation();
  if (!hit.continued && !hit.followUp) return null;
  const label = hit.continued ? t("mnemo.retrieval.continued") : hit.followUp;
  const hint = hit.continued ? t("mnemo.retrieval.continuedHint") : t("mnemo.retrieval.followUpHint", { ask: hit.followUp });
  return (
    <span
      title={hint}
      className="me-1.5 inline-flex h-[18px] max-w-[10em] translate-y-[-1px] items-center truncate rounded border border-border bg-subtle px-1.5 align-middle text-badge font-normal leading-none text-fg-3"
    >
      {label}
    </span>
  );
}

export function OutcomeBadge({ outcome }: { outcome: TraceSummary["outcome"] }) {
  const { t } = useTranslation();
  const tone =
    outcome === "resolved"
      ? "bg-success-soft text-success-text border-transparent"
      : outcome === "corrected"
        ? "bg-warning-soft text-warning-text border-transparent"
        : outcome === "no_result" || outcome === "abandoned"
          ? "border-border text-fg-3"
          : "border-border bg-subtle text-fg-2";
  return <span className={cn(pill, tone)}>{t(`mnemo.retrieval.outcome.${outcome}`)}</span>;
}

export function AgentName({ agent, size = 14 }: { agent?: string | null; size?: number }) {
  if (!agent) return null;
  return (
    <span className="inline-flex min-w-0 items-center gap-1.5">
      {isSessionAppId(agent) && <AppGlyph app={agent} size={size} badgeClassName="bg-app" />}
      <span className="truncate">{isSessionAppId(agent) ? APP_DISPLAY_NAME[agent] : agent}</span>
    </span>
  );
}

export const formatDateTime = (ms?: number | null) =>
  ms ? new Date(ms).toLocaleString(undefined, { year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" }) : "";

export const pct = (v?: number | null) => (v === undefined || v === null ? "—" : v.toFixed(2));
