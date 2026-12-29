import { useTranslation } from "react-i18next";
import { Languages, Zap } from "lucide-react";
import type { LanguagePreference, Settings } from "../../lib/types";
import { Field } from "../../components/ui";
import { SettingsCard, SettingRow } from "./shared";

interface GeneralSectionProps {
  draft: Settings;
  set: <K extends keyof Settings>(key: K, value: Settings[K]) => void;
  effectiveLanguage: string;
  changingLanguage: boolean;
  onLanguageChange: (value: LanguagePreference) => void;
}

export function GeneralSection({
  draft,
  set,
  effectiveLanguage,
  changingLanguage,
  onLanguageChange,
}: GeneralSectionProps) {
  const { t } = useTranslation(["settings", "common"]);

  return (
    <>
      <SettingsCard
        title={t("language.title")}
        icon={<Languages size={16} />}
        description={t("language.description")}
      >
        <Field
          label={t("language.label")}
          hint={t("language.current", { language: effectiveLanguage })}
        >
          <select
            value={draft.language}
            aria-label={t("language.label")}
            onChange={(e) => onLanguageChange(e.target.value as LanguagePreference)}
            className="input-base h-10 max-w-xs"
            disabled={changingLanguage}
          >
            <option value="system">{t("language.options.system")}</option>
            <option value="en">{t("language.options.en")}</option>
            <option value="zh-CN">{t("language.options.zhCN")}</option>
          </select>
        </Field>
      </SettingsCard>

      <SettingsCard title={t("background.title")} icon={<Zap size={16} />} description={t("background.description")}>
        <div className="divide-y divide-white/[0.055]">
          <SettingRow
            title={t("background.closeToTray.title")}
            description={t("background.closeToTray.description")}
            checked={draft.closeToTray}
            onChange={(v) => set("closeToTray", v)}
          />
          <SettingRow
            title={t("background.autostart.title")}
            description={t("background.autostart.description")}
            checked={draft.autostart}
            onChange={(v) => set("autostart", v)}
          />
          <SettingRow
            title={t("background.notifications.title")}
            description={t("background.notifications.description")}
            checked={draft.notifications}
            onChange={(v) => set("notifications", v)}
          />
          <SettingRow
            title={t("background.preventSleep.title")}
            description={t("background.preventSleep.description")}
            checked={draft.preventSleep}
            onChange={(v) => set("preventSleep", v)}
          />
        </div>
      </SettingsCard>
    </>
  );
}
