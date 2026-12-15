// 工作台的单系列柱状图：细网格线 + 三个 Y 轴刻度，悬停看数值，峰值柱顶标数字。
// 配色只用一种蓝（#2a78d6 / 深色 #3987e5，已按明暗背景校验对比度）。
import { useState } from "react";
import { cn } from "@/lib/utils";

export const BAR = "bg-[#2a78d6] dark:bg-[#3987e5]";

export interface ColumnPoint {
  key: string;
  value: number;
  /** 悬停提示的整句 */
  tooltip: string;
}

/** 刻度上限取「好看」的数：1 / 2 / 4 / 5 × 10ⁿ，中间刻度正好是一半 */
function niceTop(max: number, integer: boolean): number {
  if (!(max > 0)) return integer ? 2 : 1;
  const exp = 10 ** Math.floor(Math.log10(max));
  // 整数指标在个位数量级不用 5（中间刻度会是 2.5）
  const steps = integer && exp === 1 ? [1, 2, 4, 6, 8, 10] : [1, 2, 4, 5, 10];
  const top = steps.map((m) => m * exp).find((v) => v >= max) ?? 10 * exp;
  return integer ? Math.max(2, Math.ceil(top)) : top;
}

export function ColumnChart({
  points,
  axisLabels,
  formatValue,
  formatAxis = formatValue,
  integer = false,
  fixedTop,
  height = 160,
}: {
  points: ColumnPoint[];
  /** X 轴下方的三个标签：起点、中点、终点 */
  axisLabels: [string, string, string];
  formatValue: (value: number) => string;
  /** Y 轴刻度的格式，默认同 formatValue */
  formatAxis?: (value: number) => string;
  /** 数值都是整数（会话数、请求数），刻度不出现小数 */
  integer?: boolean;
  /** 固定上限（如命中率用 1） */
  fixedTop?: number;
  height?: number;
}) {
  const [hover, setHover] = useState<number>();
  const max = Math.max(0, ...points.map((p) => p.value));
  const top = fixedTop ?? niceTop(max, integer);
  const peak = points.reduce<ColumnPoint | undefined>((a, b) => (b.value > (a?.value ?? 0) ? b : a), undefined);

  return (
    <div className="grid grid-cols-[44px_minmax(0,1fr)] gap-2">
      <div className="relative text-end text-badge tabular-nums text-fg-3" style={{ height }}>
        {[top, top / 2, 0].map((v, i) => (
          <span key={i} className="absolute end-0 -translate-y-1/2 whitespace-nowrap" style={{ top: `${(i / 2) * 100}%` }}>
            {formatAxis(v)}
          </span>
        ))}
      </div>
      <div className="min-w-0">
        <div className="relative" style={{ height }}>
          {[0, 0.5, 1].map((p) => (
            <span key={p} className="absolute inset-x-0 h-px bg-border" style={{ top: `${p * 100}%` }} />
          ))}
          <div className="absolute inset-0 flex items-end gap-[2px]" onMouseLeave={() => setHover(undefined)}>
            {points.map((p, i) => (
              <div
                key={p.key}
                className="relative flex h-full min-w-0 flex-1 items-end justify-center"
                onMouseEnter={() => setHover(i)}
                aria-label={p.tooltip}
                role="img"
              >
                <div
                  className={cn("w-full max-w-[24px] rounded-t-[4px]", BAR, hover !== undefined && hover !== i && "opacity-50")}
                  style={{ height: p.value > 0 ? `${Math.max((Math.min(p.value, top) / top) * 100, 2)}%` : 0 }}
                />
                {p === peak && hover === undefined && (
                  <span
                    className="absolute whitespace-nowrap text-badge tabular-nums text-fg-2"
                    style={{ bottom: `calc(${(Math.min(p.value, top) / top) * 100}% + 4px)` }}
                  >
                    {formatValue(p.value)}
                  </span>
                )}
              </div>
            ))}
          </div>
          {hover !== undefined && points[hover] && (
            <div
              className="pointer-events-none absolute -top-2 z-10 -translate-x-1/2 -translate-y-full whitespace-nowrap rounded-control border border-border bg-popover px-2 py-1 text-caption text-fg-1 shadow-v7-sm"
              style={{ left: `${((hover + 0.5) / points.length) * 100}%` }}
            >
              {points[hover].tooltip}
            </div>
          )}
        </div>
        <div className="mt-1.5 flex justify-between text-badge text-fg-3">
          {axisLabels.map((label, i) => (
            <span key={i}>{label}</span>
          ))}
        </div>
      </div>
    </div>
  );
}
