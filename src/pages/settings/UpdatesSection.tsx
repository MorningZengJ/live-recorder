import { useTranslation } from "react-i18next";
import { DownloadCloud, Info, RefreshCw } from "lucide-react";
import type {
  AppUpdateInfo,
  AppUpdateProgress,
  FfmpegStatus,
  Settings,
} from "../../lib/types";
import { formatBytes } from "../../lib/format";
import { Badge, Button, ErrorPanel, Notice, Spinner } from "../../components/ui";
import { MarkdownContent } from "../../components/Markdown";
import { AboutRow, SettingsCard, SettingRow } from "./shared";

interface UpdatesSectionProps {
  draft: Settings;
  set: <K extends keyof Settings>(key: K, value: Settings[K]) => void;
  appVersion: string;
  dataDir: string;
  mediaBase: string;
  ffmpegStatus: FfmpegStatus;
  appUpdate: AppUpdateInfo | null;
  appUpdateChecked: boolean;
  checkingAppUpdate: boolean;
  appUpdateError: string | null;
  appUpdateProgress: AppUpdateProgress | null;
  installingAppUpdate: boolean;
  activeSessionCount: number;
  onCheckAppUpdate: () => void;
  onInstallAppUpdate: () => void;
  onOpenAppUpdateLink: (href?: string | null) => void;
}

export function UpdatesSection({
  draft,
  set,
  appVersion,
  dataDir,
  mediaBase,
  ffmpegStatus,
  appUpdate,
  appUpdateChecked,
  checkingAppUpdate,
  appUpdateError,
  appUpdateProgress,
  installingAppUpdate,
  activeSessionCount,
  onCheckAppUpdate,
  onInstallAppUpdate,
  onOpenAppUpdateLink,
}: UpdatesSectionProps) {
  const { t } = useTranslation(["settings", "common"]);

  return (
    <>
      <SettingsCard
        title={t("updates.title")}
        icon={<DownloadCloud size={16} />}
        description={t("updates.description")}
      >
        <div className="rounded-xl border border-white/[0.07] bg-black/20 p-4">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="flex items-start gap-3">
              <div
                className={
                  "grid h-10 w-10 shrink-0 place-items-center rounded-xl border " +
                  (appUpdate
                    ? "border-info-400/25 bg-info-400/[0.08] text-info-400"
                    : "border-ok-500/20 bg-ok-500/[0.07] text-ok-400")
                }
              >
                <DownloadCloud size={18} />
              </div>
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-display text-[14px] font-semibold text-paper">
                    {t("updates.currentVersion", { version: appVersion })}
                  </span>
                  {appUpdate ? (
                    <Badge tone="info">{t("updates.availableBadge", { version: appUpdate.version })}</Badge>
                  ) : appUpdateChecked ? (
                    <Badge tone="ok">{t("updates.latestBadge")}</Badge>
                  ) : (
                    <Badge tone="neutral">{t("updates.notChecked")}</Badge>
                  )}
                </div>
                <div className="mt-1 text-[11.5px] text-muted">
                  {appUpdate
                    ? t("updates.availableHint", { version: appUpdate.version })
                    : appUpdateChecked
                      ? t("updates.latestHint")
                      : t("updates.checkingHint")}
                </div>
              </div>
            </div>
            <Button
              size="sm"
              variant="secondary"
              onClick={onCheckAppUpdate}
              loading={checkingAppUpdate}
              icon={!checkingAppUpdate ? <RefreshCw size={12} /> : undefined}
            >
              {t("updates.check")}
            </Button>
          </div>

          {appUpdateError && (
            <div className="mt-3">
              <ErrorPanel message={appUpdateError} compact />
            </div>
          )}

          {appUpdate && (
            <div className="mt-3 rounded-xl border border-info-400/20 bg-info-400/[0.05] p-3.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0">
                  <div className="text-[12.5px] font-medium text-paper/90">
                    {t("updates.availableTitle", { version: appUpdate.version })}
                  </div>
                  {appUpdate.date && (
                    <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                      {t("updates.publishedAt", { date: appUpdate.date })}
                    </div>
                  )}
                </div>
                <Button
                  size="sm"
                  variant="primary"
                  onClick={onInstallAppUpdate}
                  loading={installingAppUpdate}
                  disabled={activeSessionCount > 0}
                  icon={!installingAppUpdate ? <DownloadCloud size={12} /> : undefined}
                >
                  {t("updates.install")}
                </Button>
              </div>
              {activeSessionCount > 0 && (
                <div className="mt-2">
                  <Notice tone="warn">{t("updates.recordingActive", { count: activeSessionCount })}</Notice>
                </div>
              )}
              {appUpdate.body && (
                <div className="selectable mt-3 max-h-60 overflow-y-auto rounded-lg border border-white/[0.06] bg-black/25 p-3">
                  <MarkdownContent openLink={onOpenAppUpdateLink}>{appUpdate.body}</MarkdownContent>
                </div>
              )}
            </div>
          )}

          {appUpdateProgress && appUpdateProgress.phase !== "cancelled" && (
            <div className="mt-3 rounded-xl border border-white/[0.07] bg-black/20 p-3.5">
              <div className="flex items-center justify-between gap-2 text-[11.5px]">
                <span className="inline-flex items-center gap-2 text-paper/75">
                  {appUpdateProgress.phase === "starting" || appUpdateProgress.phase === "installing" ? (
                    <Spinner size={13} />
                  ) : (
                    <DownloadCloud size={13} className="text-info-400" />
                  )}
                  {appUpdateProgress.phase === "starting"
                    ? t("updates.progress.starting")
                    : appUpdateProgress.phase === "downloading"
                      ? t("updates.progress.downloading")
                      : appUpdateProgress.phase === "ready"
                        ? t("updates.progress.ready")
                        : appUpdateProgress.phase === "waiting"
                          ? t("updates.progress.waiting", {
                              recordings: appUpdateProgress.recordings ?? 0,
                              jobs: appUpdateProgress.editorJobs ?? 0,
                            })
                          : appUpdateProgress.phase === "installing"
                            ? t("updates.progress.installing")
                            : appUpdateProgress.phase === "done"
                              ? t("updates.progress.done")
                              : t("updates.progress.error")}
                </span>
                <span className="font-mono text-[10.5px] text-muted">
                  {appUpdateProgress.total && appUpdateProgress.total > 0
                    ? `${formatBytes(appUpdateProgress.downloaded)} / ${formatBytes(appUpdateProgress.total)}`
                    : ""}
                </span>
              </div>
              {(appUpdateProgress.phase === "downloading" || appUpdateProgress.phase === "starting") && (
                <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-white/[0.07]">
                  <div
                    className="h-full rounded-full bg-info-400 transition-[width] duration-300"
                    style={{
                      width: `${
                        appUpdateProgress.total && appUpdateProgress.total > 0
                          ? Math.min(
                              100,
                              Math.max(2, (appUpdateProgress.downloaded / appUpdateProgress.total) * 100),
                            )
                          : 5
                      }%`,
                    }}
                  />
                </div>
              )}
              {appUpdateProgress.phase === "error" && appUpdateProgress.error && (
                <div className="mt-2 text-[11px] text-rec-400">{appUpdateProgress.error}</div>
              )}
            </div>
          )}

          <div className="mt-4 border-t border-white/[0.055] pt-4">
            <SettingRow
              title={t("updates.autoInstall.title")}
              description={t("updates.autoInstall.description")}
              checked={draft.autoInstallUpdates}
              onChange={(v) => set("autoInstallUpdates", v)}
            />
          </div>
        </div>
      </SettingsCard>

      <SettingsCard title={t("about.title")} icon={<Info size={16} />} description={t("about.description")}>
        <div className="space-y-2.5 text-[12px]">
          <AboutRow label={t("about.appVersion")} value={`v${appVersion}`} />
          <AboutRow label={t("about.dataDir")} value={dataDir} mono />
          <AboutRow label={t("about.pluginApi")} value="v1 · QuickJS sandbox" />
          <AboutRow label={t("about.storeTopic")} value="live-recorder-plugin" mono />
          <AboutRow label={t("about.ffmpeg")} value={ffmpegStatus.version ?? t("about.notInstalled")} mono />
          <AboutRow label={t("about.mediaServer")} value={mediaBase} mono />
          <p className="pt-2 text-[11px] leading-relaxed text-muted">
            {t("about.disclaimer")}
          </p>
        </div>
      </SettingsCard>
    </>
  );
}
