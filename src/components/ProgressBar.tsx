import { cx } from "../lib/format";

export type ProgressTone = "info" | "rec" | "warn" | "ok";

const FILL: Record<ProgressTone, string> = {
  info: "bg-info-400",
  rec: "bg-rec-500",
  warn: "bg-warn-400",
  ok: "bg-ok-400",
};

/** Thin progress bar shared by long-running operations. Pass `value={null}` for indeterminate. */
export function ProgressBar({
  value,
  tone = "info",
  size = "sm",
  className,
}: {
  value: number | null;
  tone?: ProgressTone;
  size?: "sm" | "md";
  className?: string;
}) {
  const indeterminate = value === null || !Number.isFinite(value);
  const pct = indeterminate ? 0 : Math.min(100, Math.max(2, Math.round(value * 100)));
  return (
    <div
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={indeterminate ? undefined : pct}
      className={cx(
        "relative overflow-hidden rounded-full bg-white/[0.07]",
        size === "md" ? "h-2" : "h-1.5",
        className,
      )}
    >
      {indeterminate ? (
        <div
          className={cx(
            "animate-progress-indeterminate absolute inset-y-0 left-0 w-1/3 rounded-full",
            FILL[tone],
          )}
        />
      ) : (
        <div
          className={cx("h-full rounded-full transition-[width] duration-300", FILL[tone])}
          style={{ width: `${pct}%` }}
        />
      )}
    </div>
  );
}
