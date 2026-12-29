import { expect, test, type Page } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";

async function openSettingsSection(page: Page, section: string) {
  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page
    .getByRole("navigation", { name: "设置分类" })
    .getByRole("button", { name: section })
    .click();
}

test("设置页：ffmpeg 自定义路径自动保存", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, { bootstrap });
  await openSettingsSection(page, "引擎");

  await expect(page.getByRole("button", { name: "保存更改" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "应用" })).toHaveCount(0);

  const pathInput = page.getByLabel("自定义 ffmpeg 路径");
  await pathInput.fill("C:/tools/ffmpeg/bin/ffmpeg.exe");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.ffmpegCustomPath,
      ),
    )
    .toBe("C:/tools/ffmpeg/bin/ffmpeg.exe");
  expect(
    await page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.ffmpeg.customPath),
  ).toBe("C:/tools/ffmpeg/bin/ffmpeg.exe");
});

test("设置页：受管 ffmpeg 版本切换自动保存", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.ffmpeg.activeManaged = "9.0.2";
  bootstrap.ffmpeg.managedVersions = [
    {
      version: "9.0.2",
      ffmpegVersion: "9.0.2-full_build",
      path: "C:/lr-e2e-temp/data/ffmpeg/9.0.2/ffmpeg.exe",
      active: true,
    },
    {
      version: "8.1",
      ffmpegVersion: "8.1-full_build",
      path: "C:/lr-e2e-temp/data/ffmpeg/8.1/ffmpeg.exe",
      active: false,
    },
  ];
  await setupMockApp(page, { bootstrap });
  await openSettingsSection(page, "引擎");

  await expect(page.getByText("9.0.2", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "使用此版本" }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.activeManagedFfmpeg,
      ),
    )
    .toBe("8.1");
  await expect
    .poll(() =>
      page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.ffmpeg.activeManaged),
    )
    .toBe("8.1");
});
