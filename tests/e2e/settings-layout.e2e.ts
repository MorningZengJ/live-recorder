import { expect, test } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";

test("设置页：左侧全局导航替换为设置分类栏，可切换分类并返回", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "关注" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "关注" })).toBeVisible();

  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
  await expect(page.getByRole("button", { name: "返回" })).toBeVisible();
  await expect(page.locator("nav button").filter({ hasText: "资料库" })).toHaveCount(0);

  const sections = page.getByRole("navigation", { name: "设置分类" });
  const sectionButtons = sections.getByRole("button");
  await expect(sectionButtons).toHaveCount(6);
  // Order: General, Network & proxy, Plugins, Recording, Engine, About.
  await expect(sectionButtons.nth(2)).toContainText("插件");
  await expect(sectionButtons.nth(5)).toContainText("关于");

  await sections.getByRole("button", { name: "录制" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "录制" })).toBeVisible();
  await expect(page.getByLabel("复播等待时间")).toBeVisible();
  await expect(page.getByLabel("显示语言")).toHaveCount(0);

  await sections.getByRole("button", { name: "引擎" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "引擎" })).toBeVisible();
  await expect(page.getByText("录制引擎 · ffmpeg")).toBeVisible();

  await sections.getByRole("button", { name: "关于" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "关于" })).toBeVisible();
  await expect(page.getByText("应用更新", { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { level: 2, name: "关于" })).toBeVisible();

  await sections.getByRole("button", { name: "插件" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "插件" })).toBeVisible();

  await page.getByRole("button", { name: "返回" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "关注" })).toBeVisible();
});

test("设置页：修改设置自动保存，无保存按钮", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await expect(page.getByRole("button", { name: "保存更改" })).toHaveCount(0);
  const sections = page.getByRole("navigation", { name: "设置分类" });
  await sections.getByRole("button", { name: "录制" }).click();
  const outputDirInput = page.locator("main input").first();
  await expect(outputDirInput).toHaveValue("C:/lr-e2e-temp/output");
  await outputDirInput.fill("C:/lr-e2e-temp/output-2");
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.settings.outputDir))
    .toBe("C:/lr-e2e-temp/output-2");

  // Discrete controls (toggles) save without waiting for the text debounce.
  await sections.getByRole("button", { name: "通用" }).click();
  await page.getByRole("switch", { name: "关闭窗口时最小化到托盘" }).click();
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.settings.closeToTray))
    .toBe(false);
});

test("设置页：ffmpeg 缺失提示与侧栏引擎卡片直达引擎分类", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.ffmpeg = {
    ...bootstrap.ffmpeg,
    available: false,
    ffmpegPath: null,
    ffprobePath: null,
    version: null,
    source: "none",
    message: null,
  };
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.getByRole("button", { name: "前往设置下载" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "引擎" })).toBeVisible();
  await expect(page.getByText("未找到 ffmpeg")).toBeVisible();

  await page.getByRole("button", { name: "返回" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "录制直播" })).toBeVisible();

  await page.getByRole("button", { name: /录制引擎/ }).click();
  await expect(page.getByRole("heading", { level: 1, name: "引擎" })).toBeVisible();
});
