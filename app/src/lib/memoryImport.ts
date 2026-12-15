// 从其他 AI 导入记忆：给对方的导出提示词、来源列表，以及把对方的回答按规则解析成条目（不用大模型）。
// 写入走 memoriesApi.importMemories，后端记 writer = import:来源（界面上显示「导入 · ChatGPT」标识）。
import type { MemoryKind } from "@/lib/api/memories";

/** 来源 id 要和后端 recall::import_source_name 对应 */
export const IMPORT_SOURCES = [
  { id: "chatgpt", name: "ChatGPT" },
  { id: "gemini", name: "Gemini" },
  { id: "claude", name: "Claude" },
  { id: "doubao", name: "豆包" },
  { id: "kimi", name: "Kimi" },
  { id: "deepseek", name: "DeepSeek" },
  { id: "qwen", name: "通义千问" },
  { id: "yuanbao", name: "元宝" },
  { id: "other", name: "其他 AI" },
] as const;
export type ImportSourceId = (typeof IMPORT_SOURCES)[number]["id"];

export const IMPORT_WRITER_PREFIX = "import:";
export const importSourceName = (id: string) => IMPORT_SOURCES.find((s) => s.id === id)?.name ?? id;
/** writer 是 import:来源 时返回来源显示名，否则 null */
export const importedFrom = (writer: string | undefined | null) => (writer?.startsWith(IMPORT_WRITER_PREFIX) ? importSourceName(writer.slice(IMPORT_WRITER_PREFIX.length)) : null);

export const IMPORT_PROMPT_ZH = `导出你保存的所有关于我的记忆，以及你从过往对话中了解到的任何关于我的背景信息。请尽可能逐字保留我的原话，尤其是指示和偏好。

## 类别（按此顺序输出）：

1. **指示**：我明确要求你今后遵循的规则——语气、格式、风格、「一律做 X」、「绝不做 Y」，以及对你行为的纠正。只纳入已保存记忆中的规则，不纳入对话中的规则。

2. **身份**：姓名、年龄、所在地、学历、家庭、人际关系、语言及个人兴趣。

3. **职业**：目前及过去的职位、公司，以及大致的技能领域。

4. **项目**：我实际投入构建或承诺进行的项目。理想情况下，每个项目只有一个条目。请包含项目的用途、目前状态及任何关键决定。以项目名称或简短描述作为条目的开头。

5. **偏好**：普遍适用的意见、喜好及工作风格偏好。

## 格式：

每个类别使用章节标题。在每个类别中，每行列出一个条目，按日期由旧到新排序。每行格式如下：

[YYYY-MM-DD] - 条目内容。

如果日期不明，请改用 [未知]。

## 输出：
- 将完整导出内容放在单一代码块中，方便复制。
- 在代码块之后，说明这是否为完整内容，或是否还有其他内容。`;

export const IMPORT_PROMPT_EN = `Export all of the memories you have stored about me, plus any background you've learned about me from past conversations. Keep my original wording as verbatim as possible, especially for instructions and preferences.

## Categories (output in this order):

1. **Instructions**: Rules I've explicitly asked you to follow going forward — tone, format, style, "always do X", "never do Y", and corrections to your behavior. Only include rules from stored memories, not from conversations.

2. **Identity**: Name, age, location, education, family, relationships, languages, and personal interests.

3. **Career**: Current and past roles, companies, and general skill areas.

4. **Projects**: Projects I've actually built or committed to. Ideally one entry per project. Include what it does, its current status, and any key decisions. Start each entry with the project name or a short description.

5. **Preferences**: Opinions, tastes, and working-style preferences that apply broadly.

## Format:

Use a section heading for each category. Within each category, list one entry per line, sorted by date from oldest to newest. Format each line as:

[YYYY-MM-DD] - Entry content.

If the date is unknown, use [unknown] instead.

## Output:
- Put the complete export in a single code block so it's easy to copy.
- After the code block, say whether this is the complete set or whether there's more.`;

export type ImportCategory = "instructions" | "identity" | "career" | "projects" | "preferences" | "other";
export const IMPORT_CATEGORIES: ImportCategory[] = ["instructions", "identity", "career", "projects", "preferences", "other"];

/** 类别 → 记忆类型：指示是对 AI 行为的纠正（feedback），项目是项目决定，其余是用户画像 / 偏好 */
export const CATEGORY_KIND: Record<ImportCategory, MemoryKind> = {
  instructions: "feedback",
  identity: "user",
  career: "user",
  projects: "project",
  preferences: "user",
  other: "user",
};

const CATEGORY_WORDS: [ImportCategory, RegExp][] = [
  ["instructions", /指示|指令|规则|規則|instructions?|rules?/i],
  ["identity", /身份|身分|个人信息|個人資訊|identity|personal/i],
  ["career", /职业|職業|职涯|職涯|工作经历|career|work/i],
  ["projects", /项目|項目|专案|專案|projects?/i],
  ["preferences", /偏好|喜好|preferences?/i],
];

export interface ParsedEntry {
  key: string;
  category: ImportCategory;
  /** YYYY-MM-DD；日期不明时为 null */
  date: string | null;
  content: string;
  title: string;
}

const DATED = /^\s*(?:[-*•·]\s*)?\[\s*(\d{4}[-/.]\d{1,2}[-/.]\d{1,2}|未知|未知日期|不明|unknown|n\/a)\s*\]\s*(?:[-–—:：]\s*)?(.*)$/i;
const BULLET = /^\s*(?:[-*•·]|\d{1,3}[.、)])\s+(.*)$/;
const HEADING_MARK = /^\s*(?:#{1,6}\s+|\*\*|__|\d{1,2}[.、)]\s*\*\*)/;

function categoryOf(line: string): ImportCategory | null {
  const raw = line.trim();
  if (!raw || DATED.test(raw) || /^[-*•·]\s/.test(raw)) return null;
  const numbered = /^\d{1,2}[.、)]/.test(raw);
  const isHashHeading = /^\s*#{1,6}\s+/.test(raw);
  const text = raw.replace(/^#{1,6}\s+/, "").replace(/^\d{1,2}[.、)]\s*/, "").replace(/[*_`]/g, "").trim();
  // 标题行：带 # / 粗体，或很短且以冒号结尾，或（不带序号时）只有类别名
  const looksHeading = HEADING_MARK.test(raw) || (text.length <= 24 && /[:：]$/.test(text)) || (!numbered && text.length <= 8);
  if (!looksHeading) return null;
  // 非 # 标题若冒号后面紧跟正文（如 `**Project Mnemo**: 本地记忆库…`），那是记忆条目而不是章节标题
  if (!isHashHeading) {
    const colon = text.search(/[:：]/);
    if (colon >= 0) {
      const tail = text.slice(colon + 1).trim();
      if (tail && !/^[（(][^）)]*[）)]$/.test(tail)) return null;
    }
  }
  const head = text.split(/[:：（(]/)[0];
  if (head.length > 24) return null;
  for (const [cat, re] of CATEGORY_WORDS) if (re.test(head)) return cat;
  return null;
}

function normDate(s: string): string | null {
  const m = s.match(/^(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})$/);
  if (!m) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  if (mo < 1 || mo > 12 || d < 1 || d > 31) return null;
  const dt = new Date(y, mo - 1, d);
  if (dt.getFullYear() !== y || dt.getMonth() !== mo - 1 || dt.getDate() !== d) return null;
  const now = new Date();
  const todayEnd = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59, 59, 999);
  if (dt.getTime() > todayEnd.getTime()) return null;
  return `${y}-${String(mo).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
}

const trimEnd = (s: string) => s.replace(/[。.；;，,\s]+$/, "");
const cut = (s: string, n: number) => (Array.from(s).length > n ? `${Array.from(s).slice(0, n).join("")}…` : s);

/** 标题：项目条目取开头的项目名（「名称：说明」），其余取内容前 40 字 */
function titleOf(category: ImportCategory, content: string): string {
  const m = content.match(/^(.{1,40}?)\s*(?:[:：]|——|—| - | – )\s*\S/);
  if (m && (category === "projects" || category === "career") && !/^https?$/i.test(m[1].trim())) {
    const t = trimEnd(m[1].replace(/[*_`]/g, ""));
    if (t) return t;
  }
  const clean = cut(trimEnd(content.replace(/[*_`]/g, "")), 40);
  return clean || cut(content.trim(), 40);
}

/** 只要外层代码块里的内容（提示词要求导出放在单一代码块里；块外是对方的说明文字）。
 *  支持 3 个以上反引号的外层围栏；若原文并非包在代码块里（只是个别条目里夹了小段代码），保留全文以免丢条目。 */
function codeBlockBody(text: string): string {
  const lines = text.split(/\r?\n/);
  const blocks: string[] = [];
  const outside: string[] = [];
  let fenceLen = 0;
  let buf: string[] = [];
  for (const line of lines) {
    if (fenceLen === 0) {
      const open = line.match(/^\s*(`{3,})[^`]*$/);
      if (open) {
        fenceLen = open[1].length;
        buf = [];
      } else {
        outside.push(line);
      }
    } else {
      const close = line.match(/^\s*(`{3,})\s*$/);
      if (close && close[1].length >= fenceLen) {
        blocks.push(buf.join("\n"));
        fenceLen = 0;
        buf = [];
      } else {
        buf.push(line);
      }
    }
  }
  if (fenceLen > 0 && buf.length) blocks.push(buf.join("\n"));
  if (!blocks.length) return text;
  // 如果代码块外面本身包含带日期的条目，说明粘贴的不是「外层代码块」，不能丢弃块外内容
  if (outside.some((l) => DATED.test(l))) return text;
  return blocks.join("\n");
}

export function parseImport(text: string): ParsedEntry[] {
  const out: ParsedEntry[] = [];
  let category: ImportCategory = "other";
  let last: ParsedEntry | null = null;
  const push = (date: string | null, content: string) => {
    const c = content.trim();
    if (!c) return;
    last = { key: `${out.length}`, category, date, content: c, title: "" };
    out.push(last);
  };
  for (const line of codeBlockBody(text).split(/\r?\n/)) {
    if (!line.trim()) {
      last = null;
      continue;
    }
    const cat = categoryOf(line);
    if (cat) {
      category = cat;
      last = null;
      continue;
    }
    const dated = line.match(DATED);
    if (dated) {
      push(normDate(dated[1]), dated[2]);
      continue;
    }
    // 不认识的标题（比如对方把提示词里的「格式」「输出」也写了出来）：之后的行不再算进上一个类别
    if (/^\s*#{1,6}\s/.test(line) || /^\s*[-=]{3,}\s*$/.test(line)) {
      if (/^\s*#/.test(line)) category = "other";
      last = null;
      continue;
    }
    const bullet = line.match(BULLET);
    if (bullet) {
      push(null, bullet[1]);
      continue;
    }
    // 紧跟在条目后的续行（自动换行、缩进）：并进上一条；类别下没有前导符的单独一行也算一条
    if (last) {
      (last as ParsedEntry).content += `\n${line.trim()}`;
    } else if (category !== "other") {
      push(null, line);
    }
  }
  return out.map((e) => ({ ...e, title: titleOf(e.category, e.content.split("\n")[0]) }));
}
