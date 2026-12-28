import { Check, Clock3, Loader2, Radio, RefreshCw, TriangleAlert, WifiOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { SessionStatus } from "../lib/types";
import { cx } from "../lib/format";

export function SessionStatusBadge({ status, className }: { status: SessionStatus; className?: string }) {
  const { t } = useTranslation("common");
  const style: Record<SessionStatus, { icon: React.ReactNode; cls: string }> = {
    starting: { icon: <Loader2 size={11} className="animate-spin" />, cls: "border-white/10 bg-white/[0.05] text-paper/65" },
    recording: { icon: <span className="live-dot" />, cls: "border-rec-500/30 bg-rec-500/[0.1] text-rec-400" },
    reconnecting: { icon: <RefreshCw size={11} className="animate-spin" />, cls: "border-warn-400/30 bg-warn-400/[0.09] text-warn-400" },
    waiting: { icon: <Clock3 size={11} />, cls: "border-warn-400/30 bg-warn-400/[0.09] text-warn-400" },
    finalizing: { icon: <Loader2 size={11} className="animate-spin" />, cls: "border-info-400/30 bg-info-400/[0.09] text-info-400" },
    completed: { icon: <Check size={11} />, cls: "border-ok-500/30 bg-ok-500/[0.1] text-ok-400" },
    interrupted: { icon: <WifiOff size={11} />, cls: "border-warn-400/30 bg-warn-400/[0.09] text-warn-400" },
    failed: { icon: <TriangleAlert size={11} />, cls: "border-rec-500/30 bg-rec-500/[0.09] text-rec-400" },
  };
  const s = style[status] ?? style.failed;
  return (
    <span
      className={cx(
        "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium leading-5",
        s.cls,
        className,
      )}
    >
      {s.icon}
      {t(`status.${status}`)}
    </span>
  );
}

export function LiveMark() {
  return (
    <span className="inline-flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-[0.16em] text-rec-400">
      <Radio size={12} />
      Live
    </span>
  );
}
