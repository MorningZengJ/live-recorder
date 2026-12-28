import { expect, test } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";
import type { StoreListing, StoreSearchResult, StoreUpdate } from "../../src/lib/types";

const ICON = "data:image/png;base64,PLUGINICON";
const AVATAR = "data:image/png;base64,AUTHORAVATAR";

const listing: StoreListing = {
  repo: "acme/demo",
  name: "demo",
  owner: "acme",
  description: "Demo plugin",
  stars: 42,
  downloads: 7,
  updatedAt: new Date().toISOString(),
  url: "https://github.com/acme/demo",
  avatarUrl: AVATAR,
  topics: ["live-recorder-plugin"],
  isPrivate: false,
  installed: true,
  installedVersion: "1.0.0",
  updateAvailable: false,
  latestTag: "v1.0.0",
};

const searchResult: StoreSearchResult = {
  privateItems: [],
  privateTotal: 0,
  items: [listing],
  total: 1,
  page: 1,
  pageSize: 20,
  totalPages: 1,
  hasMore: false,
  downloadsRanked: false,
  limited: false,
};

const update: StoreUpdate = {
  repo: "acme/demo",
  pluginId: "com.demo",
  currentTag: "v1.0.0",
  latestTag: "v1.2.0",
  updateAvailable: true,
  error: null,
  notesTruncated: false,
  releases: [
    {
      tag: "v1.2.0",
      name: "Demo 1.2.0",
      body: [
        "## Fixes",
        "",
        "- **Bold** fix",
        "- See [docs](https://example.com/docs)",
        "",
        "| A | B |",
        "| - | - |",
        "| 1 | 2 |",
      ].join("\n"),
      htmlUrl: "https://github.com/acme/demo/releases/tag/v1.2.0",
      publishedAt: new Date().toISOString(),
    },
    {
      tag: "v1.1.0",
      name: "Demo 1.1.0",
      body: "Older release notes",
      htmlUrl: "https://github.com/acme/demo/releases/tag/v1.1.0",
      publishedAt: new Date().toISOString(),
    },
  ],
};

test("插件商店：显示插件图标、自动更新状态与 Markdown 更新说明", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.language = "en";
  bootstrap.resolvedLanguage = "en";
  await setupMockApp(page, {
    bootstrap,
    store: {
      search: searchResult,
      icons: { "acme/demo": ICON },
      updates: [update],
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "Settings" }).click();
  await page.getByRole("button", { name: /^Plugins/ }).click();
  await page.getByRole("button", { name: "Plugin store", exact: true }).click();

  // Plugin icon comes from store_icons, never the repository owner's avatar.
  const cardIcon = page.locator(`img[src="${ICON}"]`);
  await expect(cardIcon).toBeVisible();
  await expect(page.locator(`img[src="${AVATAR}"]`)).toHaveCount(0);

  // Refreshing the store search forces icons to be re-fetched (discarding cached icons).
  const iconCalls = await page.evaluate(() => (window as any).__E2E_STATE__.storeIconCalls);
  expect(iconCalls.some((call: any) => call.force === true && call.repos.includes("acme/demo"))).toBe(true);

  // Update state is hydrated from the backend snapshot without clicking "Check for updates".
  await expect(page.getByText("Update v1.2.0 available")).toBeVisible();
  const calls = await page.evaluate(() => (window as any).__E2E_STATE__.storeCheckUpdateCalls);
  expect(calls).toContain(false);
  expect(calls).not.toContain(true);

  // Release notes modal renders aggregated markdown for every release after the installed tag.
  await page.getByRole("button", { name: "Update notes" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "demo update notes" })).toBeVisible();
  await expect(dialog.getByText("From v1.0.0 to v1.2.0")).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "Fixes" })).toBeVisible();
  await expect(dialog.locator("strong", { hasText: "Bold" })).toBeVisible();
  await expect(dialog.getByRole("cell", { name: "1" })).toBeVisible();
  await expect(dialog.getByText("v1.1.0")).toBeVisible();
  await expect(dialog.getByText("Older release notes")).toBeVisible();

  // Markdown links and the GitHub button open through the system browser command.
  await dialog.getByRole("link", { name: "docs" }).click();
  await dialog.getByRole("button", { name: "View on GitHub" }).click();
  const opened = await page.evaluate(() => (window as any).__E2E_STATE__.openedUrls);
  expect(opened).toContain("https://example.com/docs");
  expect(opened).toContain("https://github.com/acme/demo/releases/tag/v1.2.0");
  await dialog.getByText("Close", { exact: true }).click();
  await expect(dialog).toHaveCount(0);

  // A background `store://updates` event refreshes the card live.
  await page.evaluate((nextUpdate) => {
    (window as any).__E2E_EMIT__("store://updates", [nextUpdate]);
  }, {
    ...update,
    latestTag: "v1.3.0",
    releases: [
      {
        tag: "v1.3.0",
        name: "Demo 1.3.0",
        body: "Fresh notes",
        htmlUrl: "https://github.com/acme/demo/releases/tag/v1.3.0",
        publishedAt: new Date().toISOString(),
      },
    ],
  });
  await expect(page.getByText("Update v1.3.0 available")).toBeVisible();
});
