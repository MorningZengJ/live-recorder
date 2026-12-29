import { expect, test } from "@playwright/test";
import {
  buildBootstrap,
  emitEvent,
  resolveFfmpegDownload,
  resolvePickPlugin,
  resolveStoreCheckUpdates,
  resolveStoreInspect,
  resolveStoreSearch,
  setupMockApp,
} from "./support";
import type {
  SessionView,
  StagedPluginInfo,
  StoreListing,
  StoreSearchResult,
} from "../../src/lib/types";

function englishBootstrap() {
  const bootstrap = buildBootstrap("http://127.0.0.1:9", []);
  bootstrap.settings.language = "en";
  bootstrap.resolvedLanguage = "en";
  return bootstrap;
}

function baseSession(patch: Partial<SessionView>): SessionView {
  return {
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
    ...patch,
  };
}

test("录制合成：停止中、合成进度、回退重试与缩略图阶段", async ({ page }) => {
  const bootstrap = englishBootstrap();
  const stopping = baseSession({
    id: "session-stopping",
    title: "Stopping Live",
    status: "recording",
    stopReason: "user",
    finalizeProgress: {
      phase: "stopping",
      progress: 0,
      speed: null,
      mode: null,
      attempt: 0,
    },
  });
  const finalizing = baseSession({
    id: "session-finalizing",
    title: "Finalizing Live",
    status: "finalizing",
    finalizeProgress: {
      phase: "merging",
      progress: 0.42,
      speed: "8.5x",
      mode: "copy",
      attempt: 1,
    },
  });
  bootstrap.sessions = [stopping, finalizing];
  await setupMockApp(page, { bootstrap });

  await page.goto("/");

  // Stopping: explicit note and a disabled stop button while ffmpeg flushes.
  await expect(
    page.getByText("Stopping the recording, waiting for the last segments to finish writing…"),
  ).toBeVisible();
  const stoppingCard = page.locator(".panel", { hasText: "Stopping Live" });
  await expect(stoppingCard.getByRole("button", { name: "Stopping…" })).toBeDisabled();

  // Merging: phase label, percentage, speed and a determinate progress bar.
  const finalizingCard = page.locator(".panel", { hasText: "Finalizing Live" });
  await expect(finalizingCard.getByText("Merging segments losslessly…")).toBeVisible();
  await expect(finalizingCard.getByText("42%")).toBeVisible();
  await expect(finalizingCard.getByText("8.5x").first()).toBeVisible();
  await expect(finalizingCard.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "42");

  // Fallback attempt: progress resets and the retry note names the mode and attempt.
  await emitEvent(page, "sessions://tick", {
    ...finalizing,
    finalizeProgress: {
      phase: "merging",
      progress: 0.1,
      speed: "1.2x",
      mode: "repair_audio",
      attempt: 2,
    },
  });
  await expect(
    finalizingCard.getByText("Retrying with re-encoding audio (attempt 2)…"),
  ).toBeVisible();
  await expect(finalizingCard.getByText("10%")).toBeVisible();

  // Thumbnail phase: indeterminate bar and no percentage.
  await emitEvent(page, "sessions://tick", {
    ...finalizing,
    finalizeProgress: { phase: "thumbnail", progress: 0.96, speed: null, mode: null, attempt: 2 },
  });
  await expect(finalizingCard.getByText("Generating thumbnail…")).toBeVisible();
  await expect(finalizingCard.getByRole("progressbar")).not.toHaveAttribute("aria-valuenow", /.*/);
});

test("ffmpeg 安装：下载、解压与校验阶段", async ({ page }) => {
  const bootstrap = englishBootstrap();
  await setupMockApp(page, {
    bootstrap,
    ffmpegUpdate: {
      currentVersion: "8.1.0-e2e",
      latestTag: "8.2.0",
      assetName: "ffmpeg.zip",
      assetSize: 100_000_000,
      htmlUrl: null,
      updateAvailable: true,
      installedVersions: [],
      usingManaged: false,
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "Settings" }).click();
  await page
    .getByRole("navigation", { name: "Settings sections" })
    .getByRole("button", { name: "Engine", exact: true })
    .click();

  await page.getByRole("button", { name: "Check for updates" }).click();
  await expect(page.getByText("ffmpeg 8.2.0 is available to install")).toBeVisible();
  await page.getByRole("button", { name: "Download and install" }).click();

  await emitEvent(page, "ffmpeg://download", {
    phase: "downloading",
    downloaded: 50_000_000,
    total: 100_000_000,
    tag: "8.2.0",
  });
  await expect(page.getByText("Downloading ffmpeg…")).toBeVisible();
  await expect(page.getByText("47.7 MB / 95.4 MB")).toBeVisible();

  await emitEvent(page, "ffmpeg://download", {
    phase: "extracting",
    downloaded: 3,
    total: 10,
    tag: "8.2.0",
  });
  await expect(page.getByText("Extracting ffmpeg…")).toBeVisible();
  await expect(page.getByText("3 / 10 entries")).toBeVisible();
  await expect(page.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "30");

  await emitEvent(page, "ffmpeg://download", {
    phase: "verifying",
    downloaded: 0,
    total: 0,
    tag: "8.2.0",
  });
  await expect(page.getByText("Verifying ffmpeg…")).toBeVisible();

  await resolveFfmpegDownload(page);
  await expect(page.getByText("Verifying ffmpeg…")).toHaveCount(0);
});

const listing: StoreListing = {
  repo: "acme/demo",
  name: "demo",
  owner: "acme",
  description: "Demo plugin",
  stars: 42,
  downloads: 7,
  updatedAt: new Date().toISOString(),
  url: "https://github.com/acme/demo",
  avatarUrl: null,
  topics: ["live-recorder-plugin"],
  isPrivate: false,
  installed: false,
  installedVersion: null,
  updateAvailable: false,
  latestTag: null,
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

const staged: StagedPluginInfo = {
  stagingId: "staging-e2e",
  manifest: {
    schemaVersion: 1,
    id: "com.acme.demo",
    name: "Demo Plugin",
    version: "1.2.0",
    apiVersion: 1,
    entry: "dist/index.js",
    match: ["https://example.com/*"],
    permissions: { network: ["api.example.com"] },
  },
  networkPermissions: ["api.example.com"],
  iconDataUrl: null,
  source: { kind: "store", repo: "acme/demo", releaseTag: "v1.2.0" },
  replacesVersion: null,
  newPermissions: ["api.example.com"],
  needsApproval: true,
};

test("插件商店：搜索、检查更新与安装下载进度", async ({ page }) => {
  const bootstrap = englishBootstrap();
  await setupMockApp(page, {
    bootstrap,
    store: {
      search: searchResult,
      updates: [],
      deferSearch: true,
      deferCheckUpdates: true,
      deferInspect: true,
      inspectResult: staged,
    },
  });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "Settings" }).click();
  await page.getByRole("button", { name: /^Plugins/ }).click();
  await page.getByRole("button", { name: "Plugin store", exact: true }).click();

  // Search step progress while the first page loads.
  await emitEvent(page, "store://search-progress", { phase: "public", done: 0, total: 0 });
  await expect(page.getByText("Searching public plugins…")).toBeVisible();
  await emitEvent(page, "store://search-progress", { phase: "downloads", done: 2, total: 3 });
  await expect(page.getByText("Loading download counts (2/3)…")).toBeVisible();
  await emitEvent(page, "store://search-progress", { phase: "done", done: 0, total: 0 });
  await expect(page.getByText("Loading download counts (2/3)…")).toHaveCount(0);
  await resolveStoreSearch(page);
  await expect(page.getByText("Demo plugin")).toBeVisible();

  // Check-for-updates progress reports the current repository.
  await page.getByRole("button", { name: "Check for updates" }).click();
  await emitEvent(page, "store://updates-progress", { done: 1, total: 2, repo: "acme/demo" });
  await expect(page.getByText("Checking updates (1/2)…")).toBeVisible();
  await resolveStoreCheckUpdates(page);
  await expect(page.getByText("Checking updates (1/2)…")).toHaveCount(0);

  // Installing shows download bytes, extraction entries and validation on the card.
  const card = page.locator(".panel", { hasText: "Demo plugin" });
  await card.getByRole("button", { name: "Install" }).click();
  await emitEvent(page, "plugins://install-progress", {
    kind: "store",
    repo: "acme/demo",
    phase: "downloading",
    current: 1048576,
    total: 4194304,
  });
  await expect(card.getByText("Downloading plugin package…")).toBeVisible();
  await expect(card.getByText("1.0 MB / 4.0 MB")).toBeVisible();
  await expect(card.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25");

  await emitEvent(page, "plugins://install-progress", {
    kind: "store",
    repo: "acme/demo",
    phase: "extracting",
    current: 2,
    total: 8,
  });
  await expect(card.getByText("Extracting package…")).toBeVisible();
  await expect(card.getByText("2 / 8 entries")).toBeVisible();

  await emitEvent(page, "plugins://install-progress", {
    kind: "store",
    repo: "acme/demo",
    phase: "validating",
    current: 0,
    total: null,
  });
  await expect(card.getByText("Validating plugin package…")).toBeVisible();

  await resolveStoreInspect(page);
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByRole("dialog").getByText("Demo Plugin")).toBeVisible();
});

test("本地插件安装：zip 解压与文件夹复制进度", async ({ page }) => {
  const bootstrap = englishBootstrap();
  await setupMockApp(page, { bootstrap });

  await page.goto("/");
  await page.locator("nav button").filter({ hasText: "Settings" }).click();
  await page.getByRole("button", { name: /^Plugins/ }).click();
  await page.getByRole("button", { name: "Local install", exact: true }).first().click();

  await page.getByRole("button", { name: "Choose zip file" }).click();
  await emitEvent(page, "plugins://install-progress", {
    kind: "zip",
    phase: "extracting",
    current: 3,
    total: 10,
  });
  await expect(page.getByText("Extracting package…")).toBeVisible();
  await expect(page.getByText("3 / 10 entries")).toBeVisible();
  await expect(page.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "30");

  await emitEvent(page, "plugins://install-progress", {
    kind: "zip",
    phase: "validating",
    current: 0,
    total: null,
  });
  await expect(page.getByText("Validating plugin package…")).toBeVisible();
  await resolvePickPlugin(page);
  await expect(page.getByText("Validating plugin package…")).toHaveCount(0);

  await page.getByRole("button", { name: "Choose plugin folder" }).click();
  await emitEvent(page, "plugins://install-progress", {
    kind: "folder",
    phase: "copying",
    current: 2048,
    total: 4096,
  });
  await expect(page.getByText("Copying files…")).toBeVisible();
  await expect(page.getByText("2.0 KB / 4.0 KB")).toBeVisible();
  await expect(page.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");
  await resolvePickPlugin(page);
  await expect(page.getByText("Copying files…")).toHaveCount(0);
});
