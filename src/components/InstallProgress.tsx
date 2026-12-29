import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { PluginInstallProgressEvent } from "../lib/types";
import { formatBytes } from "../lib/format";
import { ProgressBar } from "./ProgressBar";

/** Determinate fraction for phases that report a current/total pair; null otherwise. */
export function installProgressFraction(progress: PluginInstallProgressEvent): number | null {
  const { phase, current, total } = progress;
  if (
    (phase === "downloading" || phase === "extracting" || phase === "copying") &&
    total &&
    total > 0
  ) {
    return Math.min(1, current / total);
  }
  return null;
}

/** Inline progress panel for plugin installs (zip, folder, store, activation). */
export function InstallProgressPanel({
  progress,
  className = "mt-3",
}: {
  progress: PluginInstallProgressEvent;
  className?: string;
}) {
  const { t } = useTranslation("plugins");
  const fraction = installProgressFraction(progress);
  let detail = "";
  if (
    (progress.phase === "downloading" || progress.phase === "copying") &&
    progress.total &&
    progress.total > 0
  ) {
    detail = `${formatBytes(progress.current)} / ${formatBytes(progress.total)}`;
  } else if (progress.phase === "extracting" && progress.total && progress.total > 0) {
    detail = t("installProgress.entries", {
      done: progress.current,
      total: progress.total,
    });
  }
  return (
    <div className={`${className} rounded-xl border border-white/[0.07] bg-black/20 p-3.5`}>
      <div className="flex items-center justify-between gap-2 text-[11.5px]">
        <span className="inline-flex min-w-0 items-center gap-2 text-paper/75">
          <Loader2 size={13} className="shrink-0 animate-spin text-info-400" />
          <span className="truncate">{t(`installProgress.${progress.phase}`)}</span>
        </span>
        <span className="shrink-0 font-mono text-[10.5px] text-muted">
          {detail || (fraction !== null ? `${Math.round(fraction * 100)}%` : "")}
        </span>
      </div>
      <ProgressBar value={fraction} className="mt-2" />
      {progress.phase === "error" && progress.error && (
        <div className="mt-2 text-[11px] text-rec-400">{progress.error}</div>
      )}
    </div>
  );
}
