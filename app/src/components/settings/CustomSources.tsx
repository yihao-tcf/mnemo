// 设置 → 应用配置 → 自定义会话来源（08 第十节第 1 项）。
// 会话是明文、但还没内置解析的应用：写一份说明（路径、格式、字段）就能读。说明存在数据目录 sources/<id>.json，
// 解析在后端（session_manager/providers/custom.rs）；这里列出来源、编辑、预览解析结果。钩子回写那一份是内置的，只读。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, Pencil, Plus, Trash2 } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Pill } from "@/components/brain/common";
import { SettingsBlock, SettingsCard, SettingsRow } from "@/components/settings/SettingsLayout";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input, fieldClass } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { memoriesApi, type CustomSourcePreview, type CustomSourceSpec } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

const KEY = ["memory", "customSources"] as const;
const k = "eng.src";
const FIELDS = ["role", "content", "time", "session", "cwd"] as const;
const FORMATS = ["jsonl", "json", "md"] as const;
const BLANK: CustomSourceSpec = {
  id: "",
  name: "",
  enabled: true,
  paths: [],
  format: "jsonl",
  messages: "",
  fields: { role: [], content: [], time: [], session: [], cwd: [] },
  roles: {},
};

/** 表单里都是字符串：路径一行一个，候选字段和角色值用逗号分开，匹配规则是 JSON 文本 */
interface Form {
  id: string;
  name: string;
  enabled: boolean;
  paths: string;
  format: string;
  messages: string;
  fields: Record<(typeof FIELDS)[number], string>;
  rolesUser: string;
  rolesAssistant: string;
  match: string;
  /** 编辑时保留 user / assistant 以外的角色映射（system / tool） */
  otherRoles: Record<string, string[]>;
}

const toForm = (s: CustomSourceSpec): Form => {
  const { user = [], assistant = [], ...otherRoles } = s.roles ?? {};
  return {
    id: s.id,
    name: s.name,
    enabled: s.enabled,
    paths: s.paths.join("\n"),
    format: s.format,
    messages: s.messages ?? "",
    fields: Object.fromEntries(FIELDS.map((f) => [f, (s.fields?.[f] ?? []).join(", ")])) as Form["fields"],
    rolesUser: user.join(", "),
    rolesAssistant: assistant.join(", "),
    match: s.match == null ? "" : JSON.stringify(s.match, null, 2),
    otherRoles,
  };
};

const list = (v: string, sep: RegExp) =>
  v
    .split(sep)
    .map((x) => x.trim())
    .filter(Boolean);

/** 表单转回说明；匹配规则不是合法 JSON 时抛错 */
const toSpec = (f: Form): CustomSourceSpec => {
  const roles: Record<string, string[]> = { ...f.otherRoles };
  const user = list(f.rolesUser, /[,，]/);
  const assistant = list(f.rolesAssistant, /[,，]/);
  if (user.length) roles.user = user;
  if (assistant.length) roles.assistant = assistant;
  let match: unknown = null;
  if (f.match.trim()) match = JSON.parse(f.match);
  return {
    id: f.id.trim(),
    name: f.name.trim() || f.id.trim(),
    enabled: f.enabled,
    paths: list(f.paths, /\n/),
    format: f.format,
    messages: f.format === "json" ? f.messages.trim() : "",
    fields: Object.fromEntries(FIELDS.map((x) => [x, list(f.fields[x], /[,，]/)])) as CustomSourceSpec["fields"],
    roles,
    match,
  };
};

export function CustomSourcesSettings() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const q = useQuery({ queryKey: KEY, queryFn: memoriesApi.customSources });
  const [editing, setEditing] = useState<{ spec: CustomSourceSpec; isNew: boolean } | null>(null);
  const [removing, setRemoving] = useState<CustomSourceSpec | null>(null);
  const [busy, setBusy] = useState(false);

  const afterChange = () => {
    void queryClient.invalidateQueries({ queryKey: KEY });
    void queryClient.invalidateQueries({ queryKey: ["sessions"] });
  };
  const setEnabled = async (s: CustomSourceSpec, enabled: boolean) => {
    try {
      await memoriesApi.saveCustomSource({ ...s, enabled });
      afterChange();
      toast.success(t(`${k}.saved`));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    }
  };
  const remove = async () => {
    if (!removing) return;
    setBusy(true);
    try {
      await memoriesApi.deleteCustomSource(removing.id);
      afterChange();
      toast.success(t(`${k}.deleted`));
      setRemoving(null);
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const data = q.data;
  const builtin = data?.sources.filter((s) => s.builtin) ?? [];
  const own = data?.sources.filter((s) => !s.builtin) ?? [];

  return (
    <SettingsBlock
      title={t(`${k}.title`)}
      help={{ title: t(`${k}.title`), body: t(`${k}.help`) }}
      actions={
        <Button variant="neutral" size="compact" disabled={!data} onClick={() => setEditing({ spec: BLANK, isNew: true })}>
          <Plus className="h-3.5 w-3.5" />
          {t(`${k}.add`)}
        </Button>
      }
    >
      {q.isLoading ? (
        <Loader2 className="mx-auto my-6 h-5 w-5 animate-spin text-fg-3" />
      ) : !data ? (
        <p className="text-body text-danger-text">{extractErrorMessage(q.error)}</p>
      ) : (
        <SettingsCard>
          {builtin.map((s) => (
            <SettingsRow
              key={s.id}
              label={
                <span className="flex items-center gap-2">
                  {t(`${k}.captured`)}
                  <Pill>{t(`${k}.builtin`)}</Pill>
                </span>
              }
              help={{ title: t(`${k}.captured`), body: t(`${k}.capturedHelp`) }}
              description={<span className="font-mono">{data.capturedDir}</span>}
            />
          ))}
          {own.length === 0 ? (
            <SettingsRow label={<span className="font-normal text-fg-3">{t(`${k}.empty`)}</span>} />
          ) : (
            own.map((s) => (
              <SettingsRow
                key={s.id}
                label={
                  <span className="flex min-w-0 items-center gap-2">
                    <span className="truncate">{s.name || s.id}</span>
                    <Pill className="font-mono">{s.id}</Pill>
                    <Pill>{s.format}</Pill>
                    {!s.enabled && <Pill tone="warning">{t(`${k}.disabled`)}</Pill>}
                  </span>
                }
                description={<span className="font-mono">{s.paths.join("  ·  ")}</span>}
                control={
                  <>
                    <HoverTip content={t(`${k}.edit`)}>
                      <Button variant="ghost" size="icon-compact" aria-label={`${t(`${k}.edit`)} ${s.name}`} onClick={() => setEditing({ spec: s, isNew: false })}>
                        <Pencil className="h-3.5 w-3.5" />
                      </Button>
                    </HoverTip>
                    <HoverTip content={t(`${k}.delete`)}>
                      <Button variant="ghost" size="icon-compact" aria-label={`${t(`${k}.delete`)} ${s.name}`} onClick={() => setRemoving(s)}>
                        <Trash2 className="h-3.5 w-3.5" />
                      </Button>
                    </HoverTip>
                    <Switch checked={s.enabled} onCheckedChange={(v) => void setEnabled(s, v)} aria-label={`${s.name} · ${t(`${k}.f.enabled`)}`} />
                  </>
                }
              />
            ))
          )}
          <SettingsRow label={t(`${k}.dir`)} description={<span className="font-mono">{data.dir}</span>} />
        </SettingsCard>
      )}
      {editing && data && (
        <SourceDialog
          initial={editing.spec}
          isNew={editing.isNew}
          presets={data.presets}
          takenIds={data.sources.map((s) => s.id)}
          onClose={() => setEditing(null)}
          onSaved={() => {
            afterChange();
            setEditing(null);
          }}
        />
      )}
      <ConfirmDialog
        isOpen={!!removing}
        title={t(`${k}.delete`)}
        message={t(`${k}.deleteConfirm`, { name: removing?.name || removing?.id || "" })}
        confirmText={t(`${k}.delete`)}
        variant="destructive"
        pending={busy}
        onConfirm={() => void remove()}
        onCancel={() => setRemoving(null)}
      />
    </SettingsBlock>
  );
}

function Field({ label, help, children, className }: { label: string; help?: string; children: ReactNode; className?: string }) {
  return (
    <div className={cn("space-y-1", className)}>
      <div className="flex items-center gap-1 text-caption font-medium text-fg-2">
        {label}
        {help && <HelpTip title={label}>{help}</HelpTip>}
      </div>
      {children}
    </div>
  );
}

function SourceDialog({
  initial,
  isNew,
  presets,
  takenIds,
  onClose,
  onSaved,
}: {
  initial: CustomSourceSpec;
  isNew: boolean;
  presets: CustomSourceSpec[];
  takenIds: string[];
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const [form, setForm] = useState<Form>(() => toForm(initial));
  const [preset, setPreset] = useState("blank");
  const [preview, setPreview] = useState<CustomSourcePreview | null>(null);
  const [busy, setBusy] = useState<"preview" | "save" | null>(null);
  const set = (patch: Partial<Form>) => setForm((f) => ({ ...f, ...patch }));
  const idTaken = isNew && takenIds.includes(form.id.trim());

  const pickPreset = (id: string) => {
    setPreset(id);
    setPreview(null);
    const p = presets.find((x) => x.id === id);
    // 预设默认停用（路径要改成自己的）；新建时改成启用，ID 留给用户
    setForm(toForm(p ? { ...p, id: "", enabled: true } : BLANK));
  };

  const spec = (): CustomSourceSpec | null => {
    try {
      return toSpec(form);
    } catch {
      toast.error(t(`${k}.invalidJson`));
      return null;
    }
  };
  const runPreview = async () => {
    const s = spec();
    if (!s) return;
    setBusy("preview");
    try {
      setPreview(await memoriesApi.customSourcePreview(s));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const save = async () => {
    const s = spec();
    if (!s) return;
    if (idTaken) {
      toast.error(t(`${k}.idTaken`));
      return;
    }
    setBusy("save");
    try {
      await memoriesApi.saveCustomSource(s);
      toast.success(t(`${k}.saved`));
      onSaved();
    } catch (e) {
      toast.error(extractErrorMessage(e));
      setBusy(null);
    }
  };

  const area = cn(fieldClass, "py-1.5 font-mono text-[12px]");
  const md = form.format === "md";
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent className="max-h-[88vh] max-w-[640px]">
        <DialogHeader>
          <DialogTitle>{isNew ? t(`${k}.newTitle`) : t(`${k}.editTitle`)}</DialogTitle>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-6 py-1">
          {isNew && (
            <Field label={t(`${k}.fromPreset`)}>
              <Select value={preset} onValueChange={pickPreset}>
                <SelectTrigger aria-label={t(`${k}.fromPreset`)}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="blank">{t(`${k}.blank`)}</SelectItem>
                  {presets.map((p) => (
                    <SelectItem key={p.id} value={p.id}>
                      {p.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
          )}
          <div className="grid grid-cols-2 gap-3">
            <Field label={t(`${k}.f.id`)} help={t(`${k}.f.idHelp`)}>
              <Input className="font-mono" value={form.id} disabled={!isNew} aria-invalid={idTaken} aria-label={t(`${k}.f.id`)} onChange={(e) => set({ id: e.target.value.toLowerCase() })} />
            </Field>
            <Field label={t(`${k}.f.name`)}>
              <Input value={form.name} aria-label={t(`${k}.f.name`)} onChange={(e) => set({ name: e.target.value })} />
            </Field>
          </div>
          <Field label={t(`${k}.f.paths`)} help={t(`${k}.f.pathsHelp`)}>
            <textarea className={area} rows={3} value={form.paths} aria-label={t(`${k}.f.paths`)} onChange={(e) => set({ paths: e.target.value })} />
          </Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label={t(`${k}.f.format`)}>
              <Select value={form.format} onValueChange={(v) => set({ format: v })}>
                <SelectTrigger aria-label={t(`${k}.f.format`)}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {FORMATS.map((f) => (
                    <SelectItem key={f} value={f}>
                      {f}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            {form.format === "json" && (
              <Field label={t(`${k}.f.messages`)} help={t(`${k}.f.messagesHelp`)}>
                <Input className="font-mono" value={form.messages} placeholder="/messages" aria-label={t(`${k}.f.messages`)} onChange={(e) => set({ messages: e.target.value })} />
              </Field>
            )}
          </div>
          {!md && (
            <>
              <Field label={t(`${k}.f.fields`)} help={t(`${k}.f.fieldsHelp`)}>
                <div className="grid grid-cols-[88px_1fr] items-center gap-x-3 gap-y-1.5">
                  {FIELDS.map((f) => (
                    <FieldInput key={f} label={t(`${k}.f.${f}`)} value={form.fields[f]} onChange={(v) => set({ fields: { ...form.fields, [f]: v } })} />
                  ))}
                  <FieldInput label={t(`${k}.f.rolesUser`)} value={form.rolesUser} onChange={(v) => set({ rolesUser: v })} />
                  <FieldInput label={t(`${k}.f.rolesAssistant`)} value={form.rolesAssistant} onChange={(v) => set({ rolesAssistant: v })} />
                </div>
              </Field>
              <Field label={t(`${k}.f.match`)} help={t(`${k}.f.matchHelp`)}>
                <textarea className={area} rows={3} value={form.match} aria-label={t(`${k}.f.match`)} onChange={(e) => set({ match: e.target.value })} />
              </Field>
            </>
          )}
          <label className="flex items-center gap-2 text-body text-fg-1">
            <Switch checked={form.enabled} onCheckedChange={(v) => set({ enabled: v })} aria-label={t(`${k}.f.enabled`)} />
            {t(`${k}.f.enabled`)}
          </label>
          {preview && <PreviewPanel p={preview} />}
        </div>
        <DialogFooter>
          <Button variant="neutral" size="compact" disabled={!!busy} onClick={() => void runPreview()}>
            {busy === "preview" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.preview`)}
          </Button>
          <Button variant="neutral" size="compact" disabled={!!busy} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="solid" size="compact" disabled={!!busy || !form.id.trim() || !form.paths.trim() || idTaken} onClick={() => void save()}>
            {busy === "save" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.save`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function FieldInput({ label, value, onChange }: { label: string; value: string; onChange: (v: string) => void }) {
  return (
    <>
      <span className="text-caption text-fg-2">{label}</span>
      <Input className="h-control-sm font-mono text-[12px]" value={value} aria-label={label} onChange={(e) => onChange(e.target.value)} />
    </>
  );
}

function PreviewPanel({ p }: { p: CustomSourcePreview }) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2 rounded-control border border-border bg-subtle p-3">
      <div className="text-caption font-medium text-fg-2">{t(`${k}.previewFiles`, { count: p.files })}</div>
      {p.sample.length > 0 && (
        <ul className="space-y-0.5">
          {p.sample.map((f) => (
            <li key={f} className="break-all font-mono text-[11px] text-fg-2">
              {f}
            </li>
          ))}
        </ul>
      )}
      {p.errors.map((e) => (
        <p key={e} className="break-all text-caption text-danger-text">
          {e}
        </p>
      ))}
      <div className="text-caption font-medium text-fg-2">{t(`${k}.previewTitle`)}</div>
      {p.messages.length === 0 ? (
        <p className="text-caption text-warning-text">{t(`${k}.previewEmpty`)}</p>
      ) : (
        <ul className="max-h-[260px] space-y-1.5 overflow-y-auto">
          {p.messages.map((m, i) => (
            <li key={i} className="rounded-control border border-border bg-surface px-2.5 py-1.5 text-caption">
              <div className="flex items-center gap-2 text-fg-3">
                <Pill tone={m.role === "user" ? "action" : "neutral"}>{m.role}</Pill>
                {m.ts ? new Date(m.ts).toLocaleString() : null}
              </div>
              <div className="mt-1 whitespace-pre-wrap break-words text-fg-1">{m.content}</div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
