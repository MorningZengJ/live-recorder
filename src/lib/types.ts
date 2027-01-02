export interface AppErrorShape {
  code: string;
  message: string;
  details?: string | null;
}

export type SupportedLanguage = "en" | "zh-CN";
export type LanguagePreference = "system" | SupportedLanguage;

export interface LanguageView {
  preference: LanguagePreference;
  resolved: SupportedLanguage;
}

export type ProxyMode = "inherit" | "system" | "direct" | "custom";
export type ProxyScope = "default" | "recording" | "store" | "updates";

export interface ProxyProfile {
  mode: ProxyMode;
  url: string;
  username: string;
  noProxy: string;
  /** Only sent when saving: "" clears the stored password, a value replaces it. */
  password?: string | null;
  hasPassword: boolean;
}

export interface ProxySettings {
  default: ProxyProfile;
  recording: ProxyProfile;
  store: ProxyProfile;
  updates: ProxyProfile;
}

export interface ProxyTestResult {
  ok: boolean;
  latencyMs: number;
  status: number | null;
  target: string;
  message: string | null;
}

export interface Settings {
  outputDir: string;
  filenameTemplate: string;
  folderByPlugin: boolean;
  folderByStreamer: boolean;
  maxConcurrent: number;
  autoReconnect: boolean;
  resumeWaitSeconds: number;
  closeToTray: boolean;
  autostart: boolean;
  notifications: boolean;
  preventSleep: boolean;
  ffmpegCustomPath: string | null;
  activeManagedFfmpeg: string | null;
  segmentSeconds: number;
  proxy: ProxySettings;
  language: LanguagePreference;
  autoInstallUpdates: boolean;
}

export interface PluginSource {
  kind: "store" | "local" | "linked" | string;
  repo?: string | null;
  releaseTag?: string | null;
  originalPath?: string | null;
}

export interface PluginIssue {
  kind: "error" | "pending_permissions" | string;
  message: string;
  details?: string | null;
  pendingNetwork: string[];
  at: string;
}

export interface LoadedPluginView {
  id: string;
  name: string;
  version: string;
  apiVersion: number;
  description?: string | null;
  author?: string | null;
  homepage?: string | null;
  iconDataUrl?: string | null;
  matchPatterns: string[];
  networkPermissions: string[];
  approvedNetwork: string[];
  enabled: boolean;
  order: number;
  source: PluginSource;
  generation: number;
  loaded: boolean;
  issue?: PluginIssue | null;
}

export interface PluginManifest {
  schemaVersion: number;
  id: string;
  name: string;
  version: string;
  apiVersion: number;
  entry: string;
  icon?: string | null;
  description?: string | null;
  author?: string | null;
  homepage?: string | null;
  match: string[];
  permissions: { network: string[] };
}

export interface StagedPluginInfo {
  stagingId: string;
  manifest: PluginManifest;
  networkPermissions: string[];
  iconDataUrl?: string | null;
  source: PluginSource;
  replacesVersion?: string | null;
  newPermissions: string[];
  needsApproval: boolean;
}

export interface PluginReloadResult {
  id: string;
  reloaded: boolean;
  generation?: number | null;
  version?: string | null;
  changed: boolean;
  issue?: PluginIssue | null;
}

export type SessionStatus =
  | "starting"
  | "recording"
  | "reconnecting"
  | "waiting"
  | "finalizing"
  | "completed"
  | "interrupted"
  | "failed";

export type StopReason = "user" | "shutdown" | "natural" | "timeout";

export type FinalizePhase = "stopping" | "preparing" | "merging" | "thumbnail" | "saving";
export type RemuxModeKind = "copy" | "repair_audio" | "video_only";

export interface FinalizeProgress {
  phase: FinalizePhase;
  /** Overall progress 0..1; 0 while merging means the expected duration is unknown. */
  progress: number;
  speed?: string | null;
  mode?: RemuxModeKind | null;
  /** 1-based attempt; values > 1 mean a fallback remux mode is being retried. */
  attempt: number;
}

export interface SessionView {
  id: string;
  url: string;
  title: string;
  author?: string | null;
  pluginId: string;
  pluginName: string;
  pluginVersion: string;
  qualityId: string;
  qualityLabel: string;
  status: SessionStatus;
  startedAt: string;
  startedAtMs: number;
  elapsedMs: number;
  sizeBytes: number;
  speed?: string | null;
  bitrateKbps?: number | null;
  runs: number;
  reconnectAttempt: number;
  previewUrl?: string | null;
  outputPath?: string | null;
  recordingId?: string | null;
  playbackUrl?: string | null;
  error?: string | null;
  errorDetails?: string | null;
  endedAt?: string | null;
  followId?: string | null;
  autoStarted: boolean;
  stopReason?: StopReason | null;
  /** Source HLS segments ffmpeg reported as skipped during capture (0 when clean). */
  skippedSegments?: number;
  /** Present while the session is stopping or finalizing; null otherwise. */
  finalizeProgress?: FinalizeProgress | null;
}

export interface RecoveryItem {
  id: string;
  title: string;
  author?: string | null;
  sourceUrl: string;
  pluginId: string;
  pluginName: string;
  qualityLabel: string;
  startedAt: string;
  outputDir: string;
  status: SessionStatus;
  reason?: string | null;
  error?: string | null;
  durationMs: number;
  sizeBytes: number;
  segmentCount: number;
  runs: number;
  canContinue: boolean;
}

export interface StreamQuality {
  id: string;
  label: string;
  protocol: string;
  /** True for finite-length media (e.g. a replay); recording finalizes on EOF. */
  finite?: boolean;
}

export interface ResolvedStream {
  pluginId: string;
  pluginName: string;
  pluginVersion: string;
  title: string;
  author?: string | null;
  avatarUrl?: string | null;
  isLive: boolean;
  qualities: StreamQuality[];
  defaultQualityId?: string | null;
  sourceUrl: string;
  resolvedAt: string;
}

export interface ManagedFfmpeg {
  version: string;
  path: string;
  ffmpegVersion: string;
  active: boolean;
}

export interface FfmpegStatus {
  available: boolean;
  ffmpegPath?: string | null;
  ffprobePath?: string | null;
  version?: string | null;
  source: string;
  customPath?: string | null;
  activeManaged?: string | null;
  managedVersions: ManagedFfmpeg[];
  message?: string | null;
}

export interface FfmpegUpdateInfo {
  currentVersion?: string | null;
  latestTag: string;
  assetName: string;
  assetSize: number;
  htmlUrl?: string | null;
  updateAvailable: boolean;
  installedVersions: string[];
  usingManaged: boolean;
}

export interface FfmpegDownloadEvent {
  phase: "starting" | "downloading" | "extracting" | "verifying" | "done" | "error";
  /** Bytes while downloading; zip entry count while extracting. */
  downloaded: number;
  total: number;
  tag?: string;
  error?: string;
}

export type PluginInstallKind = "zip" | "folder" | "linked" | "store" | "activate";
export type PluginInstallPhase =
  | "starting"
  | "resolving"
  | "downloading"
  | "extracting"
  | "copying"
  | "validating"
  | "activating"
  | "done"
  | "error";

export interface PluginInstallProgressEvent {
  kind: PluginInstallKind;
  repo?: string | null;
  stagingId?: string | null;
  phase: PluginInstallPhase;
  /** Bytes while downloading/copying; entries while extracting; 0 otherwise. */
  current: number;
  total?: number | null;
  error?: string | null;
}

export interface StoreUpdatesProgressEvent {
  done: number;
  total: number;
  repo?: string | null;
}

export interface StoreSearchProgressEvent {
  phase: "public" | "private" | "downloads" | "done";
  done: number;
  total: number;
}

export interface AppUpdateInfo {
  currentVersion: string;
  version: string;
  date?: string | null;
  body?: string | null;
}

export interface AppUpdateProgress {
  phase: "starting" | "downloading" | "ready" | "waiting" | "installing" | "done" | "cancelled" | "error";
  downloaded: number;
  total?: number | null;
  version?: string | null;
  recordings?: number;
  editorJobs?: number;
  error?: string | null;
}

export type FollowStatus = "live" | "offline" | "unknown";

/** Refresh settings shared by every follow that belongs to the same plugin group. */
export interface FollowGroupSetting {
  /** `null` is the unknown-plugin group (follows with no resolved plugin yet). */
  pluginId: string | null;
  refreshIntervalSeconds: number;
}

export interface FollowRefreshSummary {
  total: number;
  refreshed: number;
  live: number;
  failed: number;
  skipped: number;
}

export interface FollowItem {
  id: string;
  url: string;
  title: string;
  author?: string | null;
  avatarUrl?: string | null;
  coverUrl?: string | null;
  pluginId?: string | null;
  pluginName?: string | null;
  status: FollowStatus;
  lastError?: string | null;
  /** Effective interval from the follow's plugin group setting; not stored per follow. */
  refreshIntervalSeconds: number;
  autoRecord: boolean;
  autoRecordSuppressed: boolean;
  lastCheckedAt?: string | null;
  addedAt: string;
  updatedAt: string;
}

export interface FollowMutationResult {
  follow: FollowItem;
  created: boolean;
  warning?: string | null;
}

export interface Recording {
  id: string;
  title: string;
  author?: string | null;
  sourceUrl: string;
  pluginId: string;
  pluginName: string;
  pluginVersion: string;
  qualityLabel: string;
  outputPath: string;
  container: string;
  durationMs: number;
  sizeBytes: number;
  startedAt: string;
  endedAt: string;
  status: string;
  thumbnailPath?: string | null;
  error?: string | null;
  createdAt: string;
  /** Source HLS segments ffmpeg reported as skipped during capture (0 when clean). */
  skippedSegments?: number;
  thumbnailUrl?: string | null;
}

export interface Bootstrap {
  settings: Settings;
  plugins: LoadedPluginView[];
  sessions: SessionView[];
  recoveries: RecoveryItem[];
  ffmpeg: FfmpegStatus;
  library: Recording[];
  follows: FollowItem[];
  followGroupSettings: FollowGroupSetting[];
  mediaBase: string;
  githubTokenSet: boolean;
  appVersion: string;
  dataDir: string;
  resolvedLanguage: SupportedLanguage;
}

export interface StoreListing {
  repo: string;
  name: string;
  owner: string;
  description?: string | null;
  stars: number;
  downloads?: number | null;
  updatedAt?: string | null;
  url: string;
  avatarUrl?: string | null;
  topics: string[];
  isPrivate: boolean;
  installed: boolean;
  installedVersion?: string | null;
  updateAvailable: boolean;
  latestTag?: string | null;
}

export interface StoreSearchResult {
  privateItems: StoreListing[];
  privateTotal: number;
  items: StoreListing[];
  total: number;
  page: number;
  pageSize: number;
  totalPages: number;
  hasMore: boolean;
  downloadsRanked: boolean;
  limited: boolean;
}

export interface StoreReleaseNote {
  tag: string;
  name?: string | null;
  body?: string | null;
  htmlUrl?: string | null;
  publishedAt?: string | null;
}

export interface StoreUpdate {
  repo: string;
  pluginId: string;
  currentTag?: string | null;
  latestTag?: string | null;
  updateAvailable: boolean;
  error?: string | null;
  /** Releases newer than the installed version, newest first. */
  releases: StoreReleaseNote[];
  notesTruncated: boolean;
}

export type RecoveryAction = "continue" | "finalize" | "discard";

export type PageKey = "record" | "library" | "follows" | "settings" | "watch" | "editor";

export type SettingsTab = "general" | "network" | "recording" | "engine" | "updates" | "plugins";

// ---------------------------------------------------------------------------
// Library editor (trim / concat / multi-track timeline)
// ---------------------------------------------------------------------------

export type TrackKind = "video" | "audio";

export interface EditClip {
  id: string;
  sourceId: string;
  sourceStartMs: number;
  sourceEndMs: number;
  timelineStartMs: number;
  volume: number;
  muted: boolean;
  opacity: number;
}

export interface EditTrack {
  id: string;
  kind: TrackKind;
  muted: boolean;
  volume: number;
  clips: EditClip[];
}

export interface EditProject {
  name: string;
  width: number;
  height: number;
  fps: number;
  tracks: EditTrack[];
}

export type OutputKind = "video" | "audio";
export type AudioFormat = "m4a" | "mp3";
export type SaveMode = "new" | "replace";
export type TrimMode = "precise" | "fast";

export interface ExportRequest {
  project: EditProject;
  outputKind: OutputKind;
  audioFormat?: AudioFormat | null;
  saveMode: SaveMode;
  title?: string | null;
}

export interface TrimRequest {
  sourceId: string;
  startMs: number;
  endMs: number;
  outputKind: OutputKind;
  audioFormat?: AudioFormat | null;
  mode: TrimMode;
  saveMode: SaveMode;
  title?: string | null;
}

export type EditJobStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled";
export type EditJobKind = "trim" | "timeline";

export interface EditJobView {
  id: string;
  kind: EditJobKind;
  title: string;
  status: EditJobStatus;
  progress: number;
  speed?: string | null;
  message?: string | null;
  error?: string | null;
  recordingId?: string | null;
  replaced: boolean;
  usedFallback: boolean;
  createdAt: string;
  finishedAt?: string | null;
}

export interface MediaInfo {
  id: string;
  durationMs: number;
  hasVideo: boolean;
  hasAudio: boolean;
  videoCodec?: string | null;
  audioCodec?: string | null;
  width?: number | null;
  height?: number | null;
  fps?: number | null;
  sampleRate?: number | null;
  channels?: number | null;
}
