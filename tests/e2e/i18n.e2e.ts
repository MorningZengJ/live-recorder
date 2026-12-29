import { expect, test } from "@playwright/test";
import { buildBootstrap, setupMockApp } from "./support";

test("界面语言：默认英语，设置页可即时切换为简体中文并持久化", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.language = "en";
  bootstrap.resolvedLanguage = "en";
  await setupMockApp(page, { bootstrap });

  await page.goto("/");
  const settingsNav = page.locator("nav button").filter({ hasText: "Settings" });
  await expect(settingsNav).toBeVisible();
  await settingsNav.click();
  await expect(page.getByRole("heading", { level: 1, name: "General" })).toBeVisible();

  // Plugins namespace and Trans-based rich text render in English.
  await page.getByRole("button", { name: /^Plugins/ }).click();
  await expect(page.getByRole("button", { name: "Plugin store", exact: true })).toBeVisible();
  await page.getByRole("button", { name: /^General/ }).click();

  const languageSelect = page.getByLabel("Display language");
  await expect(languageSelect).toHaveValue("en");
  await expect(page.getByText("Current effective language: English")).toBeVisible();

  await languageSelect.selectOption("zh-CN");
  await expect(page.getByRole("heading", { level: 1, name: "通用" })).toBeVisible();
  await expect(page.getByLabel("显示语言")).toHaveValue("zh-CN");
  await expect(page.getByText("当前生效语言：简体中文")).toBeVisible();

  await page.getByRole("button", { name: "返回" }).click();
  await expect(page.locator("nav button").filter({ hasText: "资料库" })).toBeVisible();

  // The mock persists the preference; a bootstrap refresh must keep the new language.
  const stored = await page.evaluate(() => (window as any).__E2E_STATE__.bootstrap.settings.language);
  expect(stored).toBe("zh-CN");
});

test("界面语言：未知语言回退英语", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.language = "fr-FR" as any;
  bootstrap.resolvedLanguage = "en";
  await setupMockApp(page, { bootstrap });

  await page.goto("/");
  await expect(page.locator("nav button").filter({ hasText: "Record" })).toBeVisible();
  await expect(page.locator("nav button").filter({ hasText: "Library" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name: "Record live" })).toBeVisible();
});
