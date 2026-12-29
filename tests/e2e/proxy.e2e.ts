import { expect, test, type Page } from "@playwright/test";
import type { ProxyProfile } from "../../src/lib/types";
import { buildBootstrap, setupMockApp } from "./support";

function profile(overrides: Partial<ProxyProfile> = {}): ProxyProfile {
  return {
    mode: "inherit",
    url: "",
    username: "",
    noProxy: "",
    hasPassword: false,
    ...overrides,
  };
}

async function openNetworkSettings(page: Page) {
  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "设置" }).click();
  await page
    .getByRole("navigation", { name: "设置分类" })
    .getByRole("button", { name: "网络与代理" })
    .click();
  await expect(page.getByRole("heading", { level: 1, name: "网络与代理" })).toBeVisible();
}

test("网络与代理：默认代理回显、保存与测试连接", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, { bootstrap });
  await openNetworkSettings(page);

  await expect(page.getByLabel("默认代理模式")).toHaveValue("custom");
  const urlInput = page.getByLabel("默认代理地址");
  await expect(urlInput).toHaveValue("http://127.0.0.1:7897");

  await urlInput.fill("http://127.0.0.1:7898");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.default.url,
      ),
    )
    .toBe("http://127.0.0.1:7898");
  const savesBeforeTest = await page.evaluate(
    () => (window as any).__E2E_STATE__.saveSettingsCalls.length,
  );

  await page.getByRole("button", { name: "测试默认代理连接" }).click();
  await expect(page.getByText("连接成功 · 42 ms · HTTP 200")).toBeVisible();
  await expect(page.getByText("测试目标：https://api.github.com/zen")).toBeVisible();

  const calls = await page.evaluate(
    (): Array<{ scope: string; profile: ProxyProfile }> =>
      (window as any).__E2E_STATE__.proxyTestCalls,
  );
  expect(calls).toHaveLength(1);
  expect(calls[0].scope).toBe("default");
  expect(calls[0].profile.url).toBe("http://127.0.0.1:7898");
  // Testing the draft must not persist settings.
  const savesAfterTest = await page.evaluate(
    () => (window as any).__E2E_STATE__.saveSettingsCalls.length,
  );
  expect(savesAfterTest).toBe(savesBeforeTest);
});

test("网络与代理：非法地址自动保存失败后显示错误并保留草稿", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, { bootstrap });
  await openNetworkSettings(page);

  const urlInput = page.getByLabel("默认代理地址");
  await urlInput.fill("127.0.0.1:7897");
  await expect(
    page
      .getByText("代理地址无效，请填写完整的代理 URL（例如 http://127.0.0.1:7897）")
      .first(),
  ).toBeVisible();
  await expect(urlInput).toHaveValue("127.0.0.1:7897");
  expect(
    await page.evaluate(() => (window as any).__E2E_STATE__.saveSettingsCalls.length),
  ).toBe(0);

  // Fixing the address saves automatically and clears the error.
  await urlInput.fill("http://127.0.0.1:7898");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.default.url,
      ),
    )
    .toBe("http://127.0.0.1:7898");
  await expect(
    page.getByText("代理地址无效，请填写完整的代理 URL（例如 http://127.0.0.1:7897）"),
  ).toHaveCount(0);
});

test("网络与代理：测试失败显示错误，编辑后清空结果", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, {
    bootstrap,
    proxyTest: {
      result: {
        ok: false,
        latencyMs: 120,
        status: null,
        target: "https://api.github.com/zen",
        message: "连接失败：connection refused",
      },
    },
  });
  await openNetworkSettings(page);

  await page.getByRole("button", { name: "测试默认代理连接" }).click();
  await expect(page.getByText("连接失败：connection refused")).toBeVisible();
  await page.getByLabel("默认代理地址").fill("http://127.0.0.1:7898");
  await expect(page.getByText("连接失败：connection refused")).toHaveCount(0);
});

test("网络与代理：测试中禁用按钮并显示进行中状态", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, { bootstrap, proxyTest: { delayMs: 600 } });
  await openNetworkSettings(page);

  const button = page.getByRole("button", { name: "测试默认代理连接" });
  await button.click();
  await expect(button).toBeDisabled();
  await expect(button).toContainText("测试中…");
  await expect(page.getByText("连接成功 · 42 ms · HTTP 200")).toBeVisible();
  await expect(button).toBeEnabled();
});

test("网络与代理：支持输入自定义测试地址", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, { bootstrap });
  await openNetworkSettings(page);

  const targetInput = page.getByLabel("默认代理测试地址");
  await expect(targetInput).toHaveValue("");
  await targetInput.fill("https://stream.example/live.m3u8");
  await page.getByRole("button", { name: "测试默认代理连接" }).click();

  await expect(page.getByText("连接成功 · 42 ms · HTTP 200")).toBeVisible();
  await expect(page.getByText("测试目标：https://stream.example/live.m3u8")).toBeVisible();
  const calls = await page.evaluate(
    (): Array<{ scope: string; target?: string }> =>
      (window as any).__E2E_STATE__.proxyTestCalls,
  );
  expect(calls).toHaveLength(1);
  expect(calls[0].target).toBe("https://stream.example/live.m3u8");

  // Editing the target clears the previous result.
  await targetInput.fill("https://other.example/");
  await expect(page.getByText("连接成功 · 42 ms · HTTP 200")).toHaveCount(0);
});

test("网络与代理：非法测试地址显示校验错误", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
  });
  await setupMockApp(page, { bootstrap });
  await openNetworkSettings(page);

  await page.getByLabel("默认代理测试地址").fill("not-a-url");
  await page.getByRole("button", { name: "测试默认代理连接" }).click();
  await expect(
    page.getByText("测试地址必须是以 http:// 或 https:// 开头的 URL"),
  ).toBeVisible();
});

test("网络与代理：按服务覆盖、跟随默认提示与密码清除", async ({ page }) => {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.proxy.default = profile({
    mode: "custom",
    url: "http://127.0.0.1:7897",
    username: "user",
    hasPassword: true,
  });
  bootstrap.settings.proxy.recording = profile({ mode: "inherit" });
  await setupMockApp(page, { bootstrap });
  await openNetworkSettings(page);

  // The saved password is never echoed back into the input.
  const passwordInput = page.getByLabel("默认代理密码");
  await expect(passwordInput).toHaveValue("");
  await expect(passwordInput).toHaveAttribute("placeholder", "已保存，留空保持不变");
  await expect(page.getByText("当前跟随默认代理（自定义代理）。").first()).toBeVisible();

  // Switch recording to a custom proxy; changes save automatically.
  await page.getByLabel("录制模式").selectOption("custom");
  await page.getByLabel("录制地址").fill("http://127.0.0.1:8888");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.recording.mode,
      ),
    )
    .toBe("custom");
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.recording.url,
      ),
    )
    .toBe("http://127.0.0.1:8888");
  expect(
    await page.evaluate(
      () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.default.mode,
    ),
  ).toBe("custom");

  // Clearing the stored password sends an empty password and updates hasPassword.
  await page.getByRole("button", { name: "清除已保存密码" }).click();
  await expect(page.getByText("保存后将移除已保存的密码。")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as any).__E2E_STATE__.bootstrap.settings.proxy.default.hasPassword,
      ),
    )
    .toBe(false);
  const lastSaved = await page.evaluate(() => {
    const calls = (window as any).__E2E_STATE__.saveSettingsCalls;
    return calls[calls.length - 1].proxy.default;
  });
  expect(lastSaved.password).toBe("");
});
