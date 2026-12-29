import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { FinalizeProgress } from "../lib/types";
import { ProgressBar } from "./ProgressBar";

/**
 * Inline progress block for a session that is stopping or finalizing. Uses the `record`
 * namespace for phase labels so the recording card and the watch page share the same wording.
 */
export function FinalizeProgressPanel({
  progress,
  className = "mt-3",
}: {
  progress: FinalizeProgress | null | undefined;
  className?: string;
}) {
  const { t } = useTranslation("record");
  if (!progress) {
    return (
      <div
        className={`${className} flex items-center gap-2 rounded-lg border border-info-400/15 bg-info-400/[0.05] px-3 py-2 text-[11.5px] text-info-400`}
      >
        <Loader2 size={13} className="shrink-0 animate-spin" />
        {t("session.finalizingNote")}
      </div>
    );
  }
  const merging = progress.phase === "merging";
  const determinate = merging && progress.progress > 0;
  const percent = Math.round(Math.min(1, Math.max(0, progress.progress)) * 100);
  const retryNote =
    merging && progress.attempt > 1 && progress.mode
      ? t("session.finalize.retrying", {
          mode: t(`session.finalize.mode.${progress.mode}`),
          attempt: progress.attempt,
        })
      : null;
  return (
    <div
      className={`${className} rounded-lg border border-info-400/15 bg-info-400/[0.05] px-3 py-2.5`}
    >
      <div className="flex items-center gap-2 text-[11.5px] text-info-400">
        <Loader2 size={13} className="shrink-0 animate-spin" />
        <span className="min-w-0 flex-1 truncate">
          {t(`session.finalize.phase.${progress.phase}`)}
        </span>
        {merging && progress.speed ? (
          <span className="shrink-0 font-mono text-paper/55">{progress.speed}</span>
        ) : null}
        {determinate ? (
          <span className="shrink-0 font-mono tabular-nums">{percent}%</span>
        ) : null}
      </div>
      <ProgressBar value={determinate ? progress.progress : null} className="mt-2" />
      {retryNote && <div className="mt-1.5 text-[11px] text-warn-400/90">{retryNote}</div>}
    </div>
  );
}
