import { test, expect, type Page } from "@playwright/test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import type { Bootstrap, MediaInfo, Recording } from "../../src/lib/types";
import {
  VISUAL_DIR,
  buildBootstrap,
  dateLabel,
  emitEditorJob,
  makeRecording,
  openLibrary,
  prependLibraryRecording,
  prepareFixtures,
  sectionByLabel,
  setupMockApp,
  startMediaServer,
  type MediaEntry,
  type MediaFixtureServer,
} from "./support";

/**
 * Visual / E2E acceptance for the library page (menus, trimming, playback, grouping).
 *
 * Safety: this suite never launches the Tauri backend and never reads or writes
 * the user's app data, library database, thumbnails or recordings. It runs the
 * React frontend in a browser with a mocked Tauri IPC bridge and uses synthetic
 * media generated into a throwaway temp directory.
 */

const FIXTURE_DIR = fs.mkdtempSync(path.join(os.tmpdir(), "live-recorder-e2e-"));

const RECORDING_ASSETS: Record<string, { variant: string; hasThumb: boolean; hasMedia?: boolean }> = {
  "rec-hoshino-1": { variant: "v1", hasThumb: true },
  "rec-hoshino-2": { variant: "v2", hasThumb: true },
  "rec-hoshino-3": { variant: "v3", hasThumb: true },
  "rec-mika-1": { variant: "v4", hasThumb: true },
  "rec-mika-2": { variant: "v1", hasThumb: true },
  "rec-laoli-1": { variant: "v2", hasThumb: false },
  "rec-unknown-1": { variant: "v4", hasThumb: true, hasMedia: false },
};

/** Probe results returned by the mocked `editor_probe_source` command. */
const MEDIA_INFO: Record<string, MediaInfo> = {
  "rec-hoshino-2": {
    id: "rec-hoshino-2",
    durationMs: 4000,
    hasVideo: true,
    hasAudio: true,
    videoCodec: "h264",
    audioCodec: "aac",
    width: 640,
    height: 360,
    fps: 24,
    sampleRate: 48000,
    channels: 2,
  },
};

const mediaFiles = new Map<string, MediaEntry>();
const thumbFiles = new Map<string, string>();
let mediaServer: MediaFixtureServer | null = null;
let bootstrap: Bootstrap;

function prepareLocalFixtures() {
  prepareFixtures(FIXTURE_DIR);
  for (const [id, asset] of Object.entries(RECORDING_ASSETS)) {
    mediaFiles.set(id, {
      file: asset.hasMedia === false
        ? path.join(FIXTURE_DIR, "__missing__.mp4")
        : path.join(FIXTURE_DIR, `${asset.variant}.mp4`),
      contentType: "video/mp4",
    });
    if (asset.hasThumb) {
      thumbFiles.set(id, path.join(FIXTURE_DIR, `${asset.variant}.jpg`));
    }
  }
  // Exported/trimmed recordings produced by mocked editor jobs reuse a fixture file.
  mediaFiles.set("rec-trimmed", {
    file: path.join(FIXTURE_DIR, "v1.mp4"),
    contentType: "video/mp4",
  });
}

function buildLibrary(baseUrl: string): Recording[] {
  const now = new Date();
  const at = (daysAgo: number, hour: number, minute: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysAgo, hour, minute, 0).toISOString();

  return [
    makeRecording(baseUrl, {
      id: "rec-hoshino-1",
      title: "晚间歌回 · 第 13 期",
      author: "星野アイ",
      startedAt: at(0, 10, 30),
      durationMs: 3_725_000,
      sizeBytes: 1_482_000_000,
    }),
    makeRecording(baseUrl, {
      id: "rec-hoshino-2",
      title: "周末杂谈：新番与游戏",
      author: "星野アイ",
      startedAt: at(0, 8, 5),
      durationMs: 1_845_000,
      sizeBytes: 512_000_000,
      quality: "1080P",
    }),
    makeRecording(baseUrl, {
      id: "rec-hoshino-3",
      title: "晚间歌回 · 第 12 期",
      author: "星野アイ",
      startedAt: at(1, 21, 40),
      durationMs: 4_125_000,
      sizeBytes: 1_620_000_000,
    }),
    makeRecording(baseUrl, {
      id: "rec-mika-1",
      title: "游戏排位实录",
      author: "Mika",
      startedAt: at(0, 9, 15),
      durationMs: 7_830_000,
      sizeBytes: 2_310_000_000,
      quality: "1440P60",
    }),
    makeRecording(baseUrl, {
      id: "rec-mika-2",
      title: "深夜电台 · 点歌回",
      author: "Mika",
      startedAt: at(3, 23, 10),
      durationMs: 2_460_000,
      sizeBytes: 842_000_000,
      quality: "1080P",
    }),
    makeRecording(baseUrl, {
      id: "rec-laoli-1",
      title: "练歌片段（无缩略图）",
      author: "老李",
      startedAt: at(1, 15, 20),
      durationMs: 305_000,
      sizeBytes: 96_000_000,
      quality: "720P",
      hasThumb: false,
    }),
    makeRecording(baseUrl, {
      id: "rec-unknown-1",
      title: "未知主播测试片段",
      author: null,
      startedAt: at(0, 0, 5),
      durationMs: 128_000,
      sizeBytes: 42_000_000,
      quality: "720P",
    }),
  ];
}

async function openLibraryWithMock(page: Page) {
  await setupMockApp(page, { bootstrap, mediaInfo: MEDIA_INFO });
  await openLibrary(page);
}

test.beforeAll(async () => {
  prepareLocalFixtures();
  mediaServer = await startMediaServer({ media: mediaFiles, thumbs: thumbFiles });
  bootstrap = buildBootstrap(mediaServer.mediaBase, buildLibrary(mediaServer.mediaBase));
});

test.afterAll(async () => {
  if (mediaServer) await mediaServer.close();
  fs.rmSync(FIXTURE_DIR, { recursive: true, force: true });
});

test("资料库按主播/日期分组、搜索与 1 秒悬停预览", async ({ page }) => {
  await openLibraryWithMock(page);
  await page.setViewportSize({ width: 1360, height: 1040 });

  const sections = page.locator("section[aria-label]");
  await expect(sections).toHaveCount(4);
  expect(await sections.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")))).toEqual([
    "星野アイ",
    "Mika",
    "未知主播",
    "老李",
  ]);

  const cards = page.locator("article[data-recording-id]");
  await expect(cards).toHaveCount(7);

  // Cards should stay compact instead of the old 3-column large cards.
  const firstBox = await cards.first().boundingBox();
  expect(firstBox).not.toBeNull();
  expect(firstBox!.width).toBeGreaterThan(150);
  expect(firstBox!.width).toBeLessThan(240);
  expect(firstBox!.height).toBeLessThan(230);

  await page.screenshot({ path: path.join(VISUAL_DIR, "01-library-author.png") });

  // Hovering for less than 1s is debounced and must not start a preview.
  const previewCard = page.locator('article[data-recording-id="rec-hoshino-1"]');
  await previewCard.hover();
  await page.waitForTimeout(350);
  await page.mouse.move(4, 4);
  await page.waitForTimeout(1100);
  await expect(page.locator("article video")).toHaveCount(0);

  // Holding the pointer for more than 1s starts a muted looping preview.
  await previewCard.hover();
  await page.waitForTimeout(450);
  await expect(page.locator("article video")).toHaveCount(0);
  await expect(previewCard.locator("video")).toHaveCount(1, { timeout: 4000 });
  const previewVideo = previewCard.locator("video");
  await expect
    .poll(
      async () =>
        previewVideo.evaluate(
          (v: HTMLVideoElement) => v.muted && v.loop && v.playbackRate === 2 && !v.paused && v.currentTime > 0,
        ),
      { timeout: 8000 },
    )
    .toBe(true);
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(VISUAL_DIR, "02-author-hover-preview.png") });

  // Leaving the card stops and removes the preview.
  await page.mouse.move(4, 4);
  await expect(page.locator("article video")).toHaveCount(0);

  // Unsupported media falls back to the thumbnail and is not retried.
  const brokenCard = page.locator('article[data-recording-id="rec-unknown-1"]');
  await brokenCard.scrollIntoViewIfNeeded();
  await brokenCard.hover();
  await page.waitForTimeout(1800);
  await expect(brokenCard.locator("video")).toHaveCount(0);
  await expect(brokenCard.locator("img")).toBeVisible();
  await page.mouse.move(4, 4);
  await brokenCard.hover();
  await page.waitForTimeout(1400);
  await expect(brokenCard.locator("video")).toHaveCount(0);
  await page.mouse.move(4, 4);

  // Search works inside author grouping.
  const search = page.getByPlaceholder("搜索标题、主播、插件或来源网址");
  await search.fill("歌回");
  await expect(cards).toHaveCount(3);
  expect(await sections.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")))).toEqual([
    "星野アイ",
    "Mika",
  ]);
  await page.screenshot({ path: path.join(VISUAL_DIR, "03-library-search.png") });
  await page.getByRole("button", { name: "清除搜索" }).click();
  await expect(cards).toHaveCount(7);

  // Switch to date grouping.
  await page.getByRole("button", { name: "按日期", exact: true }).click();
  const today = dateLabel(0);
  const yesterday = dateLabel(1);
  const older = dateLabel(3);
  expect(await sections.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")))).toEqual([
    today,
    yesterday,
    older,
  ]);
  await expect(sectionByLabel(page, today)).toContainText("今天");
  await expect(sectionByLabel(page, yesterday)).toContainText("昨天");
  await expect(sectionByLabel(page, today).locator("article[data-recording-id]")).toHaveCount(4);
  await expect(sectionByLabel(page, yesterday).locator("article[data-recording-id]")).toHaveCount(2);
  await expect(sectionByLabel(page, older).locator("article[data-recording-id]")).toHaveCount(1);
  await page.screenshot({ path: path.join(VISUAL_DIR, "03-library-date.png") });

  // Collapsed group stays collapsed, but search temporarily forces it open.
  const todaySection = sectionByLabel(page, today);
  await todaySection.locator("button[aria-expanded]").click();
  await expect(todaySection.locator("article[data-recording-id]")).toHaveCount(0);
  await search.fill("歌回");
  await expect(todaySection.locator("article[data-recording-id]")).toHaveCount(1);
  await expect(sectionByLabel(page, yesterday).locator("article[data-recording-id]")).toHaveCount(1);
  await expect(sectionByLabel(page, older).locator("article[data-recording-id]")).toHaveCount(1);
  await expect(cards).toHaveCount(3);
  await page.getByRole("button", { name: "清除搜索" }).click();
  await expect(todaySection.locator("article[data-recording-id]")).toHaveCount(0);

  // Grouping mode is remembered across reloads.
  await page.reload();
  const navButton = page.locator("nav button").filter({ hasText: "资料库" });
  await expect(navButton).toBeVisible();
  await navButton.click();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
  await expect(page.getByRole("button", { name: "按日期", exact: true })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(await sections.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")))).toEqual([
    today,
    yesterday,
    older,
  ]);
  await expect(sectionByLabel(page, today).locator("article[data-recording-id]")).toHaveCount(4);
});

test("点击卡片进入播放页播放，右侧按主播分组列出全部录制并切换", async ({ page }) => {
  await openLibraryWithMock(page);

  await page.getByRole("button", { name: "播放 游戏排位实录" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "游戏排位实录" })).toBeVisible();
  await expect(page.getByRole("button", { name: "返回资料库" })).toBeVisible();

  const player = page.locator("video");
  await expect(player).toHaveCount(1);
  await expect
    .poll(
      async () =>
        player.evaluate(
          (v: HTMLVideoElement) =>
            v.currentSrc.includes("rec-mika-1") && !v.paused && v.currentTime > 0,
        ),
      { timeout: 10_000 },
    )
    .toBe(true);

  const sidebar = page.locator("aside").filter({ hasText: "全部录制" });
  await expect(sidebar).toHaveCount(1);
  await expect(sidebar).toContainText("7 个");
  expect(
    await sidebar
      .locator("[data-group-label]")
      .evaluateAll((els) => els.map((el) => el.getAttribute("data-group-label"))),
  ).toEqual(["星野アイ", "Mika", "未知主播", "老李"]);
  await expect(sidebar.locator("button[data-recording-id]")).toHaveCount(7);
  await expect(sidebar.locator('button[data-recording-id][data-current="true"]')).toHaveCount(1);
  await expect(sidebar.locator('button[data-recording-id][data-current="true"]')).toHaveAttribute(
    "data-recording-id",
    "rec-mika-1",
  );

  const videoBox = await player.boundingBox();
  const sidebarBox = await sidebar.boundingBox();
  expect(videoBox).not.toBeNull();
  expect(sidebarBox).not.toBeNull();
  expect(sidebarBox!.x).toBeGreaterThan(videoBox!.x + videoBox!.width - 2);
  expect(sidebarBox!.width).toBeGreaterThan(280);
  expect(sidebarBox!.width).toBeLessThan(340);
  const horizontalOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(horizontalOverflow).toBeLessThanOrEqual(0);

  await page.mouse.move(4, 4);
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(VISUAL_DIR, "04-playback.png") });

  // Switch playback from the right-hand list.
  await sidebar.locator('button[data-recording-id="rec-hoshino-2"]').click();
  await expect(page.getByRole("heading", { level: 1, name: "周末杂谈：新番与游戏" })).toBeVisible();
  await expect(sidebar.locator('button[data-recording-id="rec-hoshino-2"]')).toHaveAttribute(
    "data-current",
    "true",
  );
  await expect(sidebar.locator('button[data-recording-id][data-current="true"]')).toHaveCount(1);
  await expect
    .poll(
      async () =>
        player.evaluate(
          (v: HTMLVideoElement) =>
            v.currentSrc.includes("rec-hoshino-2") && !v.paused && v.currentTime > 0,
        ),
      { timeout: 10_000 },
    )
    .toBe(true);

  // Sidebar search and grouping switch share the page grouping mode.
  const sidebarSearch = sidebar.getByPlaceholder("搜索全部录制");
  await sidebarSearch.fill("未知主播");
  await expect(sidebar.locator("button[data-recording-id]")).toHaveCount(1);
  await expect(sidebar.locator("[data-group-label]")).toHaveCount(1);
  await sidebar.getByRole("button", { name: "清除搜索" }).click();
  await expect(sidebar.locator("button[data-recording-id]")).toHaveCount(7);

  const today = dateLabel(0);
  await sidebar.getByRole("button", { name: "按日期", exact: true }).click();
  expect(
    await sidebar
      .locator("[data-group-label]")
      .evaluateAll((els) => els.map((el) => el.getAttribute("data-group-label"))),
  ).toEqual([today, dateLabel(1), dateLabel(3)]);

  await page.getByRole("button", { name: "返回资料库" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
  await expect(page.getByRole("button", { name: "按日期", exact: true })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(await page.locator("section[aria-label]").evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")))).toEqual(
    [today, dateLabel(1), dateLabel(3)],
  );
});

test("卡片 ⋯ 菜单、右键菜单与删除当前播放项", async ({ page }) => {
  await openLibraryWithMock(page);

  const card = page.locator('article[data-recording-id="rec-hoshino-2"]');
  await card.hover();
  const moreButton = card.getByRole("button", { name: "更多操作" });
  await expect
    .poll(async () => moreButton.evaluate((el) => getComputedStyle(el.parentElement as HTMLElement).opacity))
    .toBe("1");
  await moreButton.click();

  const menu = page.getByRole("menu", { name: "录制操作" });
  await expect(menu).toBeVisible();
  const menuLabels = () =>
    menu.locator('[role="menuitem"]').evaluateAll((els) => els.map((el) => el.textContent?.trim()));
  expect(await menuLabels()).toEqual([
    "播放",
    "在剪辑台打开",
    "裁剪…",
    "导出音频…",
    "用系统默认播放器打开",
    "所在文件夹",
    "删除",
  ]);
  await page.screenshot({ path: path.join(VISUAL_DIR, "05-library-card-menu.png") });

  await menu.getByRole("menuitem", { name: "所在文件夹" }).click();
  await expect(menu).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__E2E_STATE__.revealed)).toEqual(["rec-hoshino-2"]);

  // The app-wide contextmenu handler suppresses the native menu everywhere except form fields.
  // Capture phase is required because the card handler stops propagation; sample afterwards.
  await page.evaluate(() => {
    const w = window as any;
    w.__ctxProbe = [] as Array<{ cardId: string | null; prevented: boolean | null }>;
    document.addEventListener(
      "contextmenu",
      (event) => {
        const target = event.target as HTMLElement | null;
        const entry = {
          cardId: target?.closest("article")?.getAttribute("data-recording-id") ?? null,
          prevented: null as boolean | null,
        };
        w.__ctxProbe.push(entry);
        window.setTimeout(() => {
          entry.prevented = event.defaultPrevented;
        }, 0);
      },
      true,
    );
  });

  // Right-click a card: custom menu opens, native menu is prevented, playback does not start.
  await card.click({ button: "right" });
  await expect(menu).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
  await expect
    .poll(() => page.evaluate(() => (window as any).__ctxProbe.at(-1)?.prevented))
    .toBe(true);
  expect(await page.evaluate(() => (window as any).__ctxProbe.at(-1)?.cardId)).toBe("rec-hoshino-2");

  // Right-click inside the search input: native menu allowed, no custom menu.
  const search = page.getByPlaceholder("搜索标题、主播、插件或来源网址");
  await search.click({ button: "right" });
  await expect
    .poll(() => page.evaluate(() => (window as any).__ctxProbe.at(-1)?.prevented))
    .toBe(false);
  expect(await page.evaluate(() => (window as any).__ctxProbe.at(-1)?.cardId)).toBeNull();
  await expect(menu).toHaveCount(0);

  // Right-click → 播放 enters the playback view.
  await card.click({ button: "right" });
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "播放", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "周末杂谈：新番与游戏" })).toBeVisible();
  await expect(page.getByRole("button", { name: "在剪辑台打开" })).toBeVisible();

  // Playback header ⋯ menu has no 播放 entry.
  await page.getByRole("button", { name: "更多操作" }).click();
  await expect(menu).toBeVisible();
  expect(await menuLabels()).toEqual([
    "在剪辑台打开",
    "裁剪…",
    "导出音频…",
    "用系统默认播放器打开",
    "所在文件夹",
    "删除",
  ]);
  await menu.getByRole("menuitem", { name: "用系统默认播放器打开" }).click();
  await expect(menu).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__E2E_STATE__.opened)).toEqual(["rec-hoshino-2"]);

  // Playback sidebar items have a context menu too, and right-clicking must not switch playback.
  const sidebar = page.locator("aside").filter({ hasText: "全部录制" });
  await sidebar.locator('button[data-recording-id="rec-hoshino-1"]').click({ button: "right" });
  await expect(menu).toBeVisible();
  expect(await menuLabels()).toEqual([
    "在剪辑台打开",
    "裁剪…",
    "导出音频…",
    "用系统默认播放器打开",
    "所在文件夹",
    "删除",
  ]);
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(page.getByRole("heading", { level: 1, name: "周末杂谈：新番与游戏" })).toBeVisible();

  // Delete the currently playing recording from the header ⋯ menu.
  await page.getByRole("button", { name: "更多操作" }).click();
  await menu.getByRole("menuitem", { name: "删除", exact: true }).click();
  await expect(page.getByRole("heading", { name: "删除录制文件？" })).toBeVisible();
  await page.getByRole("button", { name: "删除文件", exact: true }).click();

  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
  await expect(page.locator('article[data-recording-id="rec-hoshino-2"]')).toHaveCount(0);
  await expect(page.locator("article[data-recording-id]")).toHaveCount(6);
  await expect(sectionByLabel(page, "星野アイ").locator("article[data-recording-id]")).toHaveCount(2);
  expect(await page.evaluate(() => (window as any).__E2E_STATE__.deleted)).toEqual(["rec-hoshino-2"]);
});

test("从菜单裁剪 / 导出音频并通过 editor://job 完成", async ({ page }) => {
  await openLibraryWithMock(page);

  const menu = page.getByRole("menu", { name: "录制操作" });
  const card = page.locator('article[data-recording-id="rec-hoshino-2"]');
  await card.click({ button: "right" });
  await menu.getByRole("menuitem", { name: "裁剪…" }).click();

  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "裁剪 / 导出音频" })).toBeVisible();
  const endInput = dialog.getByLabel("终点（秒）");
  await expect(endInput).toBeEnabled();
  await expect(dialog.getByText("正在读取素材信息…")).toHaveCount(0);

  // Layout: the dialog stays inside the viewport, the preview keeps 16:9 inside the dialog,
  // and neither the dialog body nor the option columns show a scrollbar.
  const dialogBox = await dialog.boundingBox();
  const viewport = page.viewportSize();
  expect(dialogBox).not.toBeNull();
  expect(viewport).not.toBeNull();
  expect(dialogBox!.x).toBeGreaterThanOrEqual(0);
  expect(dialogBox!.y).toBeGreaterThanOrEqual(0);
  expect(dialogBox!.x + dialogBox!.width).toBeLessThanOrEqual(viewport!.width + 1);
  expect(dialogBox!.y + dialogBox!.height).toBeLessThanOrEqual(viewport!.height + 1);

  const preview = dialog.locator("[data-trim-preview]");
  const previewBox = await preview.boundingBox();
  expect(previewBox).not.toBeNull();
  expect(previewBox!.width).toBeGreaterThan(200);
  expect(previewBox!.height).toBeGreaterThan(100);
  expect(Math.abs(previewBox!.width / previewBox!.height - 16 / 9)).toBeLessThan(0.05);
  expect(previewBox!.x).toBeGreaterThanOrEqual(dialogBox!.x - 1);
  expect(previewBox!.y).toBeGreaterThanOrEqual(dialogBox!.y - 1);
  expect(previewBox!.x + previewBox!.width).toBeLessThanOrEqual(dialogBox!.x + dialogBox!.width + 1);
  expect(previewBox!.y + previewBox!.height).toBeLessThanOrEqual(dialogBox!.y + dialogBox!.height + 1);

  expect(await dialog.locator("[data-modal-body]").evaluate((el) => getComputedStyle(el).overflowY)).toBe("hidden");
  expect(await dialog.evaluate((el) => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(1);
  for (const column of [dialog.locator("[data-trim-options]"), dialog.locator("[data-trim-save]")]) {
    expect(await column.evaluate((el) => getComputedStyle(el).scrollbarWidth)).toBe("none");
    expect(await column.evaluate((el) => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(1);
  }

  // A shorter window shrinks the dialog and the preview together, still with no visible scrollbar.
  await page.setViewportSize({ width: 1360, height: 560 });
  await expect.poll(async () => (await preview.boundingBox())?.height ?? 0).toBeLessThan(previewBox!.height - 20);
  const shortDialogBox = await dialog.boundingBox();
  expect(shortDialogBox).not.toBeNull();
  expect(shortDialogBox!.y).toBeGreaterThanOrEqual(0);
  expect(shortDialogBox!.y + shortDialogBox!.height).toBeLessThanOrEqual(560 + 1);
  const shortPreviewBox = await preview.boundingBox();
  expect(shortPreviewBox).not.toBeNull();
  expect(shortPreviewBox!.height).toBeGreaterThan(80);
  expect(shortPreviewBox!.y + shortPreviewBox!.height).toBeLessThanOrEqual(
    shortDialogBox!.y + shortDialogBox!.height + 1,
  );
  expect(await dialog.locator("[data-modal-body]").evaluate((el) => getComputedStyle(el).overflowY)).toBe("hidden");
  for (const column of [dialog.locator("[data-trim-options]"), dialog.locator("[data-trim-save]")]) {
    expect(await column.evaluate((el) => getComputedStyle(el).scrollbarWidth)).toBe("none");
    expect(await column.evaluate((el) => getComputedStyle(el).overflowY)).toBe("auto");
  }
  await page.setViewportSize({ width: 1360, height: 860 });

  await endInput.fill("2");
  await expect(dialog).toContainText("00:02.000");
  await page.screenshot({ path: path.join(VISUAL_DIR, "06-library-trim-dialog.png") });

  const bootstrapCallsBefore = await page.evaluate(() => (window as any).__E2E_STATE__.bootstrapCalls);
  await dialog.getByRole("button", { name: "开始裁剪" }).click();

  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.trimRequests[0] ?? null))
    .toEqual({
      sourceId: "rec-hoshino-2",
      startMs: 0,
      endMs: 2000,
      outputKind: "video",
      audioFormat: null,
      mode: "precise",
      saveMode: "new",
      title: "周末杂谈：新番与游戏 剪辑",
    });

  const jobId = await page.evaluate(() => (window as any).__E2E_STATE__.jobs[0].id);
  await expect(dialog.getByRole("heading", { name: "正在导出" })).toBeVisible();
  await expect(dialog).toContainText("排队等待中");

  await emitEditorJob(page, jobId, {
    status: "running",
    progress: 0.5,
    speed: "1.5x",
    message: "正在重编码…",
  });
  await expect(dialog).toContainText("50%");
  await expect(dialog).toContainText("速度 1.5x");

  await prependLibraryRecording(
    page,
    makeRecording(mediaServer!.mediaBase, {
      id: "rec-trimmed",
      title: "周末杂谈：新番与游戏 剪辑",
      author: "星野アイ",
      startedAt: new Date().toISOString(),
      durationMs: 2000,
      sizeBytes: 4_000_000,
      quality: "1080P",
      hasThumb: false,
    }),
  );
  await emitEditorJob(page, jobId, {
    status: "succeeded",
    progress: 1,
    recordingId: "rec-trimmed",
    replaced: false,
    finishedAt: new Date().toISOString(),
  });

  await expect(dialog.getByRole("heading", { name: "导出完成" })).toBeVisible();
  await expect(dialog).toContainText("已导出并加入资料库");
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.bootstrapCalls))
    .toBeGreaterThan(bootstrapCallsBefore);
  // The refreshed bootstrap is applied before the new card is playable.
  await dialog.getByRole("button", { name: "播放成片" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "周末杂谈：新番与游戏 剪辑" })).toBeVisible();
  await expect(page.locator("video")).toHaveCount(1);
  await expect
    .poll(
      async () =>
        page.locator("video").evaluate((v: HTMLVideoElement) => v.currentSrc.includes("rec-trimmed") && !v.paused),
      { timeout: 10_000 },
    )
    .toBe(true);

  // Back to the library, then open the audio-only entry from the card menu.
  await page.getByRole("button", { name: "返回资料库" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();

  await page.locator('article[data-recording-id="rec-hoshino-2"]').click({ button: "right" });
  await menu.getByRole("menuitem", { name: "导出音频…" }).click();
  const audioDialog = page.getByRole("dialog");
  await expect(audioDialog.getByRole("heading", { name: "裁剪 / 导出音频" })).toBeVisible();
  await expect(audioDialog.getByRole("button", { name: "导出音频", exact: true })).toBeEnabled();
  // Audio-only output forces precise trimming (fast copy is not available).
  await expect(audioDialog.getByRole("button", { name: "快速无损" })).toBeDisabled();
  await audioDialog.getByLabel("终点（秒）").waitFor({ state: "visible" });
  await expect(audioDialog.getByLabel("终点（秒）")).toBeEnabled();
  await audioDialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});
