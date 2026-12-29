import { expect, test } from "@playwright/test";
import type { MediaInfo } from "../../src/lib/types";
import { buildBootstrap, makeRecording, openLibrary, setupMockApp } from "./support";

test("标题栏：拖动、双击最大化/还原与右上角窗口按钮", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  const titlebar = page.locator("header");
  await expect(titlebar).toBeVisible();
  await expect(titlebar.getByText("Live Recorder")).toBeVisible();

  const minimize = titlebar.getByRole("button", { name: "最小化" });
  const maximize = titlebar.getByRole("button", { name: "最大化" });
  const close = titlebar.getByRole("button", { name: "关闭" });
  await expect(minimize).toBeVisible();
  await expect(maximize).toBeVisible();
  await expect(close).toBeVisible();

  // The buttons sit flush against the top-right corner of the window.
  const bar = await titlebar.boundingBox();
  const closeBox = await close.boundingBox();
  expect(bar).not.toBeNull();
  expect(closeBox).not.toBeNull();
  expect(Math.round((closeBox?.x ?? 0) + (closeBox?.width ?? 0))).toBe(
    Math.round((bar?.x ?? 0) + (bar?.width ?? 0)),
  );
  expect(Math.round(closeBox?.y ?? -1)).toBe(Math.round(bar?.y ?? -2));

  const actions = () => page.evaluate(() => (window as any).__E2E_STATE__.windowActions as string[]);

  // Clicking a window button must not start a window drag.
  await minimize.click();
  await expect.poll(actions).toEqual(["minimize"]);

  // Pressing anywhere else on the title bar starts a drag.
  await titlebar.click({ position: { x: 240, y: 20 } });
  await expect.poll(actions).toEqual(["minimize", "start_dragging"]);

  // Double-clicking the title bar toggles maximize / restore.
  await titlebar.dblclick({ position: { x: 240, y: 20 } });
  const restore = titlebar.getByRole("button", { name: "向下还原" });
  await expect(restore).toBeVisible();
  await expect(titlebar.getByRole("button", { name: "最大化" })).toHaveCount(0);
  await expect
    .poll(actions)
    .toEqual(["minimize", "start_dragging", "start_dragging", "maximize"]);

  await restore.click();
  await expect(titlebar.getByRole("button", { name: "最大化" })).toBeVisible();
  await expect
    .poll(actions)
    .toEqual(["minimize", "start_dragging", "start_dragging", "maximize", "restore"]);

  await close.click();
  await expect
    .poll(actions)
    .toEqual(["minimize", "start_dragging", "start_dragging", "maximize", "restore", "close"]);
});

test("标题栏：所有页面共用，侧栏不再重复品牌区", async ({ page }) => {
  const baseUrl = "http://127.0.0.1:9";
  const recording = makeRecording(baseUrl, {
    id: "rec-titlebar",
    title: "标题栏测试素材",
    author: "Tester",
    startedAt: new Date().toISOString(),
    durationMs: 4000,
    sizeBytes: 4_000_000,
  });
  const mediaInfo: Record<string, MediaInfo> = {
    "rec-titlebar": {
      id: "rec-titlebar",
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
  };
  const bootstrap = buildBootstrap(baseUrl, [recording]);
  await setupMockApp(page, { bootstrap, mediaInfo });
  await page.goto("/");

  const titlebar = page.locator("header");
  await expect(titlebar).toBeVisible();
  // The brand now lives in the title bar only.
  await expect(page.locator("aside").getByText("Live Recorder")).toHaveCount(0);

  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
  await expect(titlebar).toBeVisible();
  await expect(titlebar.getByRole("button", { name: "关闭" })).toBeVisible();

  await openLibrary(page);
  await expect(titlebar).toBeVisible();
  await page.locator('article[data-recording-id="rec-titlebar"]').click({ button: "right" });
  const menu = page.getByRole("menu", { name: "录制操作" });
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "在剪辑台打开" }).click();
  await expect(page.getByRole("button", { name: "返回资料库" })).toBeVisible();
  await expect(titlebar).toBeVisible();
  await expect(titlebar.getByRole("button", { name: "最小化" })).toBeVisible();
});
