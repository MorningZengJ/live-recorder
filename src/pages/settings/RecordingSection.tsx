import { useTranslation } from "react-i18next";
import { FolderOpen, Terminal } from "lucide-react";
import type { Settings } from "../../lib/types";
import { renderTemplatePreview } from "../../lib/format";
import { Button, Field } from "../../components/ui";
import { SettingsCard, SettingRow } from "./shared";

interface RecordingSectionProps {
  draft: Settings;
  set: <K extends keyof Settings>(key: K, value: Settings[K]) => void;
  onPickOutput: () => void;
}

export function RecordingSection({ draft, set, onPickOutput }: RecordingSectionProps) {
  const { t } = useTranslation(["settings", "common"]);

  return (
    <SettingsCard title={t("recording.title")} icon={<Terminal size={16} />}>
      <div className="space-y-5">
        <Field
          label={t("recording.outputDir.label")}
          hint={t("recording.outputDir.hint")}
        >
          <div className="flex flex-col gap-2 sm:flex-row">
            <input
              value={draft.outputDir}
              onChange={(e) => set("outputDir", e.target.value)}
              className="input-base flex-1 font-mono text-[12px]"
              spellCheck={false}
            />
            <Button variant="secondary" onClick={onPickOutput} icon={<FolderOpen size={14} />}>
              {t("common:actions.browse")}
            </Button>
          </div>
        </Field>

        <div className="grid gap-5 sm:grid-cols-2">
          <Field
            label={t("recording.filenameTemplate.label")}
            hint={t("recording.filenameTemplate.hint")}
          >
            <input
              value={draft.filenameTemplate}
              onChange={(e) => set("filenameTemplate", e.target.value)}
              className="input-base font-mono text-[12px]"
              spellCheck={false}
            />
            <div className="mt-2 truncate rounded-lg border border-white/[0.06] bg-black/20 px-2.5 py-1.5 font-mono text-[10.5px] text-paper/45">
              {renderTemplatePreview(draft.filenameTemplate || "{date}-{time}-{title}")} .mp4
            </div>
          </Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label={t("recording.maxConcurrent.label")}>
              <select
                value={draft.maxConcurrent}
                onChange={(e) => set("maxConcurrent", Number(e.target.value))}
                className="input-base h-10"
              >
                {[1, 2, 3, 4, 5, 6].map((n) => (
                  <option key={n} value={n}>
                    {t("recording.maxConcurrent.option", { count: n })}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("recording.segmentSeconds.label")}>
              <select
                value={draft.segmentSeconds}
                onChange={(e) => set("segmentSeconds", Number(e.target.value))}
                className="input-base h-10"
              >
                {[2, 3, 4, 5, 6, 8, 10].map((n) => (
                  <option key={n} value={n}>
                    {t("recording.segmentSeconds.option", { count: n })}
                  </option>
                ))}
              </select>
            </Field>
          </div>
        </div>

        <div className="hairline" />
        <SettingRow
          title={t("recording.folderByPlugin.title")}
          description={t("recording.folderByPlugin.description")}
          checked={draft.folderByPlugin}
          onChange={(v) => set("folderByPlugin", v)}
        />
        <SettingRow
          title={t("recording.folderByStreamer.title")}
          description={t("recording.folderByStreamer.description")}
          checked={draft.folderByStreamer}
          onChange={(v) => set("folderByStreamer", v)}
        />
        <div className="hairline" />
        <SettingRow
          title={t("recording.autoReconnect.title")}
          description={t("recording.autoReconnect.description")}
          checked={draft.autoReconnect}
          onChange={(v) => set("autoReconnect", v)}
        />
        <Field
          label={t("recording.resumeWait.label")}
          hint={t("recording.resumeWait.hint")}
        >
          <div className="flex items-center gap-2">
            <input
              type="number"
              min={0}
              max={120}
              step={1}
              value={Math.round(draft.resumeWaitSeconds / 60)}
              disabled={!draft.autoReconnect}
              onChange={(e) => {
                const value = Number(e.target.value);
                const minutes = Number.isFinite(value)
                  ? Math.max(0, Math.min(120, Math.round(value)))
                  : 0;
                set("resumeWaitSeconds", minutes * 60);
              }}
              className="input-base h-10 w-28 font-mono text-[12px] disabled:opacity-45"
              aria-label={t("recording.resumeWait.label")}
            />
            <span className="text-[12px] text-muted">{t("recording.resumeWait.unit")}</span>
          </div>
        </Field>
      </div>
    </SettingsCard>
  );
}
