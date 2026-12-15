// 所见即所得的 Markdown 编辑：直接编辑排版后的内容，保存时转回 Markdown。
import Placeholder from "@tiptap/extension-placeholder";
import { EditorContent, useEditor, type Editor } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import { Bold, Heading1, Heading2, Heading3, Italic, List, ListOrdered, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Markdown } from "tiptap-markdown";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";

/**
 * 场景块（通用规则里的 `<!-- mnemo:only coding -->…<!-- mnemo:end -->`）：富文本编辑会把 HTML 注释吃掉，
 * 进编辑器前换成一行看得见的标记（`⟪仅 coding⟫` / `⟪结束⟫`），保存时换回注释；标记行可以挪、可以删。
 */
// 标记前后补空行：紧跟在列表项后面的注释行，换成文字后会被当成上一项的续行
const SCENE_START = /[ \t]*<!--\s*mnemo:only\s+(\w+)\s*-->[ \t]*/g;
const SCENE_END = /[ \t]*<!--\s*mnemo:end\s*-->[ \t]*/g;
export const sceneToRich = (md: string) => md.replace(SCENE_START, "\n\n⟪仅 $1⟫\n\n").replace(SCENE_END, "\n\n⟪结束⟫\n\n").replace(/\n{3,}/g, "\n\n").replace(/^\n+/, "");
/** 转回：标记行换回注释；编辑器（html: false）输出时把 `<` `>` `&` 转成了实体，换回原字符（`R<Xxx>` 这类写法不变形） */
export const sceneFromRich = (md: string) =>
  md
    .replace(/^\\?⟪仅 (\w+)\\?⟫\s*$/gm, "<!-- mnemo:only $1 -->")
    .replace(/^\\?⟪结束\\?⟫\s*$/gm, "<!-- mnemo:end -->")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");

/** 真正的 HTML 标签（`R<Xxx>`、`List<String>` 这种泛型写法不算；行内代码里的也不算） */
const HTML_TAG = /<\/?(a|abbr|b|br|code|del|details|div|em|font|h[1-6]|hr|i|img|kbd|li|mark|ol|p|pre|s|small|span|strong|sub|summary|sup|table|tbody|td|th|thead|tr|u|ul|video)(\s[^>]*)?\/?>/i;

/** 富文本编辑会丢掉的内容：HTML 注释（场景块除外，见上）、HTML 标签、frontmatter、表格、任务列表。有这些时只能改源代码 */
export function richEditable(md: string): boolean {
  if (/^---\n/.test(md)) return false;
  if (/<!--/.test(md) || HTML_TAG.test(md.replace(/`[^`\n]*`/g, ""))) return false;
  if (/^\s*\|.*\|\s*$/m.test(md)) return false;
  if (/^\s*[-*+] \[[ xX]\]/m.test(md)) return false;
  return true;
}

const getMarkdown = (editor: Editor): string => (editor.storage as { markdown: { getMarkdown: () => string } }).markdown.getMarkdown();

/**
 * 编辑器实例。`onChange` 收到转回的 Markdown；`onReady` 收到初始内容转换后的样子（用来判断有没有改过，
 * 转换本身会规整空行、列表符号，不算修改）。`resetKey` 变了就按新内容重建；`enabled=false`（看源代码时）不读写内容。
 */
export function useRichMarkdown({ content, placeholder, onChange, onReady, resetKey, enabled = true }: { content: string; placeholder?: string; onChange: (md: string) => void; onReady?: (md: string) => void; resetKey: unknown; enabled?: boolean }) {
  return useEditor(
    {
      extensions: [
        StarterKit.configure({ heading: { levels: [1, 2, 3] } }),
        Placeholder.configure({ placeholder: placeholder ?? "" }),
        Markdown.configure({ html: false, tightLists: true, bulletListMarker: "-", linkify: false, breaks: false, transformPastedText: true }),
      ],
      content: enabled ? content : "",
      editable: enabled,
      editorProps: { attributes: { class: "mnemo-rich focus:outline-none" } },
      onCreate: ({ editor }) => enabled && onReady?.(getMarkdown(editor)),
      onUpdate: ({ editor }) => enabled && onChange(getMarkdown(editor)),
    },
    [resetKey],
  );
}

export function RichMarkdownContent({ editor, className, ariaLabel }: { editor: Editor | null; className?: string; ariaLabel: string }) {
  return <EditorContent editor={editor} aria-label={ariaLabel} className={cn("min-h-[320px] cursor-text", className)} onClick={() => editor?.commands.focus()} />;
}

type Tool = { key: string; icon: LucideIcon; active: (e: Editor) => boolean; run: (e: Editor) => void };

const TOOLS: (Tool | "sep")[] = [
  { key: "bold", icon: Bold, active: (e) => e.isActive("bold"), run: (e) => e.chain().focus().toggleBold().run() },
  { key: "italic", icon: Italic, active: (e) => e.isActive("italic"), run: (e) => e.chain().focus().toggleItalic().run() },
  "sep",
  { key: "h1", icon: Heading1, active: (e) => e.isActive("heading", { level: 1 }), run: (e) => e.chain().focus().toggleHeading({ level: 1 }).run() },
  { key: "h2", icon: Heading2, active: (e) => e.isActive("heading", { level: 2 }), run: (e) => e.chain().focus().toggleHeading({ level: 2 }).run() },
  { key: "h3", icon: Heading3, active: (e) => e.isActive("heading", { level: 3 }), run: (e) => e.chain().focus().toggleHeading({ level: 3 }).run() },
  "sep",
  { key: "bullet", icon: List, active: (e) => e.isActive("bulletList"), run: (e) => e.chain().focus().toggleBulletList().run() },
  { key: "ordered", icon: ListOrdered, active: (e) => e.isActive("orderedList"), run: (e) => e.chain().focus().toggleOrderedList().run() },
];

/** 常用样式：粗体、斜体、标题、列表 */
export function RichToolbar({ editor, disabled, className }: { editor: Editor | null; disabled?: boolean; className?: string }) {
  const { t } = useTranslation();
  return (
    <div role="toolbar" aria-label={t("brain.rich.toolbar")} className={cn("flex items-center gap-0.5", className)}>
      {TOOLS.map((tool, i) => {
        if (tool === "sep") return <span key={`sep-${i}`} aria-hidden="true" className="mx-1 h-4 w-px bg-border" />;
        const Icon = tool.icon;
        const on = !!editor && tool.active(editor);
        const label = t(`brain.rich.${tool.key}`);
        return (
          <HoverTip key={tool.key} content={label}>
            <button
              type="button"
              aria-label={label}
              aria-pressed={on}
              disabled={disabled || !editor}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => editor && tool.run(editor)}
              className={cn(
                "flex h-7 w-7 items-center justify-center rounded-[7px] text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:pointer-events-none disabled:opacity-40",
                on && "bg-selected text-fg-1",
              )}
            >
              <Icon className="h-4 w-4" strokeWidth={1.8} />
            </button>
          </HoverTip>
        );
      })}
    </div>
  );
}
