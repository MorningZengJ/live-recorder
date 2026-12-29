import { Trans, useTranslation } from "react-i18next";
import {
  CheckCircle2,
  Cpu,
  DownloadCloud,
  FolderOpen,
  Info,
  RefreshCw,
} from "lucide-react";
import type { FfmpegDownloadEvent, FfmpegStatus, FfmpegUpdateInfo } from "../../lib/types";
import { formatBytes } from "../../lib/format";
import { Badge, Button, ErrorPanel, Field, Spinner } from "../../components/ui";
import { ProgressBar } from "../../components/ProgressBar";
import { SettingsCard } from "./shared";

interface EngineSectionProps {
  status: FfmpegStatus;
  sourceLabel: string;
  customPath: string;
  onCustomPathChange: (value: string) => void;
  selectedManaged: string | null;
  updateInfo: FfmpegUpdateInfo | null;
  checkingUpdate: boolean;
  updateError: string | null;
  downloading: boolean;
  progress: FfmpegDownloadEvent | null;
  redetecting: boolean;
  onRedetect: () => void;
  onPickFfmpeg: () => void;
  onCheckUpdate: () => void;
  onDownloadUpdate: () => void;
  onUseManaged: (version: string) => void;
}

export function EngineSection({
  status,
  sourceLabel,
  customPath,
  onCustomPathChange,
  selectedManaged,
  updateInfo,
  checkingUpdate,
  updateError,
  downloading,
  progress,
  redetecting,
  onRedetect,
  onPickFfmpeg,
  onCheckUpdate,
  onDownloadUpdate,
  onUseManaged,
}: EngineSectionProps) {
  const { t } = useTranslation(["settings", "common"]);
  // Reflect the pending draft selection before the backend status refreshes.
  const activeVersion = selectedManaged ?? status.activeManaged;

  return (
    <SettingsCard
      title={t("ffmpeg.title")}
      icon={<Cpu size={16} />}
    >
      <div className="rounded-xl border border-white/[0.07] bg-black/20 p-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex items-start gap-3">
            <div
              className={
                "grid h-10 w-10 shrink-0 place-items-center rounded-xl border " +
                (status.available
                  ? "border-ok-500/20 bg-ok-500/[0.07] text-ok-400"
                  : "border-warn-400/20 bg-warn-400/[0.07] text-warn-400")
              }
            >
              {status.available ? <CheckCircle2 size={18} /> : <Info size={18} />}
            </div>
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-display text-[14px] font-semibold text-paper">
                  {status.available ? t("ffmpeg.available") : t("ffmpeg.missing")}
                </span>
                <Badge tone={status.available ? "ok" : "warn"}>{sourceLabel}</Badge>
              </div>
              <div className="mt-1 text-[11.5px] text-muted">
                {status.available ? (
                  <>
                    <Trans
                      ns="settings"
                      i18nKey="ffmpeg.versionLine"
                      values={{ version: status.version }}
                      components={{ mono: <span className="font-mono text-paper/70" /> }}
                    />
                    {status.activeManaged
                      ? t("ffmpeg.managedVersion", { version: status.activeManaged })
                      : ""}
                  </>
                ) : (
                  status.message || t("ffmpeg.missingHint")
                )}
              </div>
              {status.ffmpegPath && (
                <div className="mt-1 truncate font-mono text-[10.5px] text-muted/70" title={status.ffmpegPath}>
                  {status.ffmpegPath}
                </div>
              )}
              {status.available && status.message && (
                <div className="mt-1 text-[11px] text-warn-400">{status.message}</div>
              )}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="secondary" onClick={onRedetect} loading={redetecting} icon={!redetecting ? <RefreshCw size={12} /> : undefined}>
              {t("ffmpeg.redetect")}
            </Button>
            <Button
              size="sm"
              variant={updateInfo?.updateAvailable ? "primary" : "secondary"}
              onClick={onCheckUpdate}
              loading={checkingUpdate}
              icon={!checkingUpdate ? <DownloadCloud size={12} /> : undefined}
            >
              {t("ffmpeg.checkUpdate")}
            </Button>
          </div>
        </div>

        {updateError && (
          <div className="mt-3">
            <ErrorPanel message={updateError} compact />
          </div>
        )}

        {updateInfo && (
          <div className="mt-3 rounded-xl border border-info-400/20 bg-info-400/[0.05] p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-[12.5px] font-medium text-paper/90">
                  {updateInfo.updateAvailable
                    ? t("ffmpeg.updateAvailable", { tag: updateInfo.latestTag })
                    : t("ffmpeg.latestInstalled", { tag: updateInfo.latestTag })}
                </div>
                <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                  {updateInfo.assetName} · {formatBytes(updateInfo.assetSize)}
                </div>
              </div>
              {updateInfo.updateAvailable ? (
                <Button size="sm" variant="primary" onClick={onDownloadUpdate} loading={downloading} icon={!downloading ? <DownloadCloud size={12} /> : undefined}>
                  {t("ffmpeg.downloadInstall")}
                </Button>
              ) : (
                <Badge tone="ok">{t("ffmpeg.latestBadge")}</Badge>
              )}
            </div>
            <p className="mt-2 text-[11px] leading-relaxed text-muted">
              {t("ffmpeg.sourceNote")}
            </p>
          </div>
        )}

        {downloading && progress && (
          <div className="mt-3 rounded-xl border border-white/[0.07] bg-black/20 p-3.5">
            <div className="flex items-center justify-between gap-2 text-[11.5px]">
              <span className="inline-flex items-center gap-2 text-paper/75">
                {progress.phase === "starting" || progress.phase === "verifying" ? (
                  <Spinner size={13} />
                ) : (
                  <DownloadCloud size={13} className="text-info-400" />
                )}
                {progress.phase === "starting"
                  ? t("ffmpeg.download.starting")
                  : progress.phase === "extracting"
                    ? t("ffmpeg.download.extracting")
                    : progress.phase === "verifying"
                      ? t("ffmpeg.download.verifying")
                      : progress.phase === "done"
                        ? t("ffmpeg.download.done")
                        : progress.phase === "error"
                          ? t("ffmpeg.download.error")
                          : t("ffmpeg.download.downloading")}
              </span>
              <span className="font-mono text-[10.5px] text-muted">
                {progress.phase === "downloading" && progress.total > 0
                  ? `${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)}`
                  : progress.phase === "extracting" && progress.total > 0
                    ? t("ffmpeg.download.entries", {
                        done: progress.downloaded,
                        total: progress.total,
                      })
                    : ""}
              </span>
            </div>
            <ProgressBar
              className="mt-2"
              value={
                progress.phase === "done"
                  ? 1
                  : (progress.phase === "downloading" || progress.phase === "extracting") &&
                      progress.total > 0
                    ? progress.downloaded / progress.total
                    : null
              }
            />
            {progress.phase === "error" && progress.error && (
              <div className="mt-2 text-[11px] text-rec-400">{progress.error}</div>
            )}
          </div>
        )}

        {downloading && !progress?.total && (
          <div className="mt-2 text-[11px] text-muted">{t("ffmpeg.download.sizeNote")}</div>
        )}
      </div>

      <div className="mt-4">
        <Field
          label={t("ffmpeg.customPath.label")}
          hint={t("ffmpeg.customPath.hint")}
        >
          <div className="flex flex-col gap-2 sm:flex-row">
            <input
              aria-label={t("ffmpeg.customPath.label")}
              value={customPath}
              onChange={(e) => onCustomPathChange(e.target.value)}
              placeholder="C:\ffmpeg\bin\ffmpeg.exe"
              className="input-base flex-1 font-mono text-[11.5px]"
              spellCheck={false}
            />
            <Button size="md" variant="ghost" onClick={onPickFfmpeg} icon={<FolderOpen size={14} />}>
              {t("common:actions.browse")}
            </Button>
          </div>
        </Field>
      </div>

      {status.managedVersions.length > 0 && (
        <div className="mt-4">
          <div className="mb-2 text-[11.5px] font-medium text-paper/75">{t("ffmpeg.managedTitle")}</div>
          <div className="space-y-1.5">
            {status.managedVersions.map((m) => {
              const inUse = m.version === activeVersion;
              return (
                <div
                  key={m.version}
                  className="flex flex-wrap items-center gap-3 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3.5 py-2.5"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="font-mono text-[12px] text-paper/85">{m.version}</span>
                      {inUse && <Badge tone="ok">{t("ffmpeg.inUse")}</Badge>}
                    </div>
                    <div className="truncate font-mono text-[10px] text-muted/65">{m.ffmpegVersion}</div>
                  </div>
                  {!inUse && (
                    <Button size="sm" variant="secondary" onClick={() => onUseManaged(m.version)}>
                      {t("ffmpeg.useVersion")}
                    </Button>
                  )}
                  {inUse && <span className="text-[10.5px] text-ok-400">{t("ffmpeg.currentEngine")}</span>}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </SettingsCard>
  );
}
