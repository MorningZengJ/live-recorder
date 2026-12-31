import type { ButtonHTMLAttributes, ReactNode } from "react";
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { AlertTriangle, Check, Info, Loader2, X, XCircle } from "lucide-react";
import { cx } from "../lib/format";

type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "outline-danger";
type ButtonSize = "xs" | "sm" | "md" | "lg" | "icon";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
  icon?: ReactNode;
}

export function Button({
  variant = "secondary",
  size = "md",
  loading = false,
  icon,
  children,
  className,
  disabled,
  ...rest
}: ButtonProps) {
  const base =
    "inline-flex items-center justify-center gap-2 rounded-xl font-medium whitespace-nowrap transition-all duration-150 active:scale-[0.98] disabled:opacity-45 disabled:active:scale-100 disabled:cursor-not-allowed select-none";
  const variants: Record<ButtonVariant, string> = {
    primary:
      "bg-rec-500 text-white shadow-[0_10px_26px_-10px_rgba(255,75,62,0.8)] hover:bg-rec-400 hover:shadow-[0_12px_30px_-10px_rgba(255,75,62,0.9)]",
    secondary:
      "bg-white/[0.055] text-paper border border-white/[0.09] hover:bg-white/[0.09] hover:border-white/[0.16]",
    ghost: "text-paper/70 hover:text-paper hover:bg-white/[0.06]",
    danger: "bg-rec-600/90 text-white hover:bg-rec-500 shadow-[0_10px_24px_-12px_rgba(222,53,41,0.8)]",
    "outline-danger":
      "border border-rec-500/40 text-rec-400 hover:bg-rec-500/10 hover:border-rec-500/60",
  };
  const sizes: Record<ButtonSize, string> = {
    xs: "h-7 px-2.5 text-[11px]",
    sm: "h-8 px-3 text-xs",
    md: "h-10 px-4 text-[13px]",
    lg: "h-11 px-5 text-sm",
    icon: "h-9 w-9",
  };
  return (
    <button
      type="button"
      {...rest}
      disabled={disabled || loading}
      className={cx(base, variants[variant], sizes[size], className)}
    >
      {loading ? <Loader2 size={15} className="animate-spin" /> : icon}
      {children}
    </button>
  );
}

export function Toggle({
  checked,
  onChange,
  disabled,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  label?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cx(
        "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full border transition-colors duration-200 disabled:opacity-45",
        checked
          ? "border-rec-500/60 bg-rec-500/90"
          : "border-white/10 bg-white/[0.07] hover:bg-white/[0.11]",
      )}
    >
      <span
        className={cx(
          "inline-block h-[18px] w-[18px] rounded-full bg-white shadow-sm transition-transform duration-200",
          checked ? "translate-x-[21px]" : "translate-x-[3px]",
        )}
      />
    </button>
  );
}

type BadgeTone = "neutral" | "rec" | "ok" | "warn" | "info" | "violet" | "outline";

export function Badge({
  children,
  tone = "neutral",
  className,
  dot = false,
}: {
  children: ReactNode;
  tone?: BadgeTone;
  className?: string;
  dot?: boolean;
}) {
  const tones: Record<BadgeTone, string> = {
    neutral: "bg-white/[0.06] text-paper/75 border-white/[0.08]",
    rec: "bg-rec-500/12 text-rec-400 border-rec-500/25",
    ok: "bg-ok-500/12 text-ok-400 border-ok-500/25",
    warn: "bg-warn-400/12 text-warn-400 border-warn-400/25",
    info: "bg-info-400/12 text-info-400 border-info-400/25",
    violet: "bg-violet-400/12 text-violet-400 border-violet-400/25",
    outline: "bg-transparent text-paper/60 border-white/10",
  };
  return (
    <span
      className={cx(
        "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium leading-5 whitespace-nowrap",
        tones[tone],
        className,
      )}
    >
      {dot && <span className={cx("h-1.5 w-1.5 rounded-full", tone === "rec" ? "bg-rec-500" : "bg-current")} />}
      {children}
    </span>
  );
}

export function Spinner({ size = 18, className }: { size?: number; className?: string }) {
  return <Loader2 size={size} className={cx("animate-spin text-paper/60", className)} />;
}

export function Modal({
  open,
  onClose,
  title,
  subtitle,
  children,
  footer,
  width = "max-w-lg",
  className,
  bodyClassName,
  dismissOnBackdrop = true,
}: {
  open: boolean;
  onClose: () => void;
  title?: ReactNode;
  subtitle?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  width?: string;
  /** Extra classes merged onto the dialog element (e.g. a fixed height). */
  className?: string;
  /** Replaces the default scrollable body classes when provided. */
  bodyClassName?: string;
  dismissOnBackdrop?: boolean;
}) {
  const { t } = useTranslation("common");
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-5">
      <div
        className="absolute inset-0 bg-black/70 backdrop-blur-[3px]"
        onClick={() => dismissOnBackdrop && onClose()}
      />
      <div
        role="dialog"
        aria-modal="true"
        className={cx(
          "relative z-10 max-h-[88vh] w-full overflow-hidden rounded-2xl border border-white/[0.09] bg-ink-850 shadow-[0_40px_120px_-20px_rgba(0,0,0,0.9)] animate-modal-in flex flex-col",
          width,
          className,
        )}
      >
        {(title || subtitle) && (
          <div className="flex items-start justify-between gap-4 border-b border-white/[0.06] px-6 pb-4 pt-5">
            <div className="min-w-0">
              {title && <h2 className="font-display text-lg font-semibold tracking-tight text-paper">{title}</h2>}
              {subtitle && <div className="mt-0.5 text-[12.5px] text-muted">{subtitle}</div>}
            </div>
            <button
              type="button"
              onClick={onClose}
              className="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-muted transition-colors hover:bg-white/[0.07] hover:text-paper"
              aria-label={t("a11y.closeDialog")}
            >
              <X size={17} />
            </button>
          </div>
        )}
        <div data-modal-body className={bodyClassName ?? "thin-scroll flex-1 overflow-y-auto px-6 py-5"}>
          {children}
        </div>
        {footer && (
          <div className="flex items-center justify-end gap-2.5 border-t border-white/[0.06] bg-black/20 px-6 py-4">
            {footer}
          </div>
        )}
      </div>
    </div>
  );
}

export function ConfirmDialog({
  open,
  title,
  message,
  confirmLabel,
  cancelLabel,
  danger = false,
  busy = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  message: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation("common");
  return (
    <Modal
      open={open}
      onClose={onCancel}
      title={title}
      width="max-w-md"
      footer={
        <>
          <Button variant="ghost" onClick={onCancel} disabled={busy}>
            {cancelLabel ?? t("actions.cancel")}
          </Button>
          <Button variant={danger ? "danger" : "primary"} onClick={onConfirm} loading={busy}>
            {confirmLabel ?? t("actions.confirm")}
          </Button>
        </>
      }
    >
      <div className="text-[13.5px] leading-relaxed text-paper/80">{message}</div>
    </Modal>
  );
}

export function ErrorPanel({
  title,
  message,
  details,
  code,
  action,
  compact = false,
}: {
  title?: string;
  message: string;
  details?: string | null;
  code?: string;
  action?: ReactNode;
  compact?: boolean;
}) {
  const { t } = useTranslation("common");
  return (
    <div
      className={cx(
        "rounded-xl border border-rec-500/25 bg-rec-500/[0.07]",
        compact ? "px-3.5 py-2.5" : "px-4 py-3.5",
      )}
    >
      <div className="flex items-start gap-3">
        <AlertTriangle size={17} className="mt-0.5 shrink-0 text-rec-400" />
        <div className="min-w-0 flex-1">
          {title && <div className="text-[13px] font-semibold text-rec-400">{title}</div>}
          <div className="selectable whitespace-pre-wrap break-words text-[13px] leading-relaxed text-paper/85">
            {message}
          </div>
          {details && (
            <details className="mt-2 text-xs text-paper/55">
              <summary className="cursor-pointer select-none hover:text-paper/80">{t("actions.viewDetails")}</summary>
              <pre className="selectable mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-black/35 p-3 font-mono text-[11.5px] leading-relaxed">
                {details}
              </pre>
            </details>
          )}
          {code && <div className="mt-1.5 font-mono text-[10.5px] uppercase tracking-wider text-rec-400/70">{code}</div>}
          {action && <div className="mt-3 flex flex-wrap gap-2">{action}</div>}
        </div>
      </div>
    </div>
  );
}

export function Notice({
  tone = "info",
  children,
  className,
}: {
  tone?: "info" | "warn" | "ok" | "neutral";
  children: ReactNode;
  className?: string;
}) {
  const styles = {
    info: "border-info-400/20 bg-info-400/[0.06] text-info-400",
    warn: "border-warn-400/25 bg-warn-400/[0.07] text-warn-400",
    ok: "border-ok-500/25 bg-ok-500/[0.07] text-ok-400",
    neutral: "border-white/[0.07] bg-white/[0.03] text-paper/70",
  }[tone];
  const Icon = tone === "warn" ? AlertTriangle : tone === "ok" ? Check : Info;
  return (
    <div className={cx("flex items-start gap-2.5 rounded-xl border px-3.5 py-3 text-[12.5px] leading-relaxed", styles, className)}>
      <Icon size={15} className="mt-0.5 shrink-0" />
      <div className="min-w-0 flex-1 text-paper/80">{children}</div>
    </div>
  );
}

export interface ToastItem {
  id: number;
  kind: "success" | "error" | "info";
  message: string;
}

export function ToastStack({ toasts, onDismiss }: { toasts: ToastItem[]; onDismiss: (id: number) => void }) {
  const { t } = useTranslation("common");
  return (
    <div className="pointer-events-none fixed bottom-5 right-5 z-[70] flex w-[min(380px,calc(100vw-40px))] flex-col gap-2.5">
      {toasts.map((toast) => (
        <div
          key={toast.id}
          className="pointer-events-auto flex items-start gap-3 rounded-xl border border-white/[0.1] bg-ink-800/95 px-4 py-3 shadow-[0_20px_50px_-15px_rgba(0,0,0,0.9)] backdrop-blur-md animate-toast-in"
        >
          <span className="mt-0.5 shrink-0">
            {toast.kind === "success" ? (
              <Check size={16} className="text-ok-400" />
            ) : toast.kind === "error" ? (
              <XCircle size={16} className="text-rec-400" />
            ) : (
              <Info size={16} className="text-info-400" />
            )}
          </span>
          <div className="min-w-0 flex-1 whitespace-pre-wrap break-words text-[13px] leading-relaxed text-paper/90">
            {toast.message}
          </div>
          <button
            type="button"
            onClick={() => onDismiss(toast.id)}
            className="shrink-0 rounded p-0.5 text-muted transition-colors hover:text-paper"
            aria-label={t("a11y.dismissNotification")}
          >
            <X size={14} />
          </button>
        </div>
      ))}
    </div>
  );
}

export function PageHeader({
  eyebrow,
  title,
  description,
  actions,
}: {
  eyebrow?: string;
  title: string;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
      <div className="min-w-0">
        {eyebrow && (
          <div className="mb-1 font-mono text-[10.5px] font-medium uppercase tracking-[0.2em] text-rec-400/90">
            {eyebrow}
          </div>
        )}
        <h1 className="font-display text-[28px] font-semibold leading-tight tracking-[-0.02em] text-paper">{title}</h1>
        {description && <p className="mt-1.5 max-w-2xl text-[13px] leading-relaxed text-muted">{description}</p>}
      </div>
      {actions && <div className="flex shrink-0 flex-wrap items-center gap-2">{actions}</div>}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  description,
  action,
  className,
}: {
  icon?: ReactNode;
  title: string;
  description?: string;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cx("flex flex-col items-center justify-center px-6 py-14 text-center", className)}>
      {icon && (
        <div className="mb-4 grid h-14 w-14 place-items-center rounded-2xl border border-white/[0.07] bg-white/[0.035] text-paper/50">
          {icon}
        </div>
      )}
      <div className="font-display text-[16px] font-semibold text-paper/90">{title}</div>
      {description && <p className="mt-1.5 max-w-md text-[13px] leading-relaxed text-muted">{description}</p>}
      {action && <div className="mt-5">{action}</div>}
    </div>
  );
}

export function Field({
  label,
  hint,
  children,
  className,
}: {
  label: ReactNode;
  hint?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cx("min-w-0", className)}>
      <div className="mb-2 text-[12.5px] font-medium text-paper/80">{label}</div>
      {children}
      {hint && <div className="mt-1.5 text-[11.5px] leading-relaxed text-muted">{hint}</div>}
    </div>
  );
}
