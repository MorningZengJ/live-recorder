import i18n from "../i18n";
import type { SessionStatus } from "./types";

export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "00:00";
  const totalSeconds = Math.floor(ms / 1000);
  const h = Math.floor(totalSeconds / 3600);
  const m = Math.floor((totalSeconds % 3600) / 60);
  const s = totalSeconds % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

export function formatLongDuration(ms: number): string {
  const totalSeconds = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSeconds / 3600);
  const m = Math.floor((totalSeconds % 3600) / 60);
  const s = totalSeconds % 60;
  if (h > 0) return i18n.t("common:time.hoursMinutes", { hours: h, minutes: m });
  if (m > 0) return i18n.t("common:time.minutesSeconds", { minutes: m, seconds: s });
  return i18n.t("common:time.seconds", { seconds: s });
}

export function formatBytes(bytes: number, digits = 1): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  const value = bytes / Math.pow(1024, idx);
  return `${value.toFixed(idx === 0 ? 0 : digits)} ${units[idx]}`;
}

export function formatCompactNumber(value: number, locale: string = i18n.language): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  return new Intl.NumberFormat(locale, {
    notation: "compact",
    maximumFractionDigits: 1,
  }).format(value);
}

export function formatDateTime(iso?: string | null, locale: string = i18n.language): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return new Intl.DateTimeFormat(locale, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(d);
}

export function formatRelative(iso?: string | null, locale: string = i18n.language): string {
  if (!iso) return "";
  const d = new Date(iso).getTime();
  if (Number.isNaN(d)) return "";
  const diff = Date.now() - d;
  if (diff < 60_000) return i18n.t("common:time.justNow");
  if (diff < 3_600_000) return i18n.t("common:time.minutesAgo", { count: Math.floor(diff / 60_000) });
  if (diff < 86_400_000) return i18n.t("common:time.hoursAgo", { count: Math.floor(diff / 3_600_000) });
  if (diff < 30 * 86_400_000) return i18n.t("common:time.daysAgo", { count: Math.floor(diff / 86_400_000) });
  return formatDateTime(iso, locale).slice(0, 10);
}

export function isActiveStatus(status: SessionStatus): boolean {
  return (
    status === "starting" ||
    status === "recording" ||
    status === "reconnecting" ||
    status === "waiting" ||
    status === "finalizing"
  );
}

export function isRecordingStatus(status: SessionStatus): boolean {
  return (
    status === "starting" ||
    status === "recording" ||
    status === "reconnecting" ||
    status === "waiting"
  );
}

const pad = (n: number) => String(n).padStart(2, "0");

export function renderTemplatePreview(template: string): string {
  const d = new Date();
  const date = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}`;
  const time = `${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
  return template
    .replaceAll("{date}", date)
    .replaceAll("{time}", time)
    .replaceAll("{datetime}", `${date}-${time}`)
    .replaceAll("{title}", i18n.t("common:templatePreview.title"))
    .replaceAll("{author}", i18n.t("common:templatePreview.author"))
    .replaceAll("{quality}", "1080P")
    .replaceAll("{plugin}", "Demo Live");
}

export function pluginSourceLabel(kind: string): string {
  switch (kind) {
    case "store":
      return i18n.t("common:pluginSource.store");
    case "local":
      return i18n.t("common:pluginSource.local");
    case "linked":
      return i18n.t("common:pluginSource.linked");
    default:
      return kind || i18n.t("common:pluginSource.unknown");
  }
}
