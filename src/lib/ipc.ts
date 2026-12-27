import { invoke } from "@tauri-apps/api/core";
import type {
  AppErrorShape,
  Bootstrap,
  EditJobView,
  ExportRequest,
  FfmpegStatus,
  FfmpegUpdateInfo,
  FollowItem,
  FollowMutationResult,
  LoadedPluginView,
  MediaInfo,
  MouflonKeyView,
  MouflonStatus,
  PluginReloadResult,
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
  return { code: "ERROR", message: "发生未知错误" };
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
  followRemove: (id: string) => invoke<void>("follow_remove", { id }),
  followSetInterval: (id: string, intervalSeconds: number) =>
    invoke<FollowItem>("follow_set_interval", { id, intervalSeconds }),
  quitApp: () => invoke<void>("quit_app"),

  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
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

  storeSearch: (query: string, page = 1) =>
    invoke<StoreSearchResult>("store_search", { query, page }),
  storeInspect: (repo: string) => invoke<StagedPluginInfo>("store_inspect", { repo }),
  storeCheckUpdates: () => invoke<StoreUpdate[]>("store_check_updates"),
  setGithubToken: (token: string | null) => invoke<boolean>("set_github_token", { token }),

  mouflonGetStatus: () => invoke<MouflonStatus>("mouflon_get_status"),
  mouflonListKeys: () => invoke<MouflonKeyView[]>("mouflon_list_keys"),
  mouflonSaveSync: (syncUrl: string, token: string | null, clearToken = false) =>
    invoke<MouflonStatus>("mouflon_save_sync", { syncUrl, token, clearToken }),
  mouflonSyncNow: () => invoke<MouflonStatus>("mouflon_sync_now"),
  mouflonAddKey: (pkey: string, pdkey: string | null, keystream: string | null) =>
    invoke<MouflonKeyView[]>("mouflon_add_key", { pkey, pdkey, keystream }),
  mouflonRemoveKey: (pkey: string) =>
    invoke<MouflonKeyView[]>("mouflon_remove_key", { pkey }),

  ffmpegCheckUpdate: () => invoke<FfmpegUpdateInfo>("ffmpeg_check_update"),
  ffmpegDownloadUpdate: () => invoke<FfmpegStatus>("ffmpeg_download_update"),
  ffmpegSetCustomPath: (path: string | null) =>
    invoke<FfmpegStatus>("ffmpeg_set_custom_path", { path }),
  ffmpegUseVersion: (version: string) =>
    invoke<FfmpegStatus>("ffmpeg_use_version", { version }),
  ffmpegRedetect: () => invoke<FfmpegStatus>("ffmpeg_redetect"),
  pickFfmpegFile: () => invoke<string | null>("pick_ffmpeg_file"),
};

export type BootstrapPlugin = LoadedPluginView;
export type { RecoveryItem };
