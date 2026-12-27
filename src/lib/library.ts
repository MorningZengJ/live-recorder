import type { Recording } from "./types";

export type GroupMode = "author" | "date";

export interface RecordingGroup {
  key: string;
  label: string;
  items: Recording[];
  latestAt: number;
  totalDurationMs: number;
  totalSizeBytes: number;
}

export const UNKNOWN_AUTHOR = "未知主播";
export const UNKNOWN_DATE_LABEL = "未知日期";

function parseTime(iso?: string | null): number | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isFinite(t) ? t : null;
}

/** Recording timestamp; prefers startedAt, falls back to createdAt. */
export function recordingTimestamp(rec: Recording): number | null {
  return parseTime(rec.startedAt) ?? parseTime(rec.createdAt);
}

function localDateKey(d: Date): string {
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${d.getFullYear()}-${month}-${day}`;
}

function dateLabel(d: Date): string {
  return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日`;
}

/** Returns "今天" / "昨天" for a date-group key, otherwise null. */
export function dateGroupHint(key: string, now: Date = new Date()): string | null {
  if (!key.startsWith("date:")) return null;
  const keyDate = key.slice("date:".length);
  if (keyDate === localDateKey(now)) return "今天";
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (keyDate === localDateKey(yesterday)) return "昨天";
  return null;
}

export function filterRecordings(recordings: Recording[], query: string): Recording[] {
  const q = query.trim().toLowerCase();
  if (!q) return recordings;
  return recordings.filter(
    (r) =>
      r.title.toLowerCase().includes(q) ||
      (r.author ?? "").toLowerCase().includes(q) ||
      r.pluginName.toLowerCase().includes(q) ||
      r.sourceUrl.toLowerCase().includes(q),
  );
}

interface Bucket {
  key: string;
  label: string;
  entries: Array<{ rec: Recording; ts: number | null }>;
}

export function groupRecordings(recordings: Recording[], mode: GroupMode): RecordingGroup[] {
  const buckets = new Map<string, Bucket>();

  for (const rec of recordings) {
    const ts = recordingTimestamp(rec);
    let key: string;
    let label: string;

    if (mode === "author") {
      const author = (rec.author ?? "").trim();
      label = author || UNKNOWN_AUTHOR;
      key = `author:${label}`;
    } else if (ts === null) {
      key = "date:unknown";
      label = UNKNOWN_DATE_LABEL;
    } else {
      const d = new Date(ts);
      key = `date:${localDateKey(d)}`;
      label = dateLabel(d);
    }

    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = { key, label, entries: [] };
      buckets.set(key, bucket);
    }
    bucket.entries.push({ rec, ts });
  }

  const groups: RecordingGroup[] = [...buckets.values()].map((bucket) => {
    const entries = bucket.entries.slice().sort((a, b) => {
      if (a.ts === null && b.ts === null) return 0;
      if (a.ts === null) return 1;
      if (b.ts === null) return -1;
      return b.ts - a.ts;
    });
    let latestAt = 0;
    for (const entry of entries) {
      if (entry.ts !== null && entry.ts > latestAt) latestAt = entry.ts;
    }
    return {
      key: bucket.key,
      label: bucket.label,
      items: entries.map((entry) => entry.rec),
      latestAt,
      totalDurationMs: entries.reduce((sum, entry) => sum + Math.max(0, entry.rec.durationMs), 0),
      totalSizeBytes: entries.reduce((sum, entry) => sum + Math.max(0, entry.rec.sizeBytes), 0),
    };
  });

  groups.sort((a, b) => {
    if (b.latestAt !== a.latestAt) return b.latestAt - a.latestAt;
    return a.label.localeCompare(b.label, "zh-CN");
  });

  return groups;
}
