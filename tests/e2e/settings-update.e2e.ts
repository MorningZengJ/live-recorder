import { expect, test } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";

test("应用更新：进入设置页自动检查并展示更新说明，手动检查绕过防抖", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, {
    bootstrap,
    appUpdate: {
      currentVersion: "0.1.0-e2e",
      version: "0.2.0",
      date: "2026-01-01T00:00:00Z",
      body: "## 更新内容\n\n- 修复重要问题",
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page.getByRole("navigation", { name: "设置分类" }).getByRole("button", { name: "关于" }).click();

  await expect(page.getByText("应用更新", { exact: true })).toBeVisible();
  await expect(page.getByText("可更新 0.2.0")).toBeVisible();
  await expect(page.getByText("修复重要问题")).toBeVisible();

  const initialCalls = await page.evaluate(
    (): boolean[] => (window as any).__E2E_STATE__.appUpdateCheckCalls,
  );
  expect(initialCalls.length).toBeGreaterThan(0);
  expect(initialCalls.every((force) => force === false)).toBe(true);

  await page.getByRole("button", { name: "检查更新" }).first().click();
  await expect
    .poll(() =>
      page.evaluate((): boolean[] => {
        const calls: boolean[] = (window as any).__E2E_STATE__.appUpdateCheckCalls;
        return calls.slice(-1);
      }),
    )
    .toEqual([true]);

  await page.getByRole("button", { name: "下载并安装" }).click();
  await expect
    .poll(() => page.evaluate(() => (window as any).__E2E_STATE__.appUpdateInstallCalls))
    .toBe(1);
});

test("应用更新：有录制任务时禁止手动安装", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.sessions = [
    {
      id: "session-1",
      url: "http://127.0.0.1:9123/watch",
      title: "Demo Live",
      pluginId: "demo",
      pluginName: "Demo",
      pluginVersion: "1.0.0",
      qualityId: "best",
      qualityLabel: "Best",
      status: "recording",
      startedAt: new Date().toISOString(),
      startedAtMs: Date.now(),
      elapsedMs: 1000,
      sizeBytes: 0,
      runs: 1,
      reconnectAttempt: 0,
      autoStarted: false,
    },
  ];
  await setupMockApp(page, {
    bootstrap,
    appUpdate: {
      currentVersion: "0.1.0-e2e",
      version: "0.2.0",
      date: null,
      body: null,
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page.getByRole("navigation", { name: "设置分类" }).getByRole("button", { name: "关于" }).click();

  await expect(page.getByText("有 1 个录制任务进行中，请先停止后再安装更新。")).toBeVisible();
  await expect(page.getByRole("button", { name: "下载并安装" })).toBeDisabled();
});

test("应用更新：自动安装默认关闭并自动保存开启", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  await setupMockApp(page, {
    bootstrap,
    appUpdate: {
      currentVersion: "0.1.0-e2e",
      version: "0.2.0",
      date: null,
      body: null,
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page.getByRole("navigation", { name: "设置分类" }).getByRole("button", { name: "关于" }).click();

  const autoInstall = page.getByRole("switch", { name: "自动安装更新" });
  await expect(autoInstall).toHaveAttribute("aria-checked", "false");
  await autoInstall.click();
  await expect(autoInstall).toHaveAttribute("aria-checked", "true");

  await expect
    .poll(() =>
      page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.settings.autoInstallUpdates),
    )
    .toBe(true);
});
