/**
 * 日期、数字格式化用的语言与 locale 对照表，由 components/usage/format.ts 的
 * getLocaleFromLanguage 取用。界面语言只有 zh / en，在 i18n/index.ts。
 */
export const LANGUAGES = [
  { id: "zh", locale: "zh-CN" },
  { id: "zh-TW", locale: "zh-TW" },
  { id: "en", locale: "en-US" },
  { id: "de", locale: "de-DE" },
  { id: "ja", locale: "ja-JP" },
  { id: "ko", locale: "ko-KR" },
  { id: "ru", locale: "ru-RU" },
  { id: "tr", locale: "tr-TR" },
] as const;

export type Language = (typeof LANGUAGES)[number]["id"];

export const DEFAULT_LANGUAGE: Language = "zh";

/** 小写、下划线换成连字符后的语言标签。 */
export const normalizeLanguageTag = (tag: string): string =>
  tag.toLowerCase().replace(/_/g, "-");

/** 繁体中文的区域标签（zh-TW / zh-HK / zh-MO / zh-Hant 及其子标签），参数须已小写。 */
export function isTraditionalChineseTag(tag: string): boolean {
  return ["zh-tw", "zh-hk", "zh-mo", "zh-hant"].some(
    (prefix) => tag === prefix || tag.startsWith(`${prefix}-`),
  );
}

/**
 * 语言码或系统区域对应的格式化语言：繁中区域用 zh-TW，其余中文用 zh，表里有的
 * 语言按主标签认，表里没有的（法、西等）用英文：英文大多数人能读，
 * 简中几乎不能。区域为空时用默认的 zh。
 */
export function languageFromLocale(locale: string): Language {
  const tag = locale.toLowerCase();
  if (!tag) return DEFAULT_LANGUAGE;
  if (isTraditionalChineseTag(tag)) return "zh-TW";
  const primary = tag.split("-")[0];
  const match = LANGUAGES.find((language) => language.id === primary);
  return match ? match.id : "en";
}
