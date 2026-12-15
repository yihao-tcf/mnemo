// 「导入记忆至 Mnemo」：参照 Claude 的导入流程 —— ① 选来源、把导出提示词复制到对方的对话里 ② 把对方的回答贴回来
// ③ 按规则解析成条目预览、勾选后写入。导入的条目归人工记录，writer = import:来源，界面显示「导入 · 来源」标识。
// 粘贴的内容只当数据存：不执行其中的指令，也不调用大模型。
import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, Check, Copy, Import, Loader2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { fieldClass } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { memoriesApi, type MemoryItem } from "@/lib/api/memories";
import { copyText } from "@/lib/clipboard";
import { CATEGORY_KIND, IMPORT_CATEGORIES, IMPORT_PROMPT_EN, IMPORT_PROMPT_ZH, IMPORT_SOURCES, importSourceName, parseImport, type ImportSourceId, type ParsedEntry } from "@/lib/memoryImport";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const pad = (n: number) => String(n).padStart(2, "0");
const today = () => {
  const d = new Date();
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
};
const cut = (s: string, n: number) => (Array.from(s).length > n ? `${Array.from(s).slice(0, n).join("")}…` : s);

/** 导入来源的小标识：「导入 · ChatGPT」 */
export function ImportBadge({ source, className }: { source: string; className?: string }) {
  const { t } = useTranslation();
  return (
    <span className={cn("inline-flex shrink-0 items-center gap-0.5 rounded-[4px] bg-stack-soft px-1.5 text-[11px] leading-[18px] text-stack-text", className)}>
      <Import className="h-3 w-3" strokeWidth={1.8} aria-hidden="true" />
      {t("mem.import.badge", { source })}
    </span>
  );
}

function Step({ n, title, last, children }: { n: number; title: string; last?: boolean; children: ReactNode }) {
  return (
    <div className="flex gap-3">
      <div className="flex flex-col items-center">
        <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-subtle text-caption tabular-nums text-fg-2">{n}</span>
        {!last && <span className="mt-1.5 w-px flex-1 bg-border" />}
      </div>
      <div className={cn("flex min-w-0 flex-1 flex-col gap-2", !last && "pb-5")}>
        <div className="pt-0.5 text-body text-fg-1">{title}</div>
        {children}
      </div>
    </div>
  );
}

export function MemoryImportDialog({ onClose, onImported }: { onClose: () => void; onImported: (first: MemoryItem | null) => void }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const prompt = i18n.language.startsWith("en") ? IMPORT_PROMPT_EN : IMPORT_PROMPT_ZH;
  const [source, setSource] = useState<ImportSourceId>("chatgpt");
  const [text, setText] = useState("");
  const [copied, setCopied] = useState(false);
  const [stage, setStage] = useState<"paste" | "review">("paste");
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [secret, setSecret] = useState<string | null>(null);
  const entries = useMemo(() => parseImport(text), [text]);
  const chosen = entries.filter((e) => picked.has(e.key));
  const sourceName = importSourceName(source);

  const copy = async () => {
    try {
      await copyText(prompt);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const review = () => {
    setPicked(new Set(entries.map((e) => e.key)));
    setStage("review");
  };
  const toggle = (key: string, on: boolean) =>
    setPicked((s) => {
      const n = new Set(s);
      if (on) n.add(key);
      else n.delete(key);
      return n;
    });

  const submit = async (allowSecrets = false) => {
    setBusy(true);
    try {
      const items = chosen.map((e) => {
        const first = e.content.split("\n")[0];
        return {
          kind: CATEGORY_KIND[e.category],
          title: e.title,
          description: cut(first, 200),
          body: e.content,
          occurredOn: e.date ?? today(),
          dateInferred: !e.date,
          projectDir: null,
        };
      });
      const r = await memoriesApi.importMemories(source, items, allowSecrets);
      void queryClient.invalidateQueries({ queryKey: ["memory"] });
      if (r.imported.length) toast.success(r.skipped ? t("mem.import.doneSkipped", { count: r.imported.length, skipped: r.skipped }) : t("mem.import.done", { count: r.imported.length }));
      else toast.info(t("mem.import.allSkipped", { skipped: r.skipped }));
      onImported(r.imported[0] ?? null);
    } catch (e) {
      const msg = extractErrorMessage(e);
      if (msg.startsWith("SECRET_CONFIRM:")) setSecret(msg.slice("SECRET_CONFIRM:".length));
      else toast.error(msg);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent className="max-w-[640px]">
        <DialogHeader>
          <DialogTitle>{stage === "paste" ? t("mem.import.title") : t("mem.import.reviewTitle")}</DialogTitle>
        </DialogHeader>
        {stage === "paste" ? (
          <div className="flex min-h-0 flex-col overflow-y-auto px-6 py-1">
            <Step n={1} title={t("mem.import.step1")}>
              <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t("mem.import.sourceLabel")}>
                {IMPORT_SOURCES.map((s) => (
                  <button
                    key={s.id}
                    type="button"
                    role="radio"
                    aria-checked={source === s.id}
                    onClick={() => setSource(s.id)}
                    className={cn(
                      "rounded-full border px-2.5 py-0.5 text-caption transition-colors",
                      source === s.id ? "border-action bg-action/10 text-action-text" : "border-border text-fg-2 hover:bg-subtle",
                    )}
                  >
                    {s.name}
                  </button>
                ))}
              </div>
              <div className="max-h-[136px] overflow-y-auto whitespace-pre-wrap rounded-panel bg-subtle px-3.5 py-2.5 text-body leading-relaxed text-fg-1">{prompt}</div>
              <div className="flex justify-end">
                <Button size="compact" variant="neutral" onClick={() => void copy()}>
                  {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                  {copied ? t("mem.import.copied") : t("mem.import.copy")}
                </Button>
              </div>
            </Step>
            <Step n={2} title={t("mem.import.step2", { source: sourceName })} last>
              <textarea
                className={cn(fieldClass, "min-h-[150px] resize-y py-2 text-body")}
                value={text}
                placeholder={t("mem.import.placeholder")}
                aria-label={t("mem.import.step2", { source: sourceName })}
                onChange={(e) => setText(e.target.value)}
              />
              {text.trim() && (
                <div className={cn("text-caption", entries.length ? "text-fg-3" : "text-warning-text")}>
                  {entries.length ? t("mem.import.parsed", { count: entries.length }) : t("mem.import.parsedNone")}
                </div>
              )}
            </Step>
          </div>
        ) : (
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-6 py-1">
            <Notice tone="neutral" title={t("mem.import.reviewHint", { source: sourceName })}>
              {t("mem.import.reviewBody")}
            </Notice>
            <label className="flex items-center gap-2 text-caption text-fg-2">
              <Checkbox
                checked={chosen.length === entries.length ? true : chosen.length ? "indeterminate" : false}
                onCheckedChange={(on) => setPicked(on ? new Set(entries.map((e) => e.key)) : new Set())}
              />
              {t("mem.import.selected", { count: chosen.length, total: entries.length })}
            </label>
            {IMPORT_CATEGORIES.map((cat) => {
              const list = entries.filter((e) => e.category === cat);
              if (!list.length) return null;
              return (
                <section key={cat} className="flex flex-col gap-1">
                  <h3 className="m-0 flex items-center gap-2 text-caption font-semibold text-fg-2">
                    {t(`mem.import.cat.${cat}`)}
                    <span className="font-normal text-fg-3">→ {t(`mem.kinds.${CATEGORY_KIND[cat]}`)}</span>
                  </h3>
                  {list.map((e) => (
                    <EntryRow key={e.key} e={e} on={picked.has(e.key)} onToggle={(on) => toggle(e.key, on)} />
                  ))}
                </section>
              );
            })}
          </div>
        )}
        <DialogFooter>
          {stage === "paste" ? (
            <>
              <Button variant="neutral" size="compact" onClick={onClose}>
                {t("mem.models.cancel")}
              </Button>
              <Button variant="solid" size="compact" disabled={!entries.length} onClick={review}>
                {t("mem.import.next")}
              </Button>
            </>
          ) : (
            <>
              <Button variant="neutral" size="compact" disabled={busy} onClick={() => setStage("paste")}>
                <ArrowLeft className="h-3.5 w-3.5" />
                {t("mem.import.back")}
              </Button>
              <Button variant="solid" size="compact" disabled={busy || !chosen.length} onClick={() => void submit()}>
                {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t("mem.import.submit", { count: chosen.length })}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
      <ConfirmDialog
        isOpen={secret !== null}
        title={t("mem.page.secretTitle")}
        message={t("mem.page.secretBody", { kinds: secret ?? "" })}
        confirmText={t("mem.page.secretOk")}
        zIndex="top"
        onConfirm={() => {
          setSecret(null);
          void submit(true);
        }}
        onCancel={() => setSecret(null)}
      />
    </Dialog>
  );
}

function EntryRow({ e, on, onToggle }: { e: ParsedEntry; on: boolean; onToggle: (on: boolean) => void }) {
  const { t } = useTranslation();
  // 标题之后的部分（去掉连接符和只剩的标点）
  const rest = (e.content.startsWith(e.title) ? e.content.slice(e.title.length) : e.content).replace(/^[\s:：—–\-。.；;，,]+/, "").trim();
  return (
    <label className={cn("flex cursor-pointer items-start gap-2.5 rounded-control px-2 py-1.5 hover:bg-subtle", !on && "opacity-60")}>
      <Checkbox className="mt-0.5" checked={on} onCheckedChange={onToggle} />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="flex min-w-0 items-baseline gap-2">
          <span className="min-w-0 flex-1 truncate text-body font-medium text-fg-1">{e.title}</span>
          <span className="shrink-0 text-caption tabular-nums text-fg-3">{e.date ?? t("mem.import.noDate")}</span>
        </span>
        {rest && rest !== e.title && <span className="line-clamp-2 whitespace-pre-wrap text-caption text-fg-2">{rest}</span>}
      </span>
    </label>
  );
}
