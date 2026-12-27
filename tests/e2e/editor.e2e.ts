import { test, expect, type Locator, type Page } from "@playwright/test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import type { Bootstrap, MediaInfo, Recording } from "../../src/lib/types";
import {
  VISUAL_DIR,
  buildBootstrap,
  emitEditorJob,
  makeRecording,
  openLibrary,
  prependLibraryRecording,
  prepareFixtures,
  setupMockApp,
  startMediaServer,
  type MediaEntry,
  type MediaFixtureServer,
} from "./support";

/**
 * Visual / E2E acceptance for the library editor (multi-track timeline, trimming,
 * export dialog).
 *
 * Safety: mocked Tauri IPC only. No Tauri backend, no app data, no real library.
 */

const FIXTURE_DIR = fs.mkdtempSync(path.join(os.tmpdir(), "live-recorder-editor-e2e-"));

interface EditorAsset {
  id: string;
  title: string;
  container: string;
  file: string;
  thumb?: string;
  durationMs: number;
  author: string | null;
}

const ASSETS: EditorAsset[] = [
  { id: "rec-video-a", title: "视频素材 A", container: "mp4", file: "v1.mp4", thumb: "v1.jpg", durationMs: 4000, author: "星野アイ" },
  { id: "rec-video-b", title: "视频素材 B", container: "mp4", file: "v2.mp4", thumb: "v2.jpg", durationMs: 4000, author: "星野アイ" },
  { id: "rec-mix", title: "带音轨的视频", container: "mp4", file: "mix.mp4", thumb: "mix.jpg", durationMs: 4000, author: "Mika" },
  { id: "rec-song", title: "纯音频歌曲", container: "m4a", file: "song.m4a", durationMs: 6000, author: "Mika" },
];

const MEDIA_INFO: Record<string, MediaInfo> = {
  "rec-video-a": {
    id: "rec-video-a",
    durationMs: 4000,
    hasVideo: true,
    hasAudio: false,
    videoCodec: "h264",
    audioCodec: null,
    width: 640,
    height: 360,
    fps: 24,
    sampleRate: null,
    channels: null,
  },
  "rec-video-b": {
    id: "rec-video-b",
    durationMs: 4000,
    hasVideo: true,
    hasAudio: false,
    videoCodec: "h264",
    audioCodec: null,
    width: 640,
    height: 360,
    fps: 24,
    sampleRate: null,
    channels: null,
  },
  "rec-mix": {
    id: "rec-mix",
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
  "rec-song": {
    id: "rec-song",
    durationMs: 6000,
    hasVideo: false,
    hasAudio: true,
    videoCodec: null,
    audioCodec: "aac",
    width: null,
    height: null,
    fps: null,
    sampleRate: 44100,
    channels: 2,
  },
};

const mediaFiles = new Map<string, MediaEntry>();
const thumbFiles = new Map<string, string>();
let mediaServer: MediaFixtureServer | null = null;
let bootstrap: Bootstrap;
let mediaBase = "";

function prepareLocalFixtures() {
  prepareFixtures(FIXTURE_DIR, { withMix: true, withAudio: true });
  const fileOf = (name: string) => path.join(FIXTURE_DIR, name);

  for (const asset of ASSETS) {
    mediaFiles.set(asset.id, {
      file: fileOf(asset.file),
      contentType: asset.container === "m4a" ? "audio/mp4" : "video/mp4",
    });
    if (asset.thumb) thumbFiles.set(asset.id, fileOf(asset.thumb));
  }
  // Recordings created by mocked export jobs reuse a fixture file for playback.
  for (const id of ["rec-export-1", "rec-export-2"]) {
    mediaFiles.set(id, { file: fileOf("v1.mp4"), contentType: "video/mp4" });
  }
}

function buildEditorLibrary(baseUrl: string): Recording[] {
  const now = new Date();
  const at = (daysAgo: number, hour: number, minute: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysAgo, hour, minute, 0).toISOString();
  const started = (asset: EditorAsset) => {
    const index = ASSETS.findIndex((item) => item.id === asset.id);
    return at(0, 10 - index, 0);
  };

  return ASSETS.map((asset) =>
    makeRecording(baseUrl, {
      id: asset.id,
      title: asset.title,
      author: asset.author,
      startedAt: started(asset),
      durationMs: asset.durationMs,
      sizeBytes: 5_000_000 + asset.durationMs * 1000,
      quality: "720P",
      container: asset.container,
      hasThumb: Boolean(asset.thumb),
    }),
  );
}

async function openEditorWithMock(page: Page) {
  await setupMockApp(page, { bootstrap, mediaInfo: MEDIA_INFO });
  await openLibrary(page);
}

async function enterEditorFromLibrary(page: Page, recordingId: string) {
  await page.locator(`article[data-recording-id="${recordingId}"]`).click({ button: "right" });
  const menu = page.getByRole("menu", { name: "录制操作" });
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "在剪辑台打开" }).click();
  await expect(page.getByRole("button", { name: "返回资料库" })).toBeVisible();
  await expect(page.locator("[data-clip-id]")).toHaveCount(1);
}

function blurActive(page: Page) {
  return page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur?.());
}

async function seekTo(page: Page, anchorRow: Locator, ms: number) {
  const box = await anchorRow.boundingBox();
  if (!box) throw new Error("timeline row is not visible");
  // Default zoom is 0.04 px/ms (40 px/s); the row's left edge is timeline 0.
  // Click the ruler above the first row (rows themselves are covered by clips).
  await page.mouse.click(box.x + ms * 0.04, box.y - 15);
}

async function clickClip(page: Page, clip: Locator) {
  const box = await clip.boundingBox();
  if (!box) throw new Error("clip is not visible");
  await page.mouse.click(box.x + box.width * 0.4, box.y + box.height / 2);
}

async function clipWidth(clip: Locator): Promise<number> {
  const box = await clip.boundingBox();
  return box?.width ?? 0;
}

function exportDialog(page: Page) {
  return page.getByRole("dialog");
}

test.beforeAll(async () => {
  prepareLocalFixtures();
  mediaServer = await startMediaServer({ media: mediaFiles, thumbs: thumbFiles });
  mediaBase = mediaServer.mediaBase;
  bootstrap = buildBootstrap(mediaBase, buildEditorLibrary(mediaBase));
});

test.afterAll(async () => {
  if (mediaServer) await mediaServer.close();
  fs.rmSync(FIXTURE_DIR, { recursive: true, force: true });
});

test("右键进入剪辑台：种子素材、追加、分割/撤销、复制到新轨道、拖动裁剪、静音/音量、预览层数与离开确认", async ({ page }) => {
  await openEditorWithMock(page);
  await enterEditorFromLibrary(page, "rec-video-a");

  // The editor is a standalone page: no sidebar navigation, and the back button sits top-left.
  await expect(page.locator("nav")).toHaveCount(0);
  const mainBox = await page.locator("main").boundingBox();
  expect(mainBox).not.toBeNull();
  expect(Math.round(mainBox!.width)).toBe(1360);
  const backButton = page.getByRole("button", { name: "返回资料库" });
  const backBox = await backButton.boundingBox();
  expect(backBox).not.toBeNull();
  expect(backBox!.x).toBeLessThan(80);
  expect(backBox!.y).toBeLessThan(80);

  const projectName = page.getByLabel("项目名称");
  await expect(projectName).toHaveValue("视频素材 A 剪辑");
  await expect(page.getByText("640×360 · 24fps", { exact: true })).toBeVisible();
  await expect(page.locator('[data-track-id][data-track-kind="video"]')).toHaveCount(1);
  await expect(page.locator('[data-track-id][data-track-kind="audio"]')).toHaveCount(1);
  await expect(page.locator("[data-track-header]").filter({ hasText: "V1" })).toHaveCount(1);
  await expect(page.locator("[data-track-header]").filter({ hasText: "A1" })).toHaveCount(1);
  await page.screenshot({ path: path.join(VISUAL_DIR, "07-editor-seeded.png") });

  // Append a second library recording from the media bin to the end of V1.
  await page.getByRole("button", { name: "添加 视频素材 B" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(2);
  await expect(page.getByText("2 片段 · 00:08.000")).toBeVisible();

  const v1Row = page.locator('[data-track-id][data-track-kind="video"]').nth(0);
  await expect
    .poll(async () => Math.round((await v1Row.locator("[data-clip-id]").nth(1).boundingBox())?.x ?? -1))
    .toBeGreaterThan(0);

  // Seek inside the first clip via the ruler, select it, split at the playhead.
  await seekTo(page, v1Row, 2000);
  await clickClip(page, v1Row.locator("[data-clip-id]").nth(0));
  const inspector = page.locator("aside").filter({ hasText: "检查器" });
  await expect(inspector.getByText("视频片段")).toBeVisible();
  await blurActive(page);
  await page.keyboard.press("s");
  await expect(page.locator("[data-clip-id]")).toHaveCount(3);
  const splitWidth = await clipWidth(v1Row.locator("[data-clip-id]").nth(0));
  expect(splitWidth).toBeGreaterThan(70);
  expect(splitWidth).toBeLessThan(90);

  // Undo / redo through the history buttons.
  await page.getByRole("button", { name: "撤销" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(2);
  await page.getByRole("button", { name: "重做" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(3);

  // Delete the right half of the split clip.
  await clickClip(page, v1Row.locator("[data-clip-id]").nth(1));
  await expect(inspector.getByText("视频片段")).toBeVisible();
  await page.getByRole("button", { name: "删除片段" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(2);

  // Duplicate the remaining second clip onto a new video track (V2 appears above V1).
  await clickClip(page, v1Row.locator("[data-clip-id]").nth(1));
  await page.getByRole("button", { name: "复制到新轨道" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(3);
  await expect(page.locator('[data-track-id][data-track-kind="video"]')).toHaveCount(2);
  await expect(page.locator("[data-track-header]").filter({ hasText: "V2" })).toHaveCount(1);

  // At 5s both stacked video clips are active: two layers in the preview.
  const v2Row = page.locator('[data-track-id][data-track-kind="video"]').nth(0);
  await seekTo(page, v2Row, 5000);
  await expect(page.getByText("2 层画面叠加")).toBeVisible();
  await expect(page.locator("video")).toHaveCount(2);
  await page.screenshot({ path: path.join(VISUAL_DIR, "08-editor-multitrack.png") });

  // Space toggles preview playback.
  await blurActive(page);
  await page.keyboard.press("Space");
  await expect(page.getByRole("button", { name: "暂停预览" })).toBeVisible();
  await expect
    .poll(
      async () =>
        page
          .locator("video")
          .first()
          .evaluate((v: HTMLVideoElement) => !v.paused && v.currentTime > 0),
      { timeout: 4000 },
    )
    .toBe(true);
  await page.keyboard.press("Space");
  await expect(page.getByRole("button", { name: "播放预览" })).toBeVisible();

  // Drag the right edge of the V2 clip from 8s to 7s (pointer x maps directly to timeline ms).
  const v2Clip = v2Row.locator("[data-clip-id]").first();
  const v2Box = await v2Clip.boundingBox();
  expect(v2Box).not.toBeNull();
  const trimY = v2Box!.y + v2Box!.height / 2;
  await page.mouse.move(v2Box!.x + v2Box!.width - 3, trimY);
  await page.mouse.down();
  await page.mouse.move(v2Box!.x + v2Box!.width - 40, trimY, { steps: 8 });
  await page.mouse.up();
  await expect.poll(() => clipWidth(v2Clip)).toBeCloseTo(120, 0);
  await expect(v2Row.getByText("00:03.000")).toBeVisible();
  await expect(inspector).toContainText("片段时长 00:03.000");
  await page.screenshot({ path: path.join(VISUAL_DIR, "09-editor-trimmed.png") });

  // Clip mute, volume and opacity through the inspector controls.
  await inspector.getByRole("button", { name: "静音片段" }).click();
  await expect(inspector.getByRole("button", { name: "取消片段静音" })).toBeVisible();
  await expect(inspector.getByText("静音", { exact: true })).toBeVisible();

  const volumeSlider = inspector.getByRole("slider", { name: "音量", exact: true });
  await volumeSlider.focus();
  await page.keyboard.press("Home");
  await expect(inspector.getByText("0%", { exact: true })).toBeVisible();
  await expect(v2Row.getByText("0%", { exact: true })).toBeVisible();
  await page.keyboard.press("End");
  await expect(inspector.getByText("200%", { exact: true })).toBeVisible();
  await expect(v2Row.getByText("0%", { exact: true })).toHaveCount(0);

  const opacitySlider = inspector.getByRole("slider", { name: "不透明度", exact: true });
  await opacitySlider.focus();
  await page.keyboard.press("ArrowLeft");
  await expect(v2Row.getByText("99%")).toBeVisible();

  // Precise end time edit in the inspector (00:06.000 on the timeline => 2s clip).
  const endField = inspector.getByLabel("终点");
  await endField.fill("00:06.000");
  await endField.press("Enter");
  await expect.poll(() => clipWidth(v2Clip)).toBeCloseTo(80, 0);
  await expect(inspector).toContainText("片段时长 00:02.000");

  // Track header mute toggle.
  await page.getByRole("button", { name: "静音 V1" }).click();
  await expect(page.getByRole("button", { name: "取消静音 V1" })).toBeVisible();

  // Leaving via the top-left back button asks for confirmation; no sidebar nav is involved.
  await backButton.click();
  await expect(page.getByRole("heading", { name: "放弃未保存的剪辑？" })).toBeVisible();
  await page.getByRole("button", { name: "继续编辑" }).click();
  await expect(page.getByRole("heading", { name: "放弃未保存的剪辑？" })).toHaveCount(0);
  await expect(backButton).toBeVisible();
  await expect(page.locator("nav")).toHaveCount(0);

  await backButton.click();
  await expect(page.getByRole("heading", { name: "放弃未保存的剪辑？" })).toBeVisible();
  await page.getByRole("button", { name: "放弃并离开" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
  // The sidebar comes back on regular pages.
  await expect(page.locator("nav button").filter({ hasText: "资料库" })).toBeVisible();
});

test("导出弹窗：替换资格、导出请求、进度/取消/重试、成功后刷新并播放成片", async ({ page }) => {
  await openEditorWithMock(page);
  await enterEditorFromLibrary(page, "rec-video-a");

  await page.getByRole("button", { name: "导出", exact: true }).click();
  let dialog = exportDialog(page);
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();
  await expect(dialog.getByPlaceholder("导出文件的名称")).toHaveValue("视频素材 A 剪辑");

  const resolution = dialog.getByLabel("分辨率");
  expect(
    await resolution.locator("option").evaluateAll((els) => els.map((el) => el.textContent?.trim())),
  ).toEqual(["项目画布 · 640×360", "1080p · 1920×1080", "720p · 1280×720"]);
  await expect(dialog.getByLabel("帧率")).toHaveValue("24");
  await expect(dialog.getByLabel("帧率").locator("option:checked")).toHaveText("24 fps（项目）");

  // Replace eligibility: a single video clip at timeline 0 on V1 with a video source.
  const replaceRadio = dialog.getByRole("radio", { name: /替换原录制/ });
  await expect(replaceRadio).toBeEnabled();
  await replaceRadio.check();
  await expect(dialog).toContainText("用成片覆盖「视频素材 A」");

  // Audio-only output cannot replace a video clip.
  await dialog.getByRole("button", { name: "仅音频" }).click();
  await expect(replaceRadio).toBeDisabled();
  await expect(dialog).toContainText(
    "仅当工程只有一个纯音频片段且从时间线 0 开始时才能替换原录制。",
  );
  await dialog.getByRole("button", { name: "视频 MP4" }).click();
  await expect(replaceRadio).toBeEnabled();

  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(exportDialog(page)).toHaveCount(0);

  // With two clips the project is no longer replace-eligible.
  await page.getByRole("button", { name: "添加 视频素材 B" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(2);

  await page.getByRole("button", { name: "导出", exact: true }).click();
  dialog = exportDialog(page);
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();
  await expect(dialog.getByRole("radio", { name: /替换原录制/ })).toBeDisabled();
  await expect(dialog).toContainText(
    "仅当工程只有一个片段、从时间线 0 开始且素材格式兼容时才能替换原录制。",
  );
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(exportDialog(page)).toHaveCount(0);

  // Remove the second clip again.
  const v1Row = page.locator('[data-track-id][data-track-kind="video"]').nth(0);
  await clickClip(page, v1Row.locator("[data-clip-id]").nth(1));
  await page.getByRole("button", { name: "删除片段" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(1);

  await page.getByRole("button", { name: "导出", exact: true }).click();
  dialog = exportDialog(page);
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();

  await dialog.getByPlaceholder("导出文件的名称").fill("成片 X");
  await dialog.getByLabel("分辨率").selectOption("720");
  await dialog.getByLabel("帧率").selectOption("30");
  await dialog.getByRole("button", { name: "开始导出" }).click();

  const bootstrapBefore = await page.evaluate(() => (window as any).__E2E_STATE__.bootstrapCalls);
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.exportRequests[0] ?? null))
    .toMatchObject({
      outputKind: "video",
      audioFormat: null,
      saveMode: "new",
      title: "成片 X",
      project: { name: "视频素材 A 剪辑", width: 1280, height: 720, fps: 30 },
    });

  const firstJobId = await page.evaluate(() => (window as any).__E2E_STATE__.jobs[0].id);
  await expect(dialog.getByRole("heading", { name: "正在导出" })).toBeVisible();
  await expect(dialog).toContainText("0%");
  await expect(dialog).toContainText("排队等待中，前面还有其他导出任务");

  await emitEditorJob(page, firstJobId, {
    status: "running",
    progress: 0.25,
    speed: "1.8x",
    message: "正在导出视频…",
  });
  await expect(dialog).toContainText("25%");
  await expect(dialog).toContainText("速度 1.8x");
  await expect(dialog).toContainText("正在导出视频…");
  await page.screenshot({ path: path.join(VISUAL_DIR, "10-editor-export-progress.png") });

  await dialog.getByRole("button", { name: "取消导出" }).click();
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.cancelledJobs))
    .toContain(firstJobId);

  await emitEditorJob(page, firstJobId, { status: "cancelled", message: null });
  await expect(dialog.getByRole("heading", { name: "导出未完成" })).toBeVisible();
  await expect(dialog).toContainText("已取消导出");
  await expect(dialog.getByRole("button", { name: "返回修改" })).toBeVisible();
  await expect(dialog.getByText("关闭", { exact: true })).toBeVisible();

  // Retry from the same form values.
  await dialog.getByRole("button", { name: "返回修改" }).click();
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();
  await expect(dialog.getByPlaceholder("导出文件的名称")).toHaveValue("成片 X");
  await dialog.getByRole("button", { name: "开始导出" }).click();
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.exportRequests.length))
    .toBe(2);
  const secondJobId = await page.evaluate(() => (window as any).__E2E_STATE__.jobs[0].id);
  expect(secondJobId).not.toBe(firstJobId);

  await prependLibraryRecording(
    page,
    makeRecording(mediaBase, {
      id: "rec-export-1",
      title: "成片 X",
      author: "星野アイ",
      startedAt: new Date().toISOString(),
      durationMs: 4000,
      sizeBytes: 6_000_000,
      quality: "720P",
      hasThumb: false,
    }),
  );
  await emitEditorJob(page, secondJobId, {
    status: "succeeded",
    progress: 1,
    recordingId: "rec-export-1",
    replaced: false,
    finishedAt: new Date().toISOString(),
  });

  await expect(dialog.getByRole("heading", { name: "导出完成" })).toBeVisible();
  await expect(dialog).toContainText("已导出并加入资料库");
  await expect(dialog.getByRole("button", { name: "返回资料库" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "继续编辑" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "播放成片" })).toBeVisible();
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.bootstrapCalls))
    .toBeGreaterThan(bootstrapBefore);
  await page.screenshot({ path: path.join(VISUAL_DIR, "11-editor-export-done.png") });

  await dialog.getByRole("button", { name: "播放成片" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "成片 X" })).toBeVisible();
  const player = page.locator("video");
  await expect(player).toHaveCount(1);
  await expect
    .poll(
      async () =>
        player.evaluate(
          (v: HTMLVideoElement) => v.currentSrc.includes("rec-export-1") && !v.paused && v.currentTime > 0,
        ),
      { timeout: 10_000 },
    )
    .toBe(true);
});

test("纯音频素材进入 A1 与音频导出 / 替换格式", async ({ page }) => {
  await openEditorWithMock(page);

  await page.getByRole("button", { name: "新建剪辑项目" }).click();
  await expect(page.getByRole("button", { name: "返回资料库" })).toBeVisible();
  await expect(page.locator("nav")).toHaveCount(0);
  const projectName = page.getByLabel("项目名称");
  await expect(projectName).toHaveValue("未命名剪辑");
  await expect(page.getByText("1920×1080 · 30fps", { exact: true })).toBeVisible();
  await expect(page.locator("[data-clip-id]")).toHaveCount(0);
  const exportButton = page.getByRole("button", { name: "导出", exact: true });
  await expect(exportButton).toBeDisabled();
  await expect(exportButton).toHaveAttribute("title", "时间线为空，先添加素材");

  // Audio-only sources land on A1; mixed video sources land on V1.
  await page.getByRole("button", { name: "添加 纯音频歌曲" }).click();
  const audioRow = page.locator('[data-track-id][data-track-kind="audio"]');
  const videoRow = page.locator('[data-track-id][data-track-kind="video"]');
  await expect(audioRow.locator("[data-clip-id]")).toHaveCount(1);
  await expect(videoRow.locator("[data-clip-id]")).toHaveCount(0);
  await expect.poll(() => clipWidth(audioRow.locator("[data-clip-id]").first())).toBeCloseTo(240, 0);

  await page.getByRole("button", { name: "添加 带音轨的视频" }).click();
  await expect(videoRow.locator("[data-clip-id]")).toHaveCount(1);
  await expect(page.locator("[data-clip-id]")).toHaveCount(2);
  await expect(exportButton).toBeEnabled();

  // Audio-only export as MP3 while two clips exist => replace is not available.
  await exportButton.click();
  const dialog = exportDialog(page);
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();
  await dialog.getByRole("button", { name: "仅音频" }).click();
  await expect(dialog.getByRole("button", { name: "M4A", exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "MP3", exact: true }).click();
  const replaceRadio = dialog.getByRole("radio", { name: /替换原录制/ });
  await expect(replaceRadio).toBeDisabled();
  await dialog.getByRole("button", { name: "开始导出" }).click();

  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.exportRequests[0] ?? null))
    .toMatchObject({
      outputKind: "audio",
      audioFormat: "mp3",
      saveMode: "new",
      title: "未命名剪辑",
      project: { name: "未命名剪辑", width: 1920, height: 1080, fps: 30 },
    });

  const firstJobId = await page.evaluate(() => (window as any).__E2E_STATE__.jobs[0].id);
  await expect(dialog.getByRole("heading", { name: "正在导出" })).toBeVisible();
  await emitEditorJob(page, firstJobId, {
    status: "succeeded",
    progress: 1,
    recordingId: "rec-export-2",
    replaced: false,
    finishedAt: new Date().toISOString(),
  });
  await expect(dialog.getByRole("heading", { name: "导出完成" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "继续编辑" })).toBeVisible();
  await dialog.getByRole("button", { name: "继续编辑" }).click();
  await expect(exportDialog(page)).toHaveCount(0);

  // Remove the V1 clip so a single audio-only clip at timeline 0 remains.
  await clickClip(page, videoRow.locator("[data-clip-id]").first());
  await page.getByRole("button", { name: "删除片段" }).click();
  await expect(page.locator("[data-clip-id]")).toHaveCount(1);
  await expect(videoRow.locator("[data-clip-id]")).toHaveCount(0);

  await exportButton.click();
  await expect(dialog.getByRole("heading", { name: "导出剪辑" })).toBeVisible();
  await dialog.getByRole("button", { name: "仅音频" }).click();
  await expect(replaceRadio).toBeEnabled();
  await replaceRadio.check();
  // Replace with audio-only output keeps the original container format (song is M4A).
  await expect(dialog).toContainText("M4A（保持原格式）");
  await dialog.getByRole("button", { name: "开始导出" }).click();

  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.exportRequests[1] ?? null))
    .toMatchObject({
      outputKind: "audio",
      audioFormat: "m4a",
      saveMode: "replace",
    });

  const secondJobId = await page.evaluate(() => (window as any).__E2E_STATE__.jobs[0].id);
  await emitEditorJob(page, secondJobId, {
    status: "succeeded",
    progress: 1,
    recordingId: "rec-song",
    replaced: true,
    finishedAt: new Date().toISOString(),
  });

  await expect(dialog.getByRole("heading", { name: "导出完成" })).toBeVisible();
  await expect(dialog).toContainText("已替换原录制");
  await expect(dialog.getByRole("button", { name: "继续编辑" })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "返回资料库" })).toBeVisible();
  const playOriginal = dialog.getByRole("button", { name: "播放原录制" });
  await expect(playOriginal).toBeVisible();

  // The replaced audio recording plays in the library's audio-only player.
  await playOriginal.click();
  await expect(page.getByRole("heading", { level: 1, name: "纯音频歌曲" })).toBeVisible();
  const audio = page.locator("audio");
  await expect(audio).toHaveCount(1);
  await expect
    .poll(
      async () =>
        audio.evaluate(
          (a: HTMLAudioElement) => a.currentSrc.includes("rec-song") && !a.paused && a.currentTime > 0,
        ),
      { timeout: 10_000 },
    )
    .toBe(true);
});

test("实时预览自适应且页面无滚动条", async ({ page }) => {
  await openEditorWithMock(page);
  await enterEditorFromLibrary(page, "rec-video-a");

  const main = page.locator("main");
  const preview = page.locator("[data-preview-stage]");
  const mainOverflow = () => main.evaluate((el) => el.scrollHeight - el.clientHeight);

  // Default 1360x860: the whole editor fits in the window and the preview is 16:9.
  await expect(page.locator("nav")).toHaveCount(0);
  expect(await mainOverflow()).toBeLessThanOrEqual(1);
  const previewBox = await preview.boundingBox();
  expect(previewBox).not.toBeNull();
  expect(previewBox!.width).toBeGreaterThan(200);
  expect(previewBox!.height).toBeGreaterThan(100);
  expect(Math.abs(previewBox!.width / previewBox!.height - 16 / 9)).toBeLessThan(0.05);
  await page.screenshot({ path: path.join(VISUAL_DIR, "12-editor-adaptive-preview.png") });

  // Shorter window: still no page scrollbar, the preview shrinks and the timeline stays visible.
  await page.setViewportSize({ width: 1360, height: 640 });
  await expect.poll(mainOverflow).toBeLessThanOrEqual(1);
  const shortPreview = await preview.boundingBox();
  expect(shortPreview).not.toBeNull();
  expect(shortPreview!.height).toBeGreaterThan(100);
  expect(shortPreview!.height).toBeLessThan(previewBox!.height);
  expect(Math.abs(shortPreview!.width / shortPreview!.height - 16 / 9)).toBeLessThan(0.05);
  expect(shortPreview!.y).toBeGreaterThanOrEqual(0);
  expect(shortPreview!.y + shortPreview!.height).toBeLessThanOrEqual(640);
  const trackRow = page.locator('[data-track-id][data-track-kind="video"]').first();
  const trackBox = await trackRow.boundingBox();
  expect(trackBox).not.toBeNull();
  expect(trackBox!.height).toBeGreaterThan(20);
  expect(trackBox!.y).toBeGreaterThan(0);
  expect(trackBox!.y + trackBox!.height).toBeLessThanOrEqual(640);

  // lg breakpoint (1100px wide): three narrower columns still fit inside the window.
  await page.setViewportSize({ width: 1100, height: 700 });
  await expect.poll(mainOverflow).toBeLessThanOrEqual(1);
  const lgPreview = await preview.boundingBox();
  expect(lgPreview).not.toBeNull();
  expect(lgPreview!.width).toBeGreaterThan(150);
  expect(lgPreview!.height).toBeGreaterThan(80);
  expect(Math.abs(lgPreview!.width / lgPreview!.height - 16 / 9)).toBeLessThan(0.05);
  expect(lgPreview!.x + lgPreview!.width).toBeLessThanOrEqual(1100);
  expect(lgPreview!.y + lgPreview!.height).toBeLessThanOrEqual(700);
  await page.screenshot({ path: path.join(VISUAL_DIR, "13-editor-adaptive-lg.png") });
});

test("剪辑台布局与时间线滚轮交互", async ({ page }) => {
  await openEditorWithMock(page);
  await enterEditorFromLibrary(page, "rec-video-a");

  // Media bin sits above the inspector in the left column; the preview/timeline column is on the right.
  const mediaBin = page.locator("aside").filter({ hasText: "素材箱" });
  const inspector = page.locator("aside").filter({ hasText: "检查器" });
  const scroll = page.locator("[data-timeline-scroll]");
  const mediaBox = await mediaBin.boundingBox();
  const inspectorBox = await inspector.boundingBox();
  const scrollBox = await scroll.boundingBox();
  expect(mediaBox).not.toBeNull();
  expect(inspectorBox).not.toBeNull();
  expect(scrollBox).not.toBeNull();
  expect(Math.abs(mediaBox!.x - inspectorBox!.x)).toBeLessThanOrEqual(1);
  expect(inspectorBox!.y).toBeGreaterThanOrEqual(mediaBox!.y + mediaBox!.height - 1);
  expect(mediaBox!.width).toBeLessThan(360);
  expect(mediaBox!.x + mediaBox!.width).toBeLessThanOrEqual(scrollBox!.x + 1);
  expect(inspectorBox!.x + inspectorBox!.width).toBeLessThanOrEqual(scrollBox!.x + 1);
  await page.screenshot({ path: path.join(VISUAL_DIR, "14-editor-layout.png") });

  // Trim handles: both clip edges show a resize cursor, dragging the head trims the start,
  // dragging the tail trims the end (pointer x maps directly to timeline ms at 0.04 px/ms).
  const row = page.locator('[data-track-id][data-track-kind="video"]').nth(0);
  const clip = page.locator("[data-clip-id]").first();
  expect(
    await clip.locator('[data-trim-handle="start"]').evaluate((el) => getComputedStyle(el).cursor),
  ).toBe("ew-resize");
  expect(
    await clip.locator('[data-trim-handle="end"]').evaluate((el) => getComputedStyle(el).cursor),
  ).toBe("ew-resize");
  const rowBox = await row.boundingBox();
  const clipBox = await clip.boundingBox();
  expect(rowBox).not.toBeNull();
  expect(clipBox).not.toBeNull();
  const clipY = clipBox!.y + clipBox!.height / 2;
  await page.mouse.move(clipBox!.x + 5, clipY);
  await page.mouse.down();
  await page.mouse.move(rowBox!.x + 40, clipY, { steps: 6 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await clip.boundingBox())?.width ?? 0)).toBe(120);
  const afterHeadTrim = await clip.boundingBox();
  expect(Math.abs(afterHeadTrim!.x - clipBox!.x - 40)).toBeLessThanOrEqual(2);

  await page.mouse.move(afterHeadTrim!.x + afterHeadTrim!.width - 5, clipY);
  await page.mouse.down();
  await page.mouse.move(rowBox!.x + 120, clipY, { steps: 6 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await clip.boundingBox())?.width ?? 0)).toBe(80);

  // Alt+wheel zooms the timeline; the px/s readout grows and content overflows horizontally.
  const zoomLabel = page.getByText(/^\d+ px\/s$/);
  await expect(zoomLabel).toHaveText("40 px/s");
  const cursorX = scrollBox!.x + 250;
  const scrollPoint = { x: cursorX, y: scrollBox!.y + scrollBox!.height / 2 };
  const timeUnderCursor = (clientX: number) =>
    page.evaluate((x) => {
      const ruler = document.querySelector("[data-timeline-ruler]") as HTMLElement | null;
      if (!ruler) return -1;
      const rect = ruler.getBoundingClientRect();
      // contentMs = max(projectDuration + 4s tail, 15s) = 15s for this 3s project.
      const pxPerMs = rect.width / 15000;
      return (x - rect.left) / pxPerMs;
    }, clientX);

  await page.mouse.move(scrollPoint.x, scrollPoint.y);
  await page.keyboard.down("Alt");
  for (let i = 0; i < 8; i += 1) {
    await page.mouse.wheel(0, -100);
  }
  await page.keyboard.up("Alt");
  await expect
    .poll(async () => Number((await zoomLabel.textContent())?.replace(" px/s", "") ?? "0"))
    .toBeGreaterThan(90);
  const zoomed = await scroll.evaluate((el) => ({
    scrollWidth: el.scrollWidth,
    clientWidth: el.clientWidth,
  }));
  expect(zoomed.scrollWidth).toBeGreaterThan(zoomed.clientWidth);
  await page.screenshot({ path: path.join(VISUAL_DIR, "15-editor-timeline-zoom.png") });

  // Further zooming keeps the time under the cursor anchored in place.
  const timeBeforeZoom = await timeUnderCursor(cursorX);
  await page.keyboard.down("Alt");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Alt");
  await expect
    .poll(async () => Number((await zoomLabel.textContent())?.replace(" px/s", "") ?? "0"))
    .toBeGreaterThan(150);
  const timeAfterZoom = await timeUnderCursor(cursorX);
  expect(Math.abs(timeAfterZoom - timeBeforeZoom)).toBeLessThanOrEqual(40);

  // Shift+wheel scrolls horizontally in both directions.
  const beforeShift = await scroll.evaluate((el) => el.scrollLeft);
  await page.keyboard.down("Shift");
  await page.mouse.wheel(0, 160);
  await page.keyboard.up("Shift");
  await expect.poll(() => scroll.evaluate((el) => el.scrollLeft)).toBeGreaterThan(beforeShift);
  const afterForward = await scroll.evaluate((el) => el.scrollLeft);
  await page.keyboard.down("Shift");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Shift");
  await expect.poll(() => scroll.evaluate((el) => el.scrollLeft)).toBeLessThan(afterForward);

  // Deselect the trimmed clip so the inspector shows the track/project controls again.
  await page.keyboard.press("Escape");
  await expect(inspector).toContainText("未选中片段");

  // Add enough tracks for vertical overflow: the track area scrolls but shows no vertical scrollbar.
  const addVideoTrack = inspector.getByRole("button", { name: "添加视频轨" });
  for (let i = 0; i < 5; i += 1) {
    await addVideoTrack.click();
  }
  await expect(page.locator('[data-track-id][data-track-kind="video"]')).toHaveCount(6);
  await expect
    .poll(() => scroll.evaluate((el) => el.scrollHeight - el.clientHeight))
    .toBeGreaterThan(50);
  const metrics = await scroll.evaluate((el) => ({
    verticalBarWidth: el.offsetWidth - el.clientWidth,
    scrollTop: el.scrollTop,
  }));
  expect(metrics.verticalBarWidth).toBeLessThanOrEqual(1);

  await page.mouse.move(scrollPoint.x, scrollPoint.y);
  await page.mouse.wheel(0, 240);
  await expect.poll(() => scroll.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
  await page.screenshot({ path: path.join(VISUAL_DIR, "16-editor-timeline-scrolled.png") });
});
