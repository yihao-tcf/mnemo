// 界面文案：通用、会话、设置的语言包在 zh.json / en.json，其余在 mnemo.ts 等。支持简体中文和英文；默认跟随系统。
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { brainEn, brainZh } from "./brain";
import { engEn, engZh } from "./engine";
import en from "./en.json";
import { memEn, memZh } from "./memories";
import { mnemoEn, mnemoZh } from "./mnemo";
import { proEn, proZh } from "./proactive";
import { workEn, workZh } from "./work";
import zh from "./zh.json";

export type UiLanguage = "zh" | "en";
export type ThemePref = "system" | "light" | "dark";

const LANG_KEY = "mnemo.language";
const THEME_KEY = "mnemo.theme";

/** 系统语言：中文用简体中文，其他用英文 */
const systemLanguage = (): UiLanguage =>
  (navigator.language || "").toLowerCase().startsWith("zh") ? "zh" : "en";

/** 设置里的语言（空 = 跟随系统）→ 实际使用的语言 */
export const resolveLanguage = (pref?: string | null): UiLanguage =>
  pref === "zh" || pref === "en" ? pref : systemLanguage();

i18n.use(initReactI18next).init({
  resources: {
    zh: { translation: { ...zh, mnemo: mnemoZh, mem: memZh, brain: brainZh, work: workZh, eng: engZh, pro: proZh } },
    en: { translation: { ...en, mnemo: mnemoEn, mem: memEn, brain: brainEn, work: workEn, eng: engEn, pro: proEn } },
  },
  lng: resolveLanguage(localStorage.getItem(LANG_KEY)),
  fallbackLng: "zh",
  interpolation: { escapeValue: false },
  returnNull: false,
});

/** 切换语言；同时记在本机，下次启动首屏就用对的语言 */
export function applyLanguage(pref?: string | null) {
  if (pref) localStorage.setItem(LANG_KEY, pref);
  else localStorage.removeItem(LANG_KEY);
  const next = resolveLanguage(pref);
  if (i18n.language !== next) void i18n.changeLanguage(next);
  document.documentElement.lang = next === "zh" ? "zh-CN" : "en";
}

// ── 明暗主题（用 html.dark 切换 token）──
const media = window.matchMedia("(prefers-color-scheme: dark)");
let themePref: ThemePref = (localStorage.getItem(THEME_KEY) as ThemePref) || "system";
const paint = () =>
  document.documentElement.classList.toggle("dark", themePref === "dark" || (themePref === "system" && media.matches));
media.addEventListener("change", paint);
paint();

export function applyTheme(pref?: string | null) {
  themePref = pref === "light" || pref === "dark" ? pref : "system";
  localStorage.setItem(THEME_KEY, themePref);
  paint();
}

export default i18n;
