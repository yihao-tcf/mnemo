// 设置 → MCP → 使用说明：
//   1. GuideSettings：把一段「什么时候查 / 写智忆 + 极简 CLI 兜底」的短说明写进各 Agent 的全局规则文件（后端 memory::guide）。
//   2. SkillSettings：把完整的智忆操作手册（MCP 工具 / CLI 兜底 / HTTP API / mnemo-mcp 路径）安装为各 Agent 的 mnemo/SKILL.md（后端 memory::skill）。
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ChevronRight, Loader2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { agentLabel } from "@/components/memories/MemorySettings";
import { SettingsBlock, SettingsCard, SettingsRow } from "@/components/settings/SettingsLayout";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import { Switch } from "@/components/ui/switch";
import { memoriesApi, type GuideStatus, type GuideTarget, type SkillStatus, type SkillTarget } from "@/lib/api/memories";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";

export const GUIDE_QUERY_KEY = ["memory", "guide"] as const;
export const SKILL_QUERY_KEY = ["memory", "skill"] as const;

export function GuideSettings() {
  const { t } = useTranslation();
  const k = "mem.guide";
  const guide = useQuery({ queryKey: GUIDE_QUERY_KEY, queryFn: memoriesApi.guideStatus });
  const [busy, setBusy] = useState<string | null>(null);

  const apply = async (key: string, run: () => Promise<GuideStatus>, done: (r: GuideStatus) => void) => {
    setBusy(key);
    try {
      const r = await run();
      done(r);
      (r.errors ?? []).forEach((e) => toast.error(e));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      await guide.refetch();
      setBusy(null);
    }
  };

  const toggle = (g: GuideTarget, on: boolean) =>
    apply(g.agent, () => memoriesApi.setGuide(g.agent, on), () => toast.success(t(on ? `${k}.writtenOk` : `${k}.removedOk`, { name: agentLabel(g.agent) || g.name })));

  const setAll = (on: boolean) =>
    apply(on ? "*on" : "*off", () => memoriesApi.setGuideAll(on), (r) => {
      const n = r.changed ?? 0;
      if (n === 0) toast.info(t(`${k}.nothingChanged`));
      else toast.success(t(on ? `${k}.allWritten` : `${k}.allRemoved`, { count: n }));
    });

  const targets = guide.data?.targets ?? [];
  const anyWritten = targets.some((g) => g.installed);
  const anyMissing = targets.some((g) => g.detected && !(g.installed && g.upToDate));

  return (
    <SettingsBlock
      title={t(`${k}.title`)}
      actions={
        <>
          <Button size="compact" variant="neutral" disabled={busy !== null || !anyWritten} onClick={() => void setAll(false)}>
            {busy === "*off" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.removeAll`)}
          </Button>
          <Button size="compact" variant="solid" disabled={busy !== null || !anyMissing} onClick={() => void setAll(true)}>
            {busy === "*on" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.writeAll`)}
          </Button>
        </>
      }
    >
      <p className="-mt-1 text-caption text-fg-2">{t(`${k}.desc`)}</p>
      <p className="text-caption text-fg-3">{t(`${k}.note`)}</p>
      {guide.isError && <Notice tone="danger" title={extractErrorMessage(guide.error)} />}
      <SettingsCard>
        {targets.map((g) => {
          const state = !g.detected && !g.installed ? t(`${k}.notDetected`) : !g.installed ? t(`${k}.notWritten`) : g.upToDate ? t(`${k}.written`) : t(`${k}.outdated`);
          return (
            <SettingsRow
              key={g.agent}
              label={
                <span className="flex items-center gap-2">
                  {agentLabel(g.agent) || g.name}
                  <span className={cn("rounded-[4px] px-1.5 text-[11px] font-normal leading-[18px]", g.installed && g.upToDate ? "bg-success-soft text-success-text" : g.installed ? "bg-warning-soft text-warning-text" : "bg-subtle text-fg-2")}>{state}</span>
                  {g.standalone && <span className="text-[11px] font-normal text-fg-3">{t(`${k}.standalone`)}</span>}
                </span>
              }
              description={<span className="font-mono">{g.path}</span>}
              control={
                busy === g.agent ? (
                  <Loader2 className="h-4 w-4 animate-spin text-fg-3" />
                ) : (
                  <Switch
                    checked={g.installed}
                    disabled={busy !== null || (!g.detected && !g.installed)}
                    onCheckedChange={(v) => void toggle(g, v)}
                    aria-label={`${agentLabel(g.agent) || g.name} · ${t(`${k}.title`)}`}
                  />
                )
              }
            />
          );
        })}
        {guide.isLoading && (
          <div className="flex justify-center py-6">
            <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
          </div>
        )}
      </SettingsCard>
      {guide.data?.text && (
        <DocTextEditor
          i18nPrefix={k}
          text={guide.data.text}
          custom={Boolean(guide.data.custom)}
          onSave={memoriesApi.setGuideText}
          onSaved={() => void guide.refetch()}
        />
      )}
    </SettingsBlock>
  );
}

/** 智忆内置 Skill（SKILL.md）：安装到各 Agent 的 skills 目录 */
export function SkillSettings() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const k = "mem.skill";
  const skill = useQuery({ queryKey: SKILL_QUERY_KEY, queryFn: memoriesApi.skillStatus });
  const [busy, setBusy] = useState<string | null>(null);

  const labelOf = (s: SkillTarget) => (s.agent === "agents" ? t(`${k}.sharedTarget`) : agentLabel(s.agent) || s.name);

  const apply = async (key: string, run: () => Promise<SkillStatus>, done: (r: SkillStatus) => void) => {
    setBusy(key);
    try {
      const r = await run();
      done(r);
      (r.errors ?? []).forEach((e) => toast.error(e));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      await Promise.all([skill.refetch(), queryClient.invalidateQueries({ queryKey: GUIDE_QUERY_KEY })]);
      setBusy(null);
    }
  };

  const toggle = (s: SkillTarget, on: boolean) =>
    apply(s.agent, () => memoriesApi.setSkill(s.agent, on), () => toast.success(t(on ? `${k}.installedOk` : `${k}.removedOk`, { name: labelOf(s) })));

  const setAll = (on: boolean) =>
    apply(on ? "*on" : "*off", () => memoriesApi.setSkillAll(on), (r) => {
      const n = r.changed ?? 0;
      if (n === 0) toast.info(t(`${k}.nothingChanged`));
      else toast.success(t(on ? `${k}.allInstalled` : `${k}.allRemoved`, { count: n }));
    });

  const targets = skill.data?.targets ?? [];
  const anyManaged = targets.some((s) => s.managed);
  const anyInstallable = targets.some((s) => s.detected && (!s.installed || (s.managed && !s.upToDate)));

  return (
    <SettingsBlock
      title={t(`${k}.title`)}
      actions={
        <>
          <Button size="compact" variant="neutral" disabled={busy !== null || !anyManaged} onClick={() => void setAll(false)}>
            {busy === "*off" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.removeAll`)}
          </Button>
          <Button size="compact" variant="solid" disabled={busy !== null || !anyInstallable} onClick={() => void setAll(true)}>
            {busy === "*on" && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t(`${k}.installAll`)}
          </Button>
        </>
      }
    >
      <p className="-mt-1 text-caption text-fg-2">{t(`${k}.desc`)}</p>
      <p className="text-caption text-fg-3">{t(`${k}.note`)}</p>
      {skill.isError && <Notice tone="danger" title={extractErrorMessage(skill.error)} />}
      <SettingsCard>
        {targets.map((s) => {
          const unmanaged = s.installed && !s.managed;
          const state = !s.detected && !s.installed
            ? t(`${k}.notDetected`)
            : unmanaged
              ? t(`${k}.unmanaged`)
              : !s.installed
                ? t(`${k}.notInstalled`)
                : s.upToDate
                  ? t(`${k}.installed`)
                  : t(`${k}.outdated`);
          return (
            <SettingsRow
              key={s.agent}
              label={
                <span className="flex items-center gap-2">
                  {labelOf(s)}
                  <span
                    className={cn(
                      "rounded-[4px] px-1.5 text-[11px] font-normal leading-[18px]",
                      s.managed && s.upToDate ? "bg-success-soft text-success-text" : s.managed ? "bg-warning-soft text-warning-text" : "bg-subtle text-fg-2",
                    )}
                  >
                    {state}
                  </span>
                  {s.agent === "agents" && <span className="text-[11px] font-normal text-fg-3">{t(`${k}.sharedHint`)}</span>}
                </span>
              }
              description={<span className="font-mono">{s.path}</span>}
              control={
                busy === s.agent ? (
                  <Loader2 className="h-4 w-4 animate-spin text-fg-3" />
                ) : (
                  <Switch
                    checked={s.installed}
                    disabled={busy !== null || unmanaged || (!s.detected && !s.installed)}
                    onCheckedChange={(v) => void toggle(s, v)}
                    aria-label={`${labelOf(s)} · ${t(`${k}.title`)}`}
                  />
                )
              }
            />
          );
        })}
        {skill.isLoading && (
          <div className="flex justify-center py-6">
            <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
          </div>
        )}
      </SettingsCard>
      {skill.data?.text && (
        <DocTextEditor
          i18nPrefix={k}
          text={skill.data.text}
          custom={Boolean(skill.data.custom)}
          onSave={memoriesApi.setSkillText}
          onSaved={() => void skill.refetch()}
        />
      )}
    </SettingsBlock>
  );
}

/** 折叠式文本编辑器（使用说明与 Skill 共用）：展开后可编辑、保存 / 撤销修改 / 恢复默认 */
function DocTextEditor({
  i18nPrefix: k,
  text,
  custom,
  onSave,
  onSaved,
}: {
  i18nPrefix: string;
  text: string;
  custom: boolean;
  onSave: (text: string) => Promise<{ text: string; refreshed?: number }>;
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(text);
  const [saving, setSaving] = useState(false);
  // 后端内容真正变化时（保存后 refetch / 装了命令行或 Skill）且本地没在改：跟上；保存当刻不提前改 prevText，避免异步 refetch 前被旧 prop 覆盖回去
  const prevText = useRef(text);
  useEffect(() => {
    if (text !== prevText.current) {
      const prev = prevText.current;
      prevText.current = text;
      setDraft((d) => (d.trim() === prev.trim() ? text : d));
    }
  }, [text]);

  const dirty = draft.trim() !== text.trim();
  const isDefault = !custom && !dirty;

  const save = async (nextText: string) => {
    setSaving(true);
    try {
      const r = await onSave(nextText);
      setDraft(r.text);
      const n = r.refreshed ?? 0;
      toast.success(n ? t(`${k}.textSavedRefreshed`, { count: n }) : t(nextText.trim() ? `${k}.textSaved` : `${k}.textReset`));
      onSaved();
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <button type="button" className="flex items-center gap-1 self-start text-caption text-fg-2 hover:text-fg-1" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
        <ChevronRight className={cn("h-3.5 w-3.5 transition-transform", open && "rotate-90")} />
        {t(`${k}.preview`)}
        {custom && <span className="ms-1 rounded-[4px] bg-action-soft px-1.5 text-[11px] leading-[18px] text-action-text">{t(`${k}.customized`)}</span>}
      </button>
      {open && (
        <div className="flex flex-col gap-2">
          <textarea
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            rows={Math.min(22, Math.max(8, draft.split("\n").length + 1))}
            spellCheck={false}
            aria-label={t(`${k}.preview`)}
            className="w-full resize-y rounded-panel border border-border bg-surface px-3 py-2.5 font-mono text-caption leading-5 text-fg-1 outline-none transition-colors focus:border-action"
          />
          <div className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 text-caption text-fg-3">{t(`${k}.textHint`, { count: draft.trim().length })}</span>
            {!isDefault && (
              <Button size="compact" variant="quiet" disabled={saving} onClick={() => void save("")}>
                {t(`${k}.resetText`)}
              </Button>
            )}
            {dirty && (
              <Button size="compact" variant="neutral" disabled={saving} onClick={() => setDraft(text)}>
                {t(`${k}.discard`)}
              </Button>
            )}
            <Button size="compact" variant="solid" disabled={saving || !dirty || !draft.trim()} onClick={() => void save(draft)}>
              {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {t(`${k}.saveText`)}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
