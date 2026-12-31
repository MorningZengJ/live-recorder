import { expect, test } from "@playwright/test";
import { buildBootstrap, emitEvent, setupMockApp } from "./support";

function followFixture(overrides: Record<string, unknown> = {}) {
  const now = new Date().toISOString();
  return {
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
    lastCheckedAt: now,
    addedAt: now,
    updatedAt: now,
    ...overrides,
  };
}

test("关注：卡片点击录制后显示录制状态与停止按钮", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.follows = [followFixture() as any];
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "关注" }).click();
  const card = page.locator("article").filter({ hasText: "测试主播" });
  await expect(card.getByRole("button", { name: "开始录制" })).toBeVisible();

  await card.getByRole("button", { name: "开始录制" }).click();
  await expect(card.getByRole("button", { name: "停止", exact: true })).toBeVisible();
  await expect(card.getByRole("button", { name: "开始录制" })).toHaveCount(0);
  await expect(card.getByText("录制中")).toBeVisible();

  // Clicking record again is not possible; the card shows the stop action instead.
  await card.getByRole("button", { name: "停止", exact: true }).click();
  await expect(card.getByRole("button", { name: "正在停止…" })).toBeVisible();
  await expect(card.getByRole("button", { name: "停止", exact: true })).toHaveCount(0);

  // The backend moves the session to finalizing; the card reflects it.
  const sessions = await page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.sessions);
  const session = sessions[0];
  await emitEvent(page, "sessions://tick", {
    ...session,
    status: "finalizing",
    finalizeProgress: { phase: "merging", progress: 0.4, attempt: 1 },
  });
  await expect(card.getByRole("button", { name: "合成中…" })).toBeVisible();

  // When the session finishes, the card returns to the record action.
  await page.evaluate((id) => {
    const w = window as any;
    const state = w.__E2E_STATE__;
    state.bootstrap.sessions = state.bootstrap.sessions.map((s: any) =>
      s.id === id ? { ...s, status: "completed", endedAt: new Date().toISOString() } : s,
    );
    w.__E2E_EMIT__("sessions://changed", null);
  }, session.id);
  await expect(card.getByRole("button", { name: "开始录制" })).toBeVisible();
  await expect(card.getByRole("button", { name: "停止", exact: true })).toHaveCount(0);
});

test("关注：按插件分组统一设置刷新间隔、分组刷新与刷新全部", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.plugins = [
    {
      id: "dev.test.follows",
      name: "Follows Test",
      version: "1.0.0",
      apiVersion: 1,
      matchPatterns: [],
      networkPermissions: [],
      approvedNetwork: [],
      enabled: true,
      order: 0,
      source: { kind: "local" },
      generation: 1,
      loaded: true,
      issue: null,
    },
    {
      id: "dev.test.other",
      name: "Other Plugin",
      version: "1.0.0",
      apiVersion: 1,
      matchPatterns: [],
      networkPermissions: [],
      approvedNetwork: [],
      enabled: true,
      order: 1,
      source: { kind: "local" },
      generation: 1,
      loaded: true,
      issue: null,
    },
  ];
  bootstrap.follows = [
    followFixture({ id: "follow-1", title: "主播放手", pluginId: "dev.test.follows", pluginName: "Follows Test" }) as any,
    followFixture({
      id: "follow-2",
      url: "http://127.0.0.1/second",
      title: "主播二",
      pluginId: "dev.test.follows",
      pluginName: "Follows Test",
      status: "offline",
    }) as any,
    followFixture({
      id: "follow-3",
      url: "http://127.0.0.1/other",
      title: "其他主播",
      pluginId: "dev.test.other",
      pluginName: "Other Plugin",
    }) as any,
  ];
  bootstrap.followGroupSettings = [
    { pluginId: "dev.test.follows", refreshIntervalSeconds: 1800 },
    { pluginId: "dev.test.other", refreshIntervalSeconds: 600 },
  ];
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "关注" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "关注" })).toBeVisible();

  // The interval selector lives on the plugin group header, not on the cards.
  const followsSection = page.locator("section").filter({ hasText: "Follows Test" }).first();
  const otherSection = page.locator("section").filter({ hasText: "Other Plugin" }).first();
  const followsInterval = followsSection.getByLabel("「Follows Test」分组刷新间隔");
  const otherInterval = otherSection.getByLabel("「Other Plugin」分组刷新间隔");
  await expect(followsInterval).toHaveValue("1800");
  await expect(otherInterval).toHaveValue("600");
  await expect(page.locator("article").first().locator("select")).toHaveCount(0);

  // Changing one group's interval only affects that group.
  await followsInterval.selectOption("300");
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as any).__E2E_STATE__.bootstrap.followGroupSettings.find(
            (s: any) => s.pluginId === "dev.test.follows",
          )?.refreshIntervalSeconds,
      ),
    )
    .toBe(300);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.follows[1].refreshIntervalSeconds,
      ),
    )
    .toBe(300);
  await expect(
    page.evaluate(
      () =>
        (window as any).__E2E_STATE__.bootstrap.followGroupSettings.find(
          (s: any) => s.pluginId === "dev.test.other",
        )?.refreshIntervalSeconds,
    ),
  ).resolves.toBe(600);

  // Turning a group's interval off disarms auto-record for that group only.
  const card = page.locator("article").filter({ hasText: "主播放手" });
  const autoToggle = card.getByRole("switch", { name: "「主播放手」开播就录制" });
  await autoToggle.click();
  await expect(autoToggle).toHaveAttribute("aria-checked", "true");
  await followsInterval.selectOption("0");
  await expect(autoToggle).toBeDisabled();
  await expect(autoToggle).toHaveAttribute("aria-checked", "false");
  const otherCard = page.locator("article").filter({ hasText: "其他主播" });
  const otherToggle = otherCard.getByRole("switch", { name: "「其他主播」开播就录制" });
  await expect(otherToggle).toBeEnabled();

  // Per-card auto-record toggles still work independently.
  await otherToggle.click();
  await expect(otherToggle).toHaveAttribute("aria-checked", "true");

  // Group refresh only touches its own group.
  await followsSection.getByRole("button", { name: "刷新本组" }).click();
  await expect(page.getByText("已刷新「Follows Test」的 2 个关注项")).toBeVisible();

  // Refresh all refreshes every follow.
  await page.getByRole("button", { name: "刷新全部" }).click();
  await expect(page.getByText("已刷新 3 个关注项")).toBeVisible();
});

test("关注：分组自定义刷新间隔在单行内编辑", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.plugins = [
    {
      id: "dev.test.follows",
      name: "Follows Test",
      version: "1.0.0",
      apiVersion: 1,
      matchPatterns: [],
      networkPermissions: [],
      approvedNetwork: [],
      enabled: true,
      order: 0,
      source: { kind: "local" },
      generation: 1,
      loaded: true,
      issue: null,
    },
  ];
  bootstrap.follows = [
    followFixture({ id: "follow-1", title: "主播放手", pluginId: "dev.test.follows", pluginName: "Follows Test" }) as any,
  ];
  bootstrap.followGroupSettings = [{ pluginId: "dev.test.follows", refreshIntervalSeconds: 1800 }];
  await setupMockApp(page, { bootstrap });
  await page.goto("/");

  await page.locator("nav button").filter({ hasText: "关注" }).click();
  const section = page.locator("section").filter({ hasText: "Follows Test" }).first();
  const header = section.locator("div").first();
  const intervalSelect = section.getByLabel("「Follows Test」分组刷新间隔");

  // Selecting "custom" swaps the select for a single-line editor without growing the header.
  const headerHeightBefore = (await header.boundingBox())!.height;
  await intervalSelect.selectOption("custom");
  const minutesInput = section.getByLabel("自定义刷新间隔（分钟）");
  await expect(minutesInput).toHaveValue("30");
  await expect(section.getByLabel("「Follows Test」分组刷新间隔")).toHaveCount(0);
  expect((await header.boundingBox())!.height).toBe(headerHeightBefore);

  // Out-of-range values are rejected and flagged on the input.
  await minutesInput.fill("0");
  await section.getByRole("button", { name: "应用" }).click();
  await expect(page.getByText("自定义刷新间隔需在 1 分钟到 7 天（10080 分钟）之间")).toBeVisible();
  await expect(minutesInput).toHaveAttribute("aria-invalid", "true");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.followGroupSettings[0].refreshIntervalSeconds,
      ),
    )
    .toBe(1800);

  // Cancel restores the preset select without changing the stored interval.
  await section.getByRole("button", { name: "取消", exact: true }).click();
  await expect(section.getByLabel("「Follows Test」分组刷新间隔")).toHaveValue("1800");

  // Entering valid minutes (via Enter) saves the custom interval.
  await intervalSelect.selectOption("custom");
  await minutesInput.fill("75");
  await minutesInput.press("Enter");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.followGroupSettings[0].refreshIntervalSeconds,
      ),
    )
    .toBe(4500);
  // A custom (non-preset) interval keeps the inline editor open with the saved value.
  await expect(minutesInput).toHaveValue("75");
  await expect(section.locator("article")).toContainText("每 1.3 小时刷新");
});
