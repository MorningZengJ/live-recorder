import { invoke } from "@tauri-apps/api/core";
import i18n from "../i18n";
import type {
  AppErrorShape,
  AppUpdateInfo,
  Bootstrap,
  EditJobView,
  ExportRequest,
  FfmpegStatus,
  FfmpegUpdateInfo,
  FollowGroupSetting,
  FollowItem,
  FollowMutationResult,
  FollowRefreshSummary,
  LanguageView,
  LoadedPluginView,
  MediaInfo,
  PluginReloadResult,
  ProxyProfile,
  ProxyScope,
  ProxyTestResult,
  Recording,
  RecoveryAction,
  RecoveryItem,
  ResolvedStream,
  SessionView,
  Settings,
  StagedPluginInfo,
  StoreSearchResult,
  StoreUpdate,
  TrimRequest,
} from "./types";

export function normalizeError(error: unknown): AppErrorShape {
  if (error && typeof error === "object") {
    const candidate = error as Partial<AppErrorShape>;
    if (typeof candidate.message === "string") {
      return {
        code: typeof candidate.code === "string" ? candidate.code : "ERROR",
        message: candidate.message,
        details: candidate.details ?? null,
      };
    }
  }
  if (typeof error === "string") {
    try {
      const parsed = JSON.parse(error);
      if (parsed && typeof parsed.message === "string") {
        return { code: parsed.code ?? "ERROR", message: parsed.message, details: parsed.details ?? null };
      }
    } catch {
      // not JSON
    }
    return { code: "ERROR", message: error };
  }
  return { code: "ERROR", message: i18n.t("common:unknown.error") };
}

export const api = {
  getBootstrap: () => invoke<Bootstrap>("get_bootstrap"),
  resolveUrl: (url: string) => invoke<ResolvedStream>("resolve_url", { url }),
  startRecording: (url: string, pluginId: string, qualityId: string | null) =>
    invoke<SessionView>("start_recording", { url, pluginId, qualityId }),
  stopRecording: (id: string) => invoke<void>("stop_recording", { id }),
  stopAllRecordings: () => invoke<void>("stop_all_recordings"),
  dismissSession: (id: string) => invoke<void>("dismiss_session", { id }),
  recoveryAction: (id: string, action: RecoveryAction) =>
    invoke<void>("recovery_action", { id, action }),

  libraryList: (query?: string) => invoke<Recording[]>("library_list", { query: query ?? null }),
  libraryDelete: (id: string) => invoke<void>("library_delete", { id }),
  libraryOpenFile: (id: string) => invoke<void>("library_open_file", { id }),
  libraryRevealFile: (id: string) => invoke<void>("library_reveal_file", { id }),

  editorProbeSource: (id: string) => invoke<MediaInfo>("editor_probe_source", { id }),
  editorStartExport: (request: ExportRequest) =>
    invoke<EditJobView>("editor_start_export", { request }),
  editorStartTrim: (request: TrimRequest) => invoke<EditJobView>("editor_start_trim", { request }),
  editorCancelJob: (id: string) => invoke<void>("editor_cancel_job", { id }),
  editorListJobs: () => invoke<EditJobView[]>("editor_list_jobs"),
  followAdd: (url: string) => invoke<FollowMutationResult>("follow_add", { url }),
  followRefresh: (id: string) => invoke<FollowMutationResult>("follow_refresh", { id }),
  followRefreshGroup: (pluginId: string | null) =>
    invoke<FollowRefreshSummary>("follow_refresh_group", { pluginId }),
  followRefreshAll: () => invoke<FollowRefreshSummary>("follow_refresh_all"),
  followRemove: (id: string) => invoke<void>("follow_remove", { id }),
  followSetGroupInterval: (pluginId: string | null, intervalSeconds: number) =>
    invoke<FollowGroupSetting>("follow_set_group_interval", { pluginId, intervalSeconds }),
  followSetAutoRecord: (id: string, enabled: boolean) =>
    invoke<FollowItem>("follow_set_auto_record", { id, enabled }),
  followStartRecording: (id: string) => invoke<SessionView>("follow_start_recording", { id }),
  quitApp: () => invoke<void>("quit_app"),
  startWindowDrag: () => invoke<void>("start_window_drag"),

  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  testProxy: (scope: ProxyScope, profile: ProxyProfile, target?: string) =>
    invoke<ProxyTestResult>("test_proxy", {
      scope,
      profile,
      target: target && target.trim() ? target.trim() : undefined,
    }),
  setLanguage: (language: string) => invoke<LanguageView>("set_language", { language }),
  pickOutputDir: () => invoke<string | null>("pick_output_dir"),

  pickPluginZip: () => invoke<StagedPluginInfo | null>("pick_plugin_zip"),
  pickPluginFolder: (link: boolean) =>
    invoke<StagedPluginInfo | null>("pick_plugin_folder", { link }),
  activateStaged: (stagingId: string, approvedNetwork: string[]) =>
    invoke<PluginReloadResult>("activate_staged", { stagingId, approvedNetwork }),
  discardStaged: (stagingId: string) => invoke<void>("discard_staged", { stagingId }),
  setPluginEnabled: (id: string, enabled: boolean) =>
    invoke<void>("set_plugin_enabled", { id, enabled }),
  removePlugin: (id: string) => invoke<void>("remove_plugin", { id }),
  reorderPlugins: (ids: string[]) => invoke<void>("reorder_plugins", { ids }),
  reloadPlugin: (id: string, approvedNetwork?: string[] | null) =>
    invoke<PluginReloadResult>("reload_plugin", { id, approvedNetwork: approvedNetwork ?? null }),

  storeCachedSearch: (query: string, page = 1) =>
    invoke<StoreSearchResult | null>("store_cached_search", { query, page }),
  storeSearch: (query: string, page = 1, force = false) =>
    invoke<StoreSearchResult>("store_search", { query, page, force }),
  storeInspect: (repo: string) => invoke<StagedPluginInfo>("store_inspect", { repo }),
  storeIcons: (repos: string[], force = false) => invoke<Record<string, string>>("store_icons", { repos, force }),
  storeCheckUpdates: (force = true) => invoke<StoreUpdate[]>("store_check_updates", { force }),
  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),
  setGithubToken: (token: string | null) => invoke<boolean>("set_github_token", { token }),

  ffmpegCheckUpdate: () => invoke<FfmpegUpdateInfo>("ffmpeg_check_update"),
  ffmpegDownloadUpdate: () => invoke<FfmpegStatus>("ffmpeg_download_update"),
  ffmpegRedetect: () => invoke<FfmpegStatus>("ffmpeg_redetect"),
  pickFfmpegFile: () => invoke<string | null>("pick_ffmpeg_file"),

  appUpdateCheck: (force = false) => invoke<AppUpdateInfo | null>("app_update_check", { force }),
  appUpdateInstall: () => invoke<void>("app_update_install"),
};

export type BootstrapPlugin = LoadedPluginView;
export type { RecoveryItem };
