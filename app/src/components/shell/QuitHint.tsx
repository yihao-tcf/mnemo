// ⌘Q 退出确认：第一次按 ⌘Q 时在窗口正中弹醒目的浮层（后端 shell.rs 判定并退出）。
// 按住不放：圆环在 holdMs 内转满，满了就退出；中途松开：圆环清空，提示改成「再按一次」，windowMs 内再按一次也退出。
// 浮层不拦鼠标，停留 windowMs，底部进度条显示剩余时间。
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";

type Hint = { nonce: number; holdMs: number; windowMs: number; released: boolean };

const RADIUS = 44;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

function useTauriEvent<T>(name: string, handler: (payload: T) => void) {
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    listen<T>(name, (event) => handler(event.payload))
      .then((unlisten) => {
        if (disposed) unlisten();
        else off = unlisten;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      off?.();
    };
    // handler 只用 setState，不需要随渲染重新订阅
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name]);
}

export function QuitHint() {
  const { t } = useTranslation();
  const [hint, setHint] = useState<Hint | null>(null);

  useTauriEvent<{ holdMs?: number; windowMs?: number }>("quit-confirm", (p) => {
    setHint({
      nonce: Date.now(),
      holdMs: Math.max(300, Number(p?.holdMs) || 1000),
      windowMs: Math.max(500, Number(p?.windowMs) || 2000),
      released: false,
    });
  });
  useTauriEvent<null>("quit-hold-release", () => setHint((h) => (h ? { ...h, released: true } : h)));

  useEffect(() => {
    if (!hint) return;
    const timer = window.setTimeout(() => setHint(null), hint.windowMs);
    return () => window.clearTimeout(timer);
    // 只按每次按下（nonce）计时，松开不重新计时
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hint?.nonce]);

  if (!hint) return null;
  const seconds = Math.round(hint.windowMs / 1000);
  return createPortal(
    <div className="pointer-events-none fixed inset-0 z-[10000] flex items-center justify-center" role="alert" aria-live="assertive">
      <div key={hint.nonce} className="mnemo-quit-hint relative flex min-w-[340px] flex-col items-center gap-3 overflow-hidden rounded-2xl bg-black/80 px-10 pb-7 pt-7 text-white shadow-2xl backdrop-blur-md">
        <div className="relative h-[104px] w-[104px]">
          <svg className="absolute inset-0 -rotate-90" viewBox="0 0 104 104" aria-hidden="true">
            <circle cx="52" cy="52" r={RADIUS} fill="none" stroke="rgba(255,255,255,0.18)" strokeWidth="6" />
            <circle
              cx="52"
              cy="52"
              r={RADIUS}
              fill="none"
              stroke="white"
              strokeWidth="6"
              strokeLinecap="round"
              strokeDasharray={CIRCUMFERENCE}
              className={hint.released ? "mnemo-quit-ring-released" : "mnemo-quit-ring"}
              style={{ ["--ring" as string]: `${CIRCUMFERENCE}`, animationDuration: `${hint.holdMs}ms` }}
            />
          </svg>
          <div className="absolute inset-0 flex items-center justify-center gap-1">
            <kbd className="rounded-md border border-white/30 bg-white/15 px-2 py-1 font-sans text-[20px] font-semibold leading-none">⌘</kbd>
            <kbd className="rounded-md border border-white/30 bg-white/15 px-2 py-1 font-sans text-[20px] font-semibold leading-none">Q</kbd>
          </div>
        </div>
        <div className="text-[18px] font-semibold">{t(hint.released ? "settings.quitAgainTitle" : "settings.quitHoldTitle")}</div>
        <div className="text-[13px] text-white/70">{t(hint.released ? "settings.quitAgainSub" : "settings.quitHoldSub", { seconds })}</div>
        <div className="absolute inset-x-0 bottom-0 h-1 bg-white/10">
          <div className="mnemo-quit-hint-bar h-full bg-white/70" style={{ animationDuration: `${hint.windowMs}ms` }} />
        </div>
      </div>
    </div>,
    document.body,
  );
}
