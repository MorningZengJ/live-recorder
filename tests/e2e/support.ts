import { expect, type Page } from "@playwright/test";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import type {
  AppUpdateInfo,
  Bootstrap,
  FfmpegStatus,
  FfmpegUpdateInfo,
  MediaInfo,
  ProxyTestResult,
  Recording,
  Settings,
  StagedPluginInfo,
  StoreSearchResult,
  StoreUpdate,
} from "../../src/lib/types";

/**
 * Shared browser-E2E harness.
 *
 * Safety: nothing here launches the Tauri backend or touches the user's app data,
 * library database, thumbnails or recordings. Tests run the React frontend in a
 * browser with a mocked Tauri IPC bridge and synthetic media generated into a
 * throwaway temp directory.
 */

export const VISUAL_DIR = path.join(process.cwd(), "test-results", "visual");

export interface VideoVariant {
  name: string;
  source: string;
}

export const BASE_VARIANTS: VideoVariant[] = [
  { name: "v1", source: "testsrc2=size=640x360:rate=24" },
  { name: "v2", source: "testsrc2=size=640x360:rate=24,hue=h=100" },
  { name: "v3", source: "testsrc2=size=640x360:rate=24,hue=h=200" },
  { name: "v4", source: "testsrc2=size=640x360:rate=24,hue=h=300" },
];

export function runFfmpeg(args: string[]) {
  const result = spawnSync("ffmpeg", ["-y", "-hide_banner", "-loglevel", "error", ...args], {
    encoding: "utf8",
  });
  if (result.status !== 0) {
    throw new Error(`ffmpeg failed (${result.status}): ${result.stderr || result.stdout}`);
  }
}

export interface FixtureOptions {
  variants?: VideoVariant[];
  /** Also generate `mix.mp4` (+ `mix.jpg`): 4s 640x360@24 video with an AAC audio track. */
  withMix?: boolean;
  /** Also generate `song.m4a`: 6s 44.1 kHz stereo AAC audio-only file. */
  withAudio?: boolean;
}

export function prepareFixtures(dir: string, options: FixtureOptions = {}) {
  const variants = options.variants ?? BASE_VARIANTS;
  fs.mkdirSync(VISUAL_DIR, { recursive: true });
  fs.mkdirSync(dir, { recursive: true });

  for (const variant of variants) {
    const mp4 = path.join(dir, `${variant.name}.mp4`);
    runFfmpeg([
      "-f",
      "lavfi",
      "-i",
      variant.source,
      "-t",
      "4",
      "-r",
      "24",
      "-g",
      "24",
      "-c:v",
      "libx264",
      "-preset",
      "ultrafast",
      "-pix_fmt",
      "yuv420p",
      "-movflags",
      "+faststart",
      "-an",
      mp4,
    ]);
    const jpg = path.join(dir, `${variant.name}.jpg`);
    runFfmpeg(["-ss", "1", "-i", mp4, "-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4", jpg]);
  }

  if (options.withMix) {
    const mix = path.join(dir, "mix.mp4");
    runFfmpeg([
      "-f",
      "lavfi",
      "-i",
      "testsrc2=size=640x360:rate=24",
      "-f",
      "lavfi",
      "-i",
      "sine=frequency=440:sample_rate=48000",
      "-t",
      "4",
      "-r",
      "24",
      "-g",
      "24",
      "-c:v",
      "libx264",
      "-preset",
      "ultrafast",
      "-pix_fmt",
      "yuv420p",
      "-c:a",
      "aac",
      "-b:a",
      "96k",
      "-ac",
      "2",
      "-movflags",
      "+faststart",
      "-shortest",
      mix,
    ]);
    const jpg = path.join(dir, "mix.jpg");
    runFfmpeg(["-ss", "1", "-i", mix, "-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4", jpg]);
  }

  if (options.withAudio) {
    const song = path.join(dir, "song.m4a");
    runFfmpeg([
      "-f",
      "lavfi",
      "-i",
      "sine=frequency=660:sample_rate=44100:duration=6",
      "-c:a",
      "aac",
      "-b:a",
      "96k",
      "-ac",
      "2",
      song,
    ]);
  }
}

export interface MediaEntry {
  file: string;
  contentType: string;
}

export interface MediaFixtureServer {
  mediaBase: string;
  close: () => Promise<void>;
}

function serveMediaFile(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  filePath: string | undefined,
  contentType: string,
) {
  if (!filePath || !fs.existsSync(filePath)) {
    res.writeHead(404, { "Content-Type": "text/plain" });
    res.end("not found");
    return;
  }
  const stat = fs.statSync(filePath);
  const total = stat.size;
  const rangeHeader = req.headers.range;
  const headers: Record<string, string> = {
    "Content-Type": contentType,
    "Accept-Ranges": "bytes",
    "Cache-Control": "no-store",
  };

  if (rangeHeader) {
    const match = /^bytes=(\d*)-(\d*)$/.exec(rangeHeader.trim());
    if (match) {
      const start = match[1] === "" ? 0 : Number(match[1]);
      const end = match[2] === "" ? total - 1 : Math.min(Number(match[2]), total - 1);
      if (start <= end && start < total) {
        headers["Content-Range"] = `bytes ${start}-${end}/${total}`;
        headers["Content-Length"] = String(end - start + 1);
        res.writeHead(206, headers);
        fs.createReadStream(filePath, { start, end }).pipe(res);
        return;
      }
      res.writeHead(416, { "Content-Range": `bytes */${total}` });
      res.end();
      return;
    }
  }

  headers["Content-Length"] = String(total);
  res.writeHead(200, headers);
  if (req.method === "HEAD") {
    res.end();
    return;
  }
  fs.createReadStream(filePath).pipe(res);
}

export async function startMediaServer(fixtures: {
  media: Map<string, MediaEntry>;
  thumbs: Map<string, string>;
}): Promise<MediaFixtureServer> {
  const server = http.createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const mediaMatch = /^\/media\/([^/]+)$/.exec(url.pathname);
    if (mediaMatch) {
      const entry = fixtures.media.get(mediaMatch[1]);
      serveMediaFile(req, res, entry?.file, entry?.contentType ?? "video/mp4");
      return;
    }
    const thumbMatch = /^\/thumb\/([^/]+)$/.exec(url.pathname);
    if (thumbMatch) {
      serveMediaFile(req, res, fixtures.thumbs.get(thumbMatch[1]), "image/jpeg");
      return;
    }
    res.writeHead(404, { "Content-Type": "text/plain" });
    res.end("not found");
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("failed to bind media server");

  return {
    mediaBase: `http://127.0.0.1:${address.port}`,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

export function dateLabel(daysAgo: number): string {
  const now = new Date();
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysAgo);
  return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日`;
}

export function buildBootstrap(baseUrl: string, library: Recording[]): Bootstrap {
  const settings: Settings = {
    outputDir: "C:/lr-e2e-temp/output",
    filenameTemplate: "{date}-{time}-{title}",
    folderByPlugin: true,
    folderByStreamer: true,
    maxConcurrent: 3,
    autoReconnect: true,
    resumeWaitSeconds: 120,
    closeToTray: true,
    autostart: false,
    notifications: true,
    preventSleep: true,
    ffmpegCustomPath: null,
    activeManagedFfmpeg: null,
    segmentSeconds: 4,
    proxy: {
      default: { mode: "system", url: "", username: "", noProxy: "", hasPassword: false },
      recording: { mode: "inherit", url: "", username: "", noProxy: "", hasPassword: false },
      store: { mode: "inherit", url: "", username: "", noProxy: "", hasPassword: false },
      updates: { mode: "inherit", url: "", username: "", noProxy: "", hasPassword: false },
    },
    language: "zh-CN",
    autoInstallUpdates: false,
  };

  return {
    settings,
    plugins: [],
    sessions: [],
    recoveries: [],
    ffmpeg: {
      available: true,
      ffmpegPath: "C:/lr-e2e-temp/bin/ffmpeg.exe",
      ffprobePath: "C:/lr-e2e-temp/bin/ffprobe.exe",
      version: "8.1.0-e2e",
      source: "system",
      customPath: null,
      activeManaged: null,
      managedVersions: [],
      message: null,
    },
    library,
    follows: [],
    followGroupSettings: [],
    mediaBase: baseUrl,
    githubTokenSet: false,
    appVersion: "0.1.0-e2e",
    dataDir: "C:/lr-e2e-temp/data",
    resolvedLanguage: "zh-CN",
  };
}

export interface MockStoreOptions {
  search?: StoreSearchResult;
  icons?: Record<string, string>;
  updates?: StoreUpdate[];
  /** Keep `store_search` pending until `resolveStoreSearch(page)` is called. */
  deferSearch?: boolean;
  /** Keep forced `store_check_updates` pending until `resolveStoreCheckUpdates(page)` is called. */
  deferCheckUpdates?: boolean;
  /** Keep `store_inspect` pending until `resolveStoreInspect(page)` is called. */
  deferInspect?: boolean;
  /** Staged plugin returned by `store_inspect` once resolved. */
  inspectResult?: StagedPluginInfo;
}

export interface MockProxyTestOptions {
  /** Result returned by `test_proxy`; defaults to a successful probe. */
  result?: ProxyTestResult;
  /** Error thrown by `test_proxy` (for validation failures). */
  error?: { code: string; message: string };
  /** Artificial delay before responding, to assert the in-flight button state. */
  delayMs?: number;
}

export interface MockAppOptions {
  bootstrap: Bootstrap;
  /** Per-recording probe results returned by `editor_probe_source`. */
  mediaInfo?: Record<string, MediaInfo>;
  /** Mocked plugin store data; omitted commands fall back to empty results. */
  store?: MockStoreOptions;
  /** Mocked application update returned by `app_update_check`. */
  appUpdate?: AppUpdateInfo | null;
  /** Mocked ffmpeg release returned by `ffmpeg_check_update`. */
  ffmpegUpdate?: FfmpegUpdateInfo | null;
  /** Result returned when the pending `ffmpeg_download_update` resolves. */
  ffmpegDownloadResult?: FfmpegStatus;
  /** Mocked settings "test connection" behavior. */
  proxyTest?: MockProxyTestOptions;
}

export async function setupMockApp(page: Page, options: MockAppOptions) {
  await page.addInitScript(
    ({
      bootstrap: initialBootstrap,
      mediaInfo,
      store,
      appUpdate,
      ffmpegUpdate,
      ffmpegDownloadResult,
      proxyTest,
    }) => {
      const w = window as any;
      const state = {
        bootstrap: JSON.parse(JSON.stringify(initialBootstrap)),
        bootstrapCalls: 0,
        deleted: [] as string[],
        opened: [] as string[],
        revealed: [] as string[],
        jobs: [] as any[],
        trimRequests: [] as any[],
        exportRequests: [] as any[],
        cancelledJobs: [] as string[],
        storeSearchCalls: [] as any[],
        storeIconCalls: [] as Array<{ repos: string[]; force: boolean }>,
        storeCheckUpdateCalls: [] as boolean[],
        storeInspectCalls: [] as string[],
        pickPluginCalls: [] as string[],
        appUpdateCheckCalls: [] as boolean[],
        appUpdateInstallCalls: 0,
        openedUrls: [] as string[],
        windowActions: [] as string[],
        maximized: false,
        proxyTestCalls: [] as Array<{ scope: string; profile: any }>,
        saveSettingsCalls: [] as any[],
        pendingStoreSearch: null as null | (() => void),
        pendingStoreCheckUpdates: null as null | (() => void),
        pendingStoreInspect: null as null | (() => void),
        pendingPickPlugin: null as null | (() => void),
        pendingFfmpegDownload: null as null | (() => void),
      };
      w.__E2E_STATE__ = state;
      w.isTauri = true;

      let nextCallbackId = 1;
      let nextEventId = 1;
      let nextJobSeq = 1;
      const callbacks = new Map<number, unknown>();
      const eventListeners = new Map<string, Array<{ eventId: number; handlerId: number }>>();
      const clone = (value: unknown) => JSON.parse(JSON.stringify(value));

      const createJob = (kind: "trim" | "timeline", request: any) => {
        const job = {
          id: `job-e2e-${nextJobSeq++}`,
          kind,
          title: request?.title || (kind === "trim" ? "裁剪" : request?.project?.name || "未命名剪辑"),
          status: "queued",
          progress: 0,
          speed: null,
          message: null,
          error: null,
          recordingId: null,
          replaced: false,
          usedFallback: false,
          createdAt: new Date().toISOString(),
          finishedAt: null,
        };
        state.jobs.unshift(job);
        return clone(job);
      };

      w.__E2E_EMIT__ = (event: string, payload: unknown) => {
        for (const listener of eventListeners.get(event) ?? []) {
          const handler = callbacks.get(listener.handlerId);
          if (typeof handler === "function") {
            handler({ event, id: listener.eventId, payload });
          }
        }
      };

      w.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main", windowLabel: "main" },
        },
        transformCallback(callback: unknown) {
          const id = nextCallbackId++;
          callbacks.set(id, callback);
          return id;
        },
        unregisterCallback(id: number) {
          callbacks.delete(id);
        },
        convertFileSrc(filePath: string) {
          return filePath;
        },
        async invoke(cmd: string, args: Record<string, unknown> = {}) {
          switch (cmd) {
            case "get_bootstrap":
              state.bootstrapCalls += 1;
              return clone(state.bootstrap);
            case "library_delete":
              state.deleted.push(String(args.id));
              state.bootstrap.library = state.bootstrap.library.filter(
                (r: { id: string }) => r.id !== args.id,
              );
              return null;
            case "library_open_file":
              state.opened.push(String(args.id));
              return null;
            case "library_reveal_file":
              state.revealed.push(String(args.id));
              return null;
            case "editor_list_jobs":
              return clone(state.jobs);
            case "set_language": {
              const preference = String(args.language);
              const resolved = preference === "en" || preference === "zh-CN" ? preference : "zh-CN";
              state.bootstrap.settings.language = preference;
              state.bootstrap.resolvedLanguage = resolved;
              return { preference, resolved };
            }
            case "follow_start_recording": {
              const follow = state.bootstrap.follows.find(
                (f: { id: string }) => f.id === String(args.id),
              );
              if (!follow) throw new Error("follow not found");
              const { sessions } = state.bootstrap;
              const existing = sessions.find(
                (s: any) =>
                  ["starting", "recording", "reconnecting", "waiting", "finalizing"].includes(
                    s.status,
                  ) && (s.followId === follow.id || s.url === follow.url),
              );
              if (existing) return clone(existing);
              const now = new Date().toISOString();
              const session = {
                id: `session-e2e-${sessions.length + 1}`,
                url: follow.url,
                title: follow.title,
                author: follow.author ?? null,
                pluginId: follow.pluginId ?? "dev.test.follows",
                pluginName: follow.pluginName ?? "Follows Test",
                pluginVersion: "1.0.0",
                qualityId: "source",
                qualityLabel: "Source",
                status: "recording",
                startedAt: now,
                startedAtMs: Date.now(),
                elapsedMs: 0,
                sizeBytes: 0,
                speed: null,
                bitrateKbps: null,
                runs: 1,
                reconnectAttempt: 0,
                previewUrl: null,
                outputPath: null,
                recordingId: null,
                playbackUrl: null,
                error: null,
                errorDetails: null,
                endedAt: null,
                followId: follow.id,
                autoStarted: false,
                stopReason: null,
                finalizeProgress: null,
              };
              sessions.unshift(session);
              w.__E2E_EMIT__("sessions://changed", null);
              return clone(session);
            }
            case "stop_recording": {
              const session = state.bootstrap.sessions.find(
                (s: any) => s.id === String(args.id),
              );
              if (!session) throw new Error("session not found");
              session.stopReason = "user";
              session.finalizeProgress = { phase: "stopping", progress: 0, attempt: 1 };
              w.__E2E_EMIT__("sessions://tick", clone(session));
              return null;
            }
            case "follow_set_auto_record": {
              const follow = state.bootstrap.follows.find(
                (f: { id: string }) => f.id === String(args.id),
              );
              if (!follow) throw new Error("follow not found");
              if (
                Boolean(args.enabled) &&
                Number(follow.refreshIntervalSeconds) <= 0
              ) {
                throw {
                  code: "INVALID_INPUT",
                  message: "请先为该插件分组设置刷新间隔，再开启「开播就录制」",
                };
              }
              follow.autoRecord = Boolean(args.enabled);
              follow.autoRecordSuppressed = false;
              return clone(follow);
            }
            case "follow_set_group_interval": {
              const pluginId = args.pluginId == null ? null : String(args.pluginId);
              const seconds = Number(args.intervalSeconds);
              const settings = state.bootstrap.followGroupSettings as Array<{
                pluginId: string | null;
                refreshIntervalSeconds: number;
              }>;
              const existing = settings.find((s) => s.pluginId === pluginId);
              if (existing) existing.refreshIntervalSeconds = seconds;
              else settings.push({ pluginId, refreshIntervalSeconds: seconds });
              for (const follow of state.bootstrap.follows) {
                if ((follow.pluginId ?? null) === pluginId) {
                  follow.refreshIntervalSeconds = seconds;
                  if (seconds === 0) {
                    follow.autoRecord = false;
                    follow.autoRecordSuppressed = false;
                  }
                }
              }
              return { pluginId, refreshIntervalSeconds: seconds };
            }
            case "follow_refresh_group": {
              const pluginId = args.pluginId == null ? null : String(args.pluginId);
              const targets = state.bootstrap.follows.filter(
                (f: { pluginId?: string | null }) => (f.pluginId ?? null) === pluginId,
              );
              return {
                total: targets.length,
                refreshed: targets.length,
                live: targets.filter((f: { status: string }) => f.status === "live").length,
                failed: 0,
                skipped: 0,
              };
            }
            case "follow_refresh_all": {
              const targets = state.bootstrap.follows;
              return {
                total: targets.length,
                refreshed: targets.length,
                live: targets.filter((f: { status: string }) => f.status === "live").length,
                failed: 0,
                skipped: 0,
              };
            }
            case "follow_refresh": {
              const follow = state.bootstrap.follows.find(
                (f: { id: string }) => f.id === String(args.id),
              );
              if (!follow) throw new Error("follow not found");
              return { follow: clone(follow), created: false, warning: null };
            }
            case "save_settings": {
              const validateProxyProfile = (profile: any) => {
                if (!profile || profile.mode !== "custom") return;
                const url = String(profile.url ?? "").trim();
                if (!/^https?:\/\/[^/\s]+/i.test(url)) {
                  throw {
                    code: "INVALID_INPUT",
                    message:
                      "代理地址无效，请填写完整的代理 URL（例如 http://127.0.0.1:7897）",
                  };
                }
              };
              const proxy = args.settings?.proxy ?? {};
              if (proxy.default?.mode === "inherit") {
                throw {
                  code: "INVALID_INPUT",
                  message: "默认代理必须设置为系统代理、直连或自定义代理",
                };
              }
              for (const scope of ["default", "recording", "store", "updates"]) {
                validateProxyProfile(proxy[scope]);
              }
              state.saveSettingsCalls.push(clone(args.settings));
              const saved = clone(args.settings);
              for (const scope of ["default", "recording", "store", "updates"]) {
                const profile = saved.proxy?.[scope];
                if (!profile) continue;
                if (profile.password !== undefined && profile.password !== null) {
                  profile.hasPassword = profile.password !== "";
                }
                delete profile.password;
              }
              if (typeof saved.ffmpegCustomPath === "string") {
                const trimmed = saved.ffmpegCustomPath.trim();
                saved.ffmpegCustomPath = trimmed === "" ? null : trimmed;
              }
              state.bootstrap.settings = clone(saved);
              // Mirror the backend applying ffmpeg settings on save.
              const ffmpeg = state.bootstrap.ffmpeg;
              if (ffmpeg) {
                ffmpeg.customPath = saved.ffmpegCustomPath ?? null;
                if (saved.activeManagedFfmpeg) {
                  ffmpeg.activeManaged = saved.activeManagedFfmpeg;
                  ffmpeg.source = "managed";
                }
                for (const version of ffmpeg.managedVersions ?? []) {
                  version.active = version.version === ffmpeg.activeManaged;
                }
              }
              return saved;
            }
            case "test_proxy": {
              state.proxyTestCalls.push(clone(args));
              if (proxyTest?.delayMs) {
                await new Promise((resolve) => setTimeout(resolve, proxyTest.delayMs));
              }
              const requestedTarget =
                typeof args.target === "string" && args.target.trim()
                  ? args.target.trim()
                  : "https://api.github.com/zen";
              if (
                typeof args.target === "string" &&
                args.target.trim() &&
                !/^https?:\/\/[^/\s]+/i.test(args.target.trim())
              ) {
                throw {
                  code: "INVALID_INPUT",
                  message: "测试地址必须是以 http:// 或 https:// 开头的 URL",
                };
              }
              if (proxyTest?.error) {
                throw clone(proxyTest.error);
              }
              return clone(
                proxyTest?.result ?? {
                  ok: true,
                  latencyMs: 42,
                  status: 200,
                  target: requestedTarget,
                  message: null,
                },
              );
            }
            case "editor_probe_source": {
              const id = String(args.id);
              if (mediaInfo && mediaInfo[id]) return clone(mediaInfo[id]);
              const recording = state.bootstrap.library.find((r: { id: string }) => r.id === id);
              return {
                id,
                durationMs: recording?.durationMs ?? 0,
                hasVideo: true,
                hasAudio: false,
                videoCodec: "h264",
                audioCodec: null,
                width: 1280,
                height: 720,
                fps: 30,
                sampleRate: null,
                channels: null,
              };
            }
            case "editor_start_trim":
              state.trimRequests.push(clone(args.request));
              return createJob("trim", args.request);
            case "editor_start_export":
              state.exportRequests.push(clone(args.request));
              return createJob("timeline", args.request);
            case "editor_cancel_job":
              state.cancelledJobs.push(String(args.id));
              return null;
            case "store_cached_search":
              return null;
            case "store_search": {
              state.storeSearchCalls.push(clone(args));
              const emptyResult = {
                privateItems: [],
                privateTotal: 0,
                items: [],
                total: 0,
                page: 1,
                pageSize: 20,
                totalPages: 0,
                hasMore: false,
                downloadsRanked: false,
                limited: false,
              };
              if (store?.deferSearch) {
                return new Promise((resolve) => {
                  state.pendingStoreSearch = () =>
                    resolve(store?.search ? clone(store.search) : emptyResult);
                });
              }
              return store?.search ? clone(store.search) : emptyResult;
            }
            case "store_icons": {
              const repos = Array.isArray(args.repos) ? args.repos.map(String) : [];
              state.storeIconCalls.push({ repos, force: Boolean(args.force) });
              const icons: Record<string, string> = clone(store?.icons ?? {});
              const found: Record<string, string> = {};
              for (const repo of repos) {
                if (repo in icons) found[repo] = icons[repo];
              }
              return found;
            }
            case "store_check_updates":
              state.storeCheckUpdateCalls.push(Boolean(args.force));
              if (store?.deferCheckUpdates && args.force) {
                return new Promise((resolve) => {
                  state.pendingStoreCheckUpdates = () => resolve(clone(store?.updates ?? []));
                });
              }
              return clone(store?.updates ?? []);
            case "store_inspect": {
              state.storeInspectCalls.push(String(args.repo));
              if (store?.deferInspect) {
                return new Promise((resolve) => {
                  state.pendingStoreInspect = () =>
                    resolve(store?.inspectResult ? clone(store.inspectResult) : null);
                });
              }
              return store?.inspectResult ? clone(store.inspectResult) : null;
            }
            case "pick_plugin_zip":
            case "pick_plugin_folder":
              state.pickPluginCalls.push(cmd);
              return new Promise((resolve) => {
                state.pendingPickPlugin = () => resolve(null);
              });
            case "ffmpeg_check_update":
              return ffmpegUpdate ? clone(ffmpegUpdate) : null;
            case "ffmpeg_download_update":
              return new Promise((resolve) => {
                state.pendingFfmpegDownload = () =>
                  resolve(clone(ffmpegDownloadResult ?? state.bootstrap.ffmpeg));
              });
            case "app_update_check":
              state.appUpdateCheckCalls.push(Boolean(args.force));
              return appUpdate ? clone(appUpdate) : null;
            case "app_update_install":
              state.appUpdateInstallCalls += 1;
              return null;
            case "open_external_url":
              state.openedUrls.push(String(args.url));
              return null;
            case "plugin:window|is_maximized":
              return state.maximized;
            case "plugin:window|minimize":
              state.windowActions.push("minimize");
              return null;
            case "plugin:window|toggle_maximize":
            case "plugin:window|internal_toggle_maximize":
              state.maximized = !state.maximized;
              state.windowActions.push(state.maximized ? "maximize" : "restore");
              w.__E2E_EMIT__("tauri://resize", { width: 1360, height: 860 });
              return null;
            case "plugin:window|close":
              state.windowActions.push("close");
              return null;
            case "plugin:window|start_dragging":
            case "start_window_drag":
              state.windowActions.push("start_dragging");
              return null;
            case "plugin:event|listen": {
              const event = String(args.event);
              const eventId = nextEventId++;
              const list = eventListeners.get(event) ?? [];
              list.push({ eventId, handlerId: Number(args.handler) });
              eventListeners.set(event, list);
              return eventId;
            }
            case "plugin:event|unlisten": {
              const event = String(args.event);
              const list = eventListeners.get(event) ?? [];
              eventListeners.set(
                event,
                list.filter((listener) => listener.eventId !== Number(args.eventId)),
              );
              return null;
            }
            default:
              return null;
          }
        },
      };
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener() {},
      };
    },
    {
      bootstrap: options.bootstrap,
      mediaInfo: options.mediaInfo ?? {},
      store: options.store ?? null,
      appUpdate: options.appUpdate ?? null,
      ffmpegUpdate: options.ffmpegUpdate ?? null,
      ffmpegDownloadResult: options.ffmpegDownloadResult ?? null,
      proxyTest: options.proxyTest ?? null,
    },
  );
  page.on("pageerror", (error) => {
    throw error;
  });
}

/** Deliver a backend event to the running mock app. */
export async function emitEvent(page: Page, event: string, payload: unknown) {
  await page.evaluate(
    ({ event, payload }) => {
      (window as any).__E2E_EMIT__(event, payload);
    },
    { event, payload },
  );
}

async function resolvePending(page: Page, key: string) {
  await page.evaluate((key) => {
    const state = (window as any).__E2E_STATE__;
    const resolve = state[key];
    state[key] = null;
    if (typeof resolve === "function") resolve();
  }, key);
}

export const resolveStoreSearch = (page: Page) => resolvePending(page, "pendingStoreSearch");
export const resolveStoreCheckUpdates = (page: Page) =>
  resolvePending(page, "pendingStoreCheckUpdates");
export const resolveStoreInspect = (page: Page) => resolvePending(page, "pendingStoreInspect");
export const resolvePickPlugin = (page: Page) => resolvePending(page, "pendingPickPlugin");
export const resolveFfmpegDownload = (page: Page) =>
  resolvePending(page, "pendingFfmpegDownload");

/** Patch a job in the mocked job list and deliver it as an `editor://job` event. */
export async function emitEditorJob(page: Page, id: string, patch: Record<string, unknown>) {
  await page.evaluate(
    ({ id, patch }) => {
      const w = window as any;
      const state = w.__E2E_STATE__;
      const current = state.jobs.find((job: any) => job.id === id) ?? { id };
      const next = { ...current, ...patch, id };
      let found = false;
      state.jobs = state.jobs.map((job: any) => {
        if (job.id !== id) return job;
        found = true;
        return next;
      });
      if (!found) state.jobs.unshift(next);
      w.__E2E_EMIT__("editor://job", next);
    },
    { id, patch },
  );
}

/** Insert a recording at the top of the mocked bootstrap library (what `get_bootstrap` returns next). */
export async function prependLibraryRecording(page: Page, recording: Recording) {
  await page.evaluate((rec) => {
    const state = (window as any).__E2E_STATE__;
    state.bootstrap.library = [rec, ...state.bootstrap.library];
  }, recording);
}

export async function openLibrary(page: Page) {
  await page.goto("/");
  const navButton = page.locator("nav button").filter({ hasText: "资料库" });
  await expect(navButton).toBeVisible();
  await navButton.click();
  await expect(page.getByRole("heading", { level: 1, name: "资料库" })).toBeVisible();
}

export function sectionByLabel(page: Page, label: string) {
  return page.locator(`section[aria-label="${label}"]`);
}

/** Build a completed library recording fixture. */
export function makeRecording(
  baseUrl: string,
  input: {
    id: string;
    title: string;
    author: string | null;
    startedAt: string;
    durationMs: number;
    sizeBytes: number;
    quality?: string;
    container?: string;
    hasThumb?: boolean;
  },
): Recording {
  const hasThumb = input.hasThumb !== false;
  return {
    id: input.id,
    title: input.title,
    author: input.author,
    sourceUrl: `https://example.invalid/live/${input.id}`,
    pluginId: "com.example.demo",
    pluginName: "Demo Live",
    pluginVersion: "1.2.3",
    qualityLabel: input.quality ?? "1080P60",
    outputPath: `C:/lr-e2e-temp/output/${input.id}.${input.container ?? "mp4"}`,
    container: input.container ?? "mp4",
    durationMs: input.durationMs,
    sizeBytes: input.sizeBytes,
    startedAt: input.startedAt,
    endedAt: input.startedAt,
    status: "completed",
    thumbnailPath: hasThumb ? `C:/lr-e2e-temp/thumbnails/${input.id}.jpg` : null,
    error: null,
    createdAt: input.startedAt,
    thumbnailUrl: hasThumb ? `${baseUrl}/thumb/${input.id}` : null,
  };
}
