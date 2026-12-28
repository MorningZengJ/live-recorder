import { beforeAll, describe, expect, it } from "vitest";
import i18n from "../i18n";
import type { Recording } from "./types";
import {
  dateGroupHint,
  filterRecordings,
  groupRecordings,
  recordingTimestamp,
} from "./library";

const UNKNOWN_AUTHOR = "未知主播";
const UNKNOWN_DATE_LABEL = "未知日期";

beforeAll(async () => {
  await i18n.changeLanguage("zh-CN");
});

function makeRecording(id: string, overrides: Partial<Recording> = {}): Recording {
  return {
    id,
    title: `录制 ${id}`,
    author: "主播A",
    sourceUrl: "https://example.com/live",
    pluginId: "com.example.demo",
    pluginName: "Demo Live",
    pluginVersion: "1.0.0",
    qualityLabel: "1080P",
    outputPath: `C:/tmp/${id}.mp4`,
    container: "mp4",
    durationMs: 60_000,
    sizeBytes: 1_000_000,
    startedAt: "2026-12-27T10:00:00.000Z",
    endedAt: "2026-12-27T10:01:00.000Z",
    status: "completed",
    createdAt: "2026-12-27T10:01:00.000Z",
    ...overrides,
  };
}

/** ISO string for a local wall-clock time, keeping date grouping timezone-stable in tests. */
function localIso(year: number, month: number, day: number, hour = 10, minute = 0): string {
  return new Date(year, month - 1, day, hour, minute, 0).toISOString();
}

describe("groupRecordings by author", () => {
  it("groups, trims names, buckets missing authors and sorts groups and items", () => {
    const a1 = makeRecording("a1", {
      author: "Alice",
      startedAt: localIso(2026, 12, 25, 10),
      durationMs: 10_000,
    });
    const a2 = makeRecording("a2", {
      author: " Alice ",
      startedAt: localIso(2026, 12, 26, 10),
      durationMs: 20_000,
    });
    const b1 = makeRecording("b1", {
      author: "Bob",
      startedAt: localIso(2026, 12, 27, 9),
      durationMs: 30_000,
    });
    const u1 = makeRecording("u1", { author: null, startedAt: localIso(2026, 12, 24, 10) });
    const u2 = makeRecording("u2", { author: "   ", startedAt: localIso(2026, 12, 24, 11) });

    const groups = groupRecordings([a1, u1, b1, a2, u2], "author");

    expect(groups.map((g) => g.label)).toEqual(["Bob", "Alice", UNKNOWN_AUTHOR]);
    expect(groups[0].items.map((r) => r.id)).toEqual(["b1"]);
    expect(groups[1].items.map((r) => r.id)).toEqual(["a2", "a1"]);
    expect(groups[1].totalDurationMs).toBe(30_000);
    expect(groups[1].totalSizeBytes).toBe(2_000_000);
    expect(groups[2].items.map((r) => r.id)).toEqual(["u2", "u1"]);
    expect(groups.every((g) => g.key.startsWith("author:"))).toBe(true);
  });
});

describe("groupRecordings by date", () => {
  it("groups by local calendar day, falls back to createdAt and handles invalid timestamps", () => {
    const d27a = makeRecording("d27a", { startedAt: localIso(2026, 12, 27, 9) });
    const d27b = makeRecording("d27b", { startedAt: localIso(2026, 12, 27, 23) });
    const d26a = makeRecording("d26a", { startedAt: localIso(2026, 12, 26, 12) });
    const d26b = makeRecording("d26b", {
      startedAt: "not-a-date",
      createdAt: localIso(2026, 12, 26, 8),
    });
    const unknown = makeRecording("unknown", { startedAt: "", createdAt: "also-bad" });

    const groups = groupRecordings([d27a, unknown, d26a, d27b, d26b], "date");

    expect(groups.map((g) => g.label)).toEqual([
      "2026年12月27日",
      "2026年12月26日",
      UNKNOWN_DATE_LABEL,
    ]);
    expect(groups.map((g) => g.key)).toEqual([
      "date:2026-12-27",
      "date:2026-12-26",
      "date:unknown",
    ]);
    expect(groups[0].items.map((r) => r.id)).toEqual(["d27b", "d27a"]);
    expect(groups[1].items.map((r) => r.id)).toEqual(["d26a", "d26b"]);
    expect(groups[2].items.map((r) => r.id)).toEqual(["unknown"]);
  });

  it("labels today and yesterday keys", () => {
    const now = new Date(2026, 11, 27, 15, 30);
    const today = groupRecordings(
      [makeRecording("today", { startedAt: localIso(2026, 12, 27, 9) })],
      "date",
    )[0];
    const yesterday = groupRecordings(
      [makeRecording("yesterday", { startedAt: localIso(2026, 12, 26, 23) })],
      "date",
    )[0];
    const older = groupRecordings(
      [makeRecording("older", { startedAt: localIso(2026, 12, 20, 10) })],
      "date",
    )[0];

    expect(dateGroupHint(today.key, now)).toBe("今天");
    expect(dateGroupHint(yesterday.key, now)).toBe("昨天");
    expect(dateGroupHint(older.key, now)).toBeNull();
    expect(dateGroupHint("author:Alice", now)).toBeNull();
  });

  it("prefers startedAt and falls back to createdAt for timestamps", () => {
    const started = localIso(2026, 12, 27, 9);
    expect(recordingTimestamp(makeRecording("a", { startedAt: started }))).toBe(Date.parse(started));
    expect(
      recordingTimestamp(
        makeRecording("b", { startedAt: "bad", createdAt: localIso(2026, 12, 26, 8) }),
      ),
    ).toBe(Date.parse(localIso(2026, 12, 26, 8)));
    expect(recordingTimestamp(makeRecording("c", { startedAt: "", createdAt: "" }))).toBeNull();
  });
});

describe("filterRecordings", () => {
  const items = [
    makeRecording("1", {
      title: "晚间新闻直播",
      author: "主播小美",
      pluginName: "Demo Live",
      sourceUrl: "https://Example.com/Channel/ABC",
    }),
    makeRecording("2", {
      title: "Game Replay",
      author: "Bob",
      pluginName: "Other Plugin",
      sourceUrl: "https://example.org/watch/2",
    }),
  ];

  it("returns everything for blank queries", () => {
    expect(filterRecordings(items, "")).toHaveLength(2);
    expect(filterRecordings(items, "   ")).toHaveLength(2);
  });

  it("matches title, author, plugin name and source URL case-insensitively", () => {
    expect(filterRecordings(items, "新闻").map((r) => r.id)).toEqual(["1"]);
    expect(filterRecordings(items, "GAME").map((r) => r.id)).toEqual(["2"]);
    expect(filterRecordings(items, "小美").map((r) => r.id)).toEqual(["1"]);
    expect(filterRecordings(items, "demo live").map((r) => r.id)).toEqual(["1"]);
    expect(filterRecordings(items, "example.COM/channel").map((r) => r.id)).toEqual(["1"]);
    expect(filterRecordings(items, "不存在的关键词")).toEqual([]);
  });
});
