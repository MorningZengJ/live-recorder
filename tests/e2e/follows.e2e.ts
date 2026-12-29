import { expect, test } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";

test("关注：主播级开播就录制开关与复播等待设置", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.follows = [
    {
      id: "follow-1",
      url: "http://127.0.0.1/live",
      title: "测试主播",
      author: "测试主播",
      avatarUrl: null,
      coverUrl: null,
      pluginId: "dev.test.follows",
      pluginName: "Follows Test",
      status: "live",
      lastError: null,
      refreshIntervalSeconds: 1800,
      autoRecord: false,
      autoRecordSuppressed: false,
      lastCheckedAt: new Date().toISOString(),
      addedAt: new Date().toISOString(),
      updatedAt: new Date().toISOString(),
    },
  ];
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "关注" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "关注" })).toBeVisible();

  const autoToggle = page.getByRole("switch", { name: "「测试主播」开播就录制" });
  await expect(autoToggle).toHaveAttribute("aria-checked", "false");
  await autoToggle.click();
  await expect(autoToggle).toHaveAttribute("aria-checked", "true");
  const stored = await page.evaluate(
    () => (window as any).__E2E_STATE__.bootstrap.follows[0].autoRecord,
  );
  expect(stored).toBe(true);

  // Turning the refresh interval off also disarms auto-record and disables its switch.
  await page.getByLabel("定时刷新间隔").selectOption("0");
  await expect(autoToggle).toBeDisabled();
  await expect(autoToggle).toHaveAttribute("aria-checked", "false");

  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page.getByRole("navigation", { name: "设置分类" }).getByRole("button", { name: "录制" }).click();
  const waitInput = page.getByLabel("复播等待时间");
  await expect(waitInput).toHaveValue("2");
  await waitInput.fill("5");
  await expect
    .poll(() =>
      page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.settings.resumeWaitSeconds),
    )
    .toBe(300);
});
