import { useEffect, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  CheckCircle2,
  ChevronRight,
  Cpu,
  DownloadCloud,
  ExternalLink,
  FolderOpen,
  Info,
  Languages,
  Loader2,
  Puzzle,
  RefreshCw,
  Save,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Upload,
  Zap,
} from "lucide-react";
import type {
  AppErrorShape,
  AppUpdateInfo,
  AppUpdateProgress,
  Bootstrap,
  FfmpegDownloadEvent,
  FfmpegStatus,
  FfmpegUpdateInfo,
  LanguagePreference,
  Settings,
  SettingsTab,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatBytes, renderTemplatePreview } from "../lib/format";
import {
  Badge,
  Button,
  ErrorPanel,
  Field,
  Notice,
  PageHeader,
  Spinner,
  Toggle,
} from "../components/ui";
import { MarkdownContent } from "../components/Markdown";
import { PluginsPanel } from "./PluginsPanel";

interface SettingsPageProps {
  bootstrap: Bootstrap;
  tab: SettingsTab;
  onTabChange: (tab: SettingsTab) => void;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function SettingsPage({
  bootstrap,
  tab,
  onTabChange,
  onRefresh,
  notify,
}: SettingsPageProps) {
  const { t, i18n } = useTranslation(["settings", "common"]);
  const [draft, setDraft] = useState<Settings>({ ...bootstrap.settings });
  const initial = useRef(JSON.stringify(bootstrap.settings));
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<AppErrorShape | null>(null);
  const [ffmpegStatus, setFfmpegStatus] = useState<FfmpegStatus>(bootstrap.ffmpeg);
  const [updateInfo, setUpdateInfo] = useState<FfmpegUpdateInfo | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<FfmpegDownloadEvent | null>(null);
  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);
  const [appUpdateChecked, setAppUpdateChecked] = useState(false);
  const [checkingAppUpdate, setCheckingAppUpdate] = useState(false);
  const [appUpdateError, setAppUpdateError] = useState<string | null>(null);
  const [appUpdateProgress, setAppUpdateProgress] = useState<AppUpdateProgress | null>(null);
  const [installingAppUpdate, setInstallingAppUpdate] = useState(false);
  const [customPath, setCustomPath] = useState(bootstrap.settings.ffmpegCustomPath ?? "");
  const [applyingCustom, setApplyingCustom] = useState(false);
  const [redetecting, setRedetecting] = useState(false);
  const [changingLanguage, setChangingLanguage] = useState(false);
  const dirty = JSON.stringify(draft) !== initial.current;
  const activeSessionCount = bootstrap.sessions.filter((session) =>
    ["starting", "recording", "reconnecting", "waiting", "finalizing"].includes(session.status),
  ).length;
  const effectiveLanguage =
    bootstrap.resolvedLanguage === "zh-CN" ? t("language.options.zhCN") : t("language.options.en");

  useEffect(() => {
    const unlistenPromise = listen<FfmpegDownloadEvent>("ffmpeg://download", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlistenPromise.then((unlisten) => unlisten()).catch(() => undefined);
    };
  }, []);

  useEffect(() => {
    const unlistenPromise = listen<AppUpdateProgress>("app://update-progress", (event) => {
      setAppUpdateProgress(event.payload);
      if (event.payload.phase === "error") {
        setAppUpdateError(event.payload.error ?? t("updates.errors.installFailed"));
        setInstallingAppUpdate(false);
      } else if (event.payload.phase === "cancelled") {
        setInstallingAppUpdate(false);
      }
    });
    return () => {
      unlistenPromise.then((unlisten) => unlisten()).catch(() => undefined);
    };
  }, [t]);

  // Entering the settings page performs a debounced check (5 minutes, enforced by the
  // backend). The manual button bypasses that cache with force=true.
  useEffect(() => {
    let disposed = false;
    setCheckingAppUpdate(true);
    api
      .appUpdateCheck(false)
      .then((info) => {
        if (!disposed) {
          setAppUpdate(info);
          setAppUpdateChecked(true);
        }
      })
      .catch(() => {
        // A background check is best-effort; the manual button surfaces errors.
      })
      .finally(() => {
        if (!disposed) setCheckingAppUpdate(false);
      });
    return () => {
      disposed = true;
    };
  }, []);

  // Keep the displayed ffmpeg status (including its localized message) in sync
  // after bootstrap refreshes, e.g. right after switching languages.
  useEffect(() => {
    setFfmpegStatus(bootstrap.ffmpeg);
  }, [bootstrap.ffmpeg]);

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => {
    setDraft((prev) => ({ ...prev, [key]: value }));
    setSaveError(null);
  };

  const save = async () => {
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await api.saveSettings(draft);
      setDraft({ ...saved });
      initial.current = JSON.stringify(saved);
      notify("success", t("toasts.saved"));
      onRefresh();
    } catch (e) {
      const err = normalizeError(e);
      setSaveError(err);
      notify("error", err.message);
    } finally {
      setSaving(false);
    }
  };

  const applyLanguage = async (value: LanguagePreference) => {
    setChangingLanguage(true);
    try {
      const result = await api.setLanguage(value);
      await i18n.changeLanguage(result.resolved);
      // Language is persisted immediately, so keep it out of the dirty settings draft.
      setDraft((prev) => ({ ...prev, language: result.preference }));
      const baseline = JSON.parse(initial.current) as Settings;
      baseline.language = result.preference;
      initial.current = JSON.stringify(baseline);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setChangingLanguage(false);
    }
  };

  const pickOutput = async () => {
    try {
      const dir = await api.pickOutputDir();
      if (dir) set("outputDir", dir);
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const redetect = async () => {
    setRedetecting(true);
    try {
      const status = await api.ffmpegRedetect();
      setFfmpegStatus(status);
      notify(status.available ? "success" : "error", status.message ?? t("toasts.redetected"));
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRedetecting(false);
    }
  };

  const pickFfmpeg = async () => {
    try {
      const path = await api.pickFfmpegFile();
      if (path) setCustomPath(path);
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const applyCustomPath = async () => {
    setApplyingCustom(true);
    setUpdateError(null);
    try {
      const status = await api.ffmpegSetCustomPath(customPath.trim() || null);
      setFfmpegStatus(status);
      const cleaned = customPath.trim() || null;
      set("ffmpegCustomPath", cleaned);
      if (status.source === "custom") {
        notify("success", t("toasts.customFfmpegApplied"));
      } else if (cleaned) {
        notify("info", t("toasts.customPathUnrecognized"));
      } else {
        notify("success", t("toasts.customPathCleared"));
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setApplyingCustom(false);
    }
  };

  const checkUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const info = await api.ffmpegCheckUpdate();
      setUpdateInfo(info);
      notify(
        info.updateAvailable ? "success" : "info",
        info.updateAvailable
          ? t("toasts.updateAvailable", { tag: info.latestTag })
          : t("toasts.upToDate"),
      );
    } catch (e) {
      const err = normalizeError(e);
      setUpdateError(err.message);
    } finally {
      setCheckingUpdate(false);
    }
  };

  const downloadUpdate = async () => {
    setDownloading(true);
    setProgress({ phase: "starting", downloaded: 0, total: 0 });
    setUpdateError(null);
    try {
      const status = await api.ffmpegDownloadUpdate();
      setFfmpegStatus(status);
      if (status.activeManaged) {
        setDraft((prev) => ({ ...prev, activeManagedFfmpeg: status.activeManaged ?? prev.activeManagedFfmpeg }));
      }
      setUpdateInfo(null);
      notify("success", t("toasts.ffmpegInstalled"));
      onRefresh();
    } catch (e) {
      const err = normalizeError(e);
      setUpdateError(err.message);
      notify("error", err.message);
    } finally {
      setDownloading(false);
    }
  };

  const checkAppUpdate = async () => {
    setCheckingAppUpdate(true);
    setAppUpdateError(null);
    setAppUpdateProgress(null);
    try {
      const info = await api.appUpdateCheck(true);
      setAppUpdate(info);
      setAppUpdateChecked(true);
      notify(
        info ? "success" : "info",
        info
          ? t("updates.toasts.available", { version: info.version })
          : t("updates.toasts.upToDate"),
      );
    } catch (e) {
      setAppUpdateError(normalizeError(e).message);
    } finally {
      setCheckingAppUpdate(false);
    }
  };

  const installAppUpdate = async () => {
    if (activeSessionCount > 0) {
      notify("error", t("updates.recordingActive"));
      return;
    }
    setInstallingAppUpdate(true);
    setAppUpdateError(null);
    setAppUpdateProgress({ phase: "starting", downloaded: 0, total: null });
    try {
      await api.appUpdateInstall();
    } catch (e) {
      const message = normalizeError(e).message;
      setAppUpdateError(message);
      setAppUpdateProgress({ phase: "error", downloaded: 0, total: null, error: message });
      setInstallingAppUpdate(false);
    }
  };

  const openAppUpdateLink = async (href?: string | null) => {
    if (!href) return;
    try {
      const target = new URL(href, "https://github.com");
      if (target.protocol !== "http:" && target.protocol !== "https:") return;
      await api.openExternalUrl(target.toString());
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const useManaged = async (version: string) => {
    try {
      const status = await api.ffmpegUseVersion(version);
      setFfmpegStatus(status);
      setDraft((prev) => ({ ...prev, activeManagedFfmpeg: version }));
      notify("success", t("toasts.switchedVersion", { version }));
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const sourceLabel = useMemo(() => {
    switch (ffmpegStatus.source) {
      case "managed":
        return t("ffmpeg.source.managed");
      case "custom":
        return t("ffmpeg.source.custom");
      case "system":
        return t("ffmpeg.source.system");
      default:
        return t("ffmpeg.source.notDetected");
    }
  }, [ffmpegStatus.source, t]);

  return (
    <div className="mx-auto max-w-[1100px] pb-24">
      <PageHeader
        eyebrow={t("page.eyebrow")}
        title={t("page.title")}
        description={
          tab === "general"
            ? t("page.description.general")
            : t("page.description.plugins")
        }
        actions={
          tab === "general" ? (
            <Button
              variant={dirty ? "primary" : "secondary"}
              onClick={save}
              loading={saving}
              disabled={!dirty && !saving}
              icon={!saving ? <Save size={15} /> : undefined}
            >
              {dirty ? t("common:actions.saveChanges") : t("common:actions.saved")}
            </Button>
          ) : undefined
        }
      />

      <div className="mb-5 flex w-fit items-center gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
        <SettingsTabButton
          active={tab === "general"}
          onClick={() => onTabChange("general")}
          icon={<SlidersHorizontal size={14} />}
        >
          {t("tabs.general")}
          {dirty && <span className="ml-0.5 h-1.5 w-1.5 rounded-full bg-rec-400" title={t("tabs.unsaved")} />}
        </SettingsTabButton>
        <SettingsTabButton
          active={tab === "plugins"}
          onClick={() => onTabChange("plugins")}
          icon={<Puzzle size={14} />}
        >
          {t("tabs.plugins")}
          <span className="ml-0.5 rounded-md bg-white/[0.06] px-1.5 font-mono text-[10.5px] text-paper/55">
            {bootstrap.plugins.length}
          </span>
        </SettingsTabButton>
      </div>

      {tab === "general" && saveError && (
        <div className="mb-4">
          <ErrorPanel title={t("errors.saveFailed")} message={saveError.message} details={saveError.details} code={saveError.code} />
        </div>
      )}

      {tab === "general" ? (
      <div className="space-y-5">
        <SettingsCard
          title={t("language.title")}
          icon={<Languages size={16} />}
          description={t("language.description")}
        >
          <Field
            label={t("language.label")}
            hint={t("language.current", { language: effectiveLanguage })}
          >
            <select
              value={draft.language}
              aria-label={t("language.label")}
              onChange={(e) => void applyLanguage(e.target.value as LanguagePreference)}
              className="input-base h-10 max-w-xs"
              disabled={changingLanguage}
            >
              <option value="system">{t("language.options.system")}</option>
              <option value="en">{t("language.options.en")}</option>
              <option value="zh-CN">{t("language.options.zhCN")}</option>
            </select>
          </Field>
        </SettingsCard>

        <SettingsCard title={t("recording.title")} icon={<Terminal size={16} />} description={t("recording.description")}>
          <div className="space-y-5">
            <Field
              label={t("recording.outputDir.label")}
              hint={t("recording.outputDir.hint")}
            >
              <div className="flex flex-col gap-2 sm:flex-row">
                <input
                  value={draft.outputDir}
                  onChange={(e) => set("outputDir", e.target.value)}
                  className="input-base flex-1 font-mono text-[12px]"
                  spellCheck={false}
                />
                <Button variant="secondary" onClick={pickOutput} icon={<FolderOpen size={14} />}>
                  {t("common:actions.browse")}
                </Button>
              </div>
            </Field>

            <div className="grid gap-5 sm:grid-cols-2">
              <Field
                label={t("recording.filenameTemplate.label")}
                hint={t("recording.filenameTemplate.hint")}
              >
                <input
                  value={draft.filenameTemplate}
                  onChange={(e) => set("filenameTemplate", e.target.value)}
                  className="input-base font-mono text-[12px]"
                  spellCheck={false}
                />
                <div className="mt-2 truncate rounded-lg border border-white/[0.06] bg-black/20 px-2.5 py-1.5 font-mono text-[10.5px] text-paper/45">
                  {renderTemplatePreview(draft.filenameTemplate || "{date}-{time}-{title}")} .mp4
                </div>
              </Field>
              <div className="grid grid-cols-2 gap-3">
                <Field label={t("recording.maxConcurrent.label")}>
                  <select
                    value={draft.maxConcurrent}
                    onChange={(e) => set("maxConcurrent", Number(e.target.value))}
                    className="input-base h-10"
                  >
                    {[1, 2, 3, 4, 5, 6].map((n) => (
                      <option key={n} value={n}>
                        {t("recording.maxConcurrent.option", { count: n })}
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label={t("recording.segmentSeconds.label")}>
                  <select
                    value={draft.segmentSeconds}
                    onChange={(e) => set("segmentSeconds", Number(e.target.value))}
                    className="input-base h-10"
                  >
                    {[2, 3, 4, 5, 6, 8, 10].map((n) => (
                      <option key={n} value={n}>
                        {t("recording.segmentSeconds.option", { count: n })}
                      </option>
                    ))}
                  </select>
                </Field>
              </div>
            </div>

            <div className="hairline" />
            <SettingRow
              title={t("recording.folderByPlugin.title")}
              description={t("recording.folderByPlugin.description")}
              checked={draft.folderByPlugin}
              onChange={(v) => set("folderByPlugin", v)}
            />
            <SettingRow
              title={t("recording.folderByStreamer.title")}
              description={t("recording.folderByStreamer.description")}
              checked={draft.folderByStreamer}
              onChange={(v) => set("folderByStreamer", v)}
            />
            <div className="hairline" />
            <SettingRow
              title={t("recording.autoReconnect.title")}
              description={t("recording.autoReconnect.description")}
              checked={draft.autoReconnect}
              onChange={(v) => set("autoReconnect", v)}
            />
            <Field
              label={t("recording.resumeWait.label")}
              hint={t("recording.resumeWait.hint")}
            >
              <div className="flex items-center gap-2">
                <input
                  type="number"
                  min={0}
                  max={120}
                  step={1}
                  value={Math.round(draft.resumeWaitSeconds / 60)}
                  disabled={!draft.autoReconnect}
                  onChange={(e) => {
                    const value = Number(e.target.value);
                    const minutes = Number.isFinite(value)
                      ? Math.max(0, Math.min(120, Math.round(value)))
                      : 0;
                    set("resumeWaitSeconds", minutes * 60);
                  }}
                  className="input-base h-10 w-28 font-mono text-[12px] disabled:opacity-45"
                  aria-label={t("recording.resumeWait.label")}
                />
                <span className="text-[12px] text-muted">{t("recording.resumeWait.unit")}</span>
              </div>
            </Field>
          </div>
        </SettingsCard>

        <SettingsCard
          title={t("proxy.title")}
          icon={<Terminal size={16} />}
          description={t("proxy.description")}
        >
          <Field
            label={t("proxy.label")}
            hint={t("proxy.hint")}
          >
            <input
              value={draft.proxy ?? ""}
              onChange={(e) => set("proxy", e.target.value)}
              placeholder="http://127.0.0.1:7897"
              className="input-base flex-1 font-mono text-[12px]"
              spellCheck={false}
            />
          </Field>
        </SettingsCard>

        <SettingsCard title={t("background.title")} icon={<Zap size={16} />} description={t("background.description")}>
          <div className="divide-y divide-white/[0.055]">
            <SettingRow
              title={t("background.closeToTray.title")}
              description={t("background.closeToTray.description")}
              checked={draft.closeToTray}
              onChange={(v) => set("closeToTray", v)}
            />
            <SettingRow
              title={t("background.autostart.title")}
              description={t("background.autostart.description")}
              checked={draft.autostart}
              onChange={(v) => set("autostart", v)}
            />
            <SettingRow
              title={t("background.notifications.title")}
              description={t("background.notifications.description")}
              checked={draft.notifications}
              onChange={(v) => set("notifications", v)}
            />
            <SettingRow
              title={t("background.preventSleep.title")}
              description={t("background.preventSleep.description")}
              checked={draft.preventSleep}
              onChange={(v) => set("preventSleep", v)}
            />
          </div>
        </SettingsCard>

        <SettingsCard
          title={t("updates.title")}
          icon={<DownloadCloud size={16} />}
          description={t("updates.description")}
        >
          <div className="rounded-xl border border-white/[0.07] bg-black/20 p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="flex items-start gap-3">
                <div
                  className={
                    "grid h-10 w-10 shrink-0 place-items-center rounded-xl border " +
                    (appUpdate
                      ? "border-info-400/25 bg-info-400/[0.08] text-info-400"
                      : "border-ok-500/20 bg-ok-500/[0.07] text-ok-400")
                  }
                >
                  <DownloadCloud size={18} />
                </div>
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-display text-[14px] font-semibold text-paper">
                      {t("updates.currentVersion", { version: bootstrap.appVersion })}
                    </span>
                    {appUpdate ? (
                      <Badge tone="info">{t("updates.availableBadge", { version: appUpdate.version })}</Badge>
                    ) : appUpdateChecked ? (
                      <Badge tone="ok">{t("updates.latestBadge")}</Badge>
                    ) : (
                      <Badge tone="neutral">{t("updates.notChecked")}</Badge>
                    )}
                  </div>
                  <div className="mt-1 text-[11.5px] text-muted">
                    {appUpdate
                      ? t("updates.availableHint", { version: appUpdate.version })
                      : appUpdateChecked
                        ? t("updates.latestHint")
                        : t("updates.checkingHint")}
                  </div>
                </div>
              </div>
              <Button
                size="sm"
                variant="secondary"
                onClick={checkAppUpdate}
                loading={checkingAppUpdate}
                icon={!checkingAppUpdate ? <RefreshCw size={12} /> : undefined}
              >
                {t("updates.check")}
              </Button>
            </div>

            {appUpdateError && (
              <div className="mt-3">
                <ErrorPanel message={appUpdateError} compact />
              </div>
            )}

            {appUpdate && (
              <div className="mt-3 rounded-xl border border-info-400/20 bg-info-400/[0.05] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-[12.5px] font-medium text-paper/90">
                      {t("updates.availableTitle", { version: appUpdate.version })}
                    </div>
                    {appUpdate.date && (
                      <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                        {t("updates.publishedAt", { date: appUpdate.date })}
                      </div>
                    )}
                  </div>
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={installAppUpdate}
                    loading={installingAppUpdate}
                    disabled={activeSessionCount > 0}
                    icon={!installingAppUpdate ? <DownloadCloud size={12} /> : undefined}
                  >
                    {t("updates.install")}
                  </Button>
                </div>
                {activeSessionCount > 0 && (
                  <div className="mt-2">
                    <Notice tone="warn">{t("updates.recordingActive", { count: activeSessionCount })}</Notice>
                  </div>
                )}
                {appUpdate.body && (
                  <div className="selectable mt-3 max-h-60 overflow-y-auto rounded-lg border border-white/[0.06] bg-black/25 p-3">
                    <MarkdownContent openLink={openAppUpdateLink}>{appUpdate.body}</MarkdownContent>
                  </div>
                )}
              </div>
            )}

            {appUpdateProgress && appUpdateProgress.phase !== "cancelled" && (
              <div className="mt-3 rounded-xl border border-white/[0.07] bg-black/20 p-3.5">
                <div className="flex items-center justify-between gap-2 text-[11.5px]">
                  <span className="inline-flex items-center gap-2 text-paper/75">
                    {appUpdateProgress.phase === "starting" || appUpdateProgress.phase === "installing" ? (
                      <Spinner size={13} />
                    ) : (
                      <DownloadCloud size={13} className="text-info-400" />
                    )}
                    {appUpdateProgress.phase === "starting"
                      ? t("updates.progress.starting")
                      : appUpdateProgress.phase === "downloading"
                        ? t("updates.progress.downloading")
                        : appUpdateProgress.phase === "ready"
                          ? t("updates.progress.ready")
                          : appUpdateProgress.phase === "waiting"
                            ? t("updates.progress.waiting", {
                                recordings: appUpdateProgress.recordings ?? 0,
                                jobs: appUpdateProgress.editorJobs ?? 0,
                              })
                            : appUpdateProgress.phase === "installing"
                              ? t("updates.progress.installing")
                              : appUpdateProgress.phase === "done"
                                ? t("updates.progress.done")
                                : t("updates.progress.error")}
                  </span>
                  <span className="font-mono text-[10.5px] text-muted">
                    {appUpdateProgress.total && appUpdateProgress.total > 0
                      ? `${formatBytes(appUpdateProgress.downloaded)} / ${formatBytes(appUpdateProgress.total)}`
                      : ""}
                  </span>
                </div>
                {(appUpdateProgress.phase === "downloading" || appUpdateProgress.phase === "starting") && (
                  <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-white/[0.07]">
                    <div
                      className="h-full rounded-full bg-info-400 transition-[width] duration-300"
                      style={{
                        width: `${
                          appUpdateProgress.total && appUpdateProgress.total > 0
                            ? Math.min(
                                100,
                                Math.max(2, (appUpdateProgress.downloaded / appUpdateProgress.total) * 100),
                              )
                            : 5
                        }%`,
                      }}
                    />
                  </div>
                )}
                {appUpdateProgress.phase === "error" && appUpdateProgress.error && (
                  <div className="mt-2 text-[11px] text-rec-400">{appUpdateProgress.error}</div>
                )}
              </div>
            )}

            <div className="mt-4 border-t border-white/[0.055] pt-4">
              <SettingRow
                title={t("updates.autoInstall.title")}
                description={t("updates.autoInstall.description")}
                checked={draft.autoInstallUpdates}
                onChange={(v) => set("autoInstallUpdates", v)}
              />
            </div>
          </div>
        </SettingsCard>

        <SettingsCard
          title={t("ffmpeg.title")}
          icon={<Cpu size={16} />}
          description={t("ffmpeg.description")}
        >
          <div className="rounded-xl border border-white/[0.07] bg-black/20 p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="flex items-start gap-3">
                <div
                  className={
                    "grid h-10 w-10 shrink-0 place-items-center rounded-xl border " +
                    (ffmpegStatus.available
                      ? "border-ok-500/20 bg-ok-500/[0.07] text-ok-400"
                      : "border-warn-400/20 bg-warn-400/[0.07] text-warn-400")
                  }
                >
                  {ffmpegStatus.available ? <CheckCircle2 size={18} /> : <Info size={18} />}
                </div>
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-display text-[14px] font-semibold text-paper">
                      {ffmpegStatus.available ? t("ffmpeg.available") : t("ffmpeg.missing")}
                    </span>
                    <Badge tone={ffmpegStatus.available ? "ok" : "warn"}>{sourceLabel}</Badge>
                  </div>
                  <div className="mt-1 text-[11.5px] text-muted">
                    {ffmpegStatus.available ? (
                      <>
                        <Trans
                          ns="settings"
                          i18nKey="ffmpeg.versionLine"
                          values={{ version: ffmpegStatus.version }}
                          components={{ mono: <span className="font-mono text-paper/70" /> }}
                        />
                        {ffmpegStatus.activeManaged
                          ? t("ffmpeg.managedVersion", { version: ffmpegStatus.activeManaged })
                          : ""}
                      </>
                    ) : (
                      ffmpegStatus.message || t("ffmpeg.missingHint")
                    )}
                  </div>
                  {ffmpegStatus.ffmpegPath && (
                    <div className="mt-1 truncate font-mono text-[10.5px] text-muted/70" title={ffmpegStatus.ffmpegPath}>
                      {ffmpegStatus.ffmpegPath}
                    </div>
                  )}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="secondary" onClick={redetect} loading={redetecting} icon={!redetecting ? <RefreshCw size={12} /> : undefined}>
                  {t("ffmpeg.redetect")}
                </Button>
                <Button
                  size="sm"
                  variant={updateInfo?.updateAvailable ? "primary" : "secondary"}
                  onClick={checkUpdate}
                  loading={checkingUpdate}
                  icon={!checkingUpdate ? <DownloadCloud size={12} /> : undefined}
                >
                  {t("ffmpeg.checkUpdate")}
                </Button>
              </div>
            </div>

            {updateError && (
              <div className="mt-3">
                <ErrorPanel message={updateError} compact />
              </div>
            )}

            {updateInfo && (
              <div className="mt-3 rounded-xl border border-info-400/20 bg-info-400/[0.05] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-[12.5px] font-medium text-paper/90">
                      {updateInfo.updateAvailable
                        ? t("ffmpeg.updateAvailable", { tag: updateInfo.latestTag })
                        : t("ffmpeg.latestInstalled", { tag: updateInfo.latestTag })}
                    </div>
                    <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                      {updateInfo.assetName} · {formatBytes(updateInfo.assetSize)}
                    </div>
                  </div>
                  {updateInfo.updateAvailable ? (
                    <Button size="sm" variant="primary" onClick={downloadUpdate} loading={downloading} icon={!downloading ? <DownloadCloud size={12} /> : undefined}>
                      {t("ffmpeg.downloadInstall")}
                    </Button>
                  ) : (
                    <Badge tone="ok">{t("ffmpeg.latestBadge")}</Badge>
                  )}
                </div>
                <p className="mt-2 text-[11px] leading-relaxed text-muted">
                  {t("ffmpeg.sourceNote")}
                </p>
              </div>
            )}

            {downloading && progress && (
              <div className="mt-3 rounded-xl border border-white/[0.07] bg-black/20 p-3.5">
                <div className="flex items-center justify-between gap-2 text-[11.5px]">
                  <span className="inline-flex items-center gap-2 text-paper/75">
                    {progress.phase === "starting" ? <Spinner size={13} /> : <DownloadCloud size={13} className="text-info-400" />}
                    {progress.phase === "starting"
                      ? t("ffmpeg.download.starting")
                      : progress.phase === "done"
                        ? t("ffmpeg.download.done")
                        : progress.phase === "error"
                          ? t("ffmpeg.download.error")
                          : t("ffmpeg.download.downloading")}
                  </span>
                  <span className="font-mono text-[10.5px] text-muted">
                    {progress.total > 0 ? `${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)}` : ""}
                  </span>
                </div>
                <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-white/[0.07]">
                  <div
                    className="h-full rounded-full bg-info-400 transition-[width] duration-300"
                    style={{
                      width: `${progress.total > 0 ? Math.min(100, Math.max(2, (progress.downloaded / progress.total) * 100)) : 5}%`,
                    }}
                  />
                </div>
                {progress.phase === "error" && progress.error && (
                  <div className="mt-2 text-[11px] text-rec-400">{progress.error}</div>
                )}
              </div>
            )}

            {downloading && !progress?.total && (
              <div className="mt-2 text-[11px] text-muted">{t("ffmpeg.download.sizeNote")}</div>
            )}
          </div>

          <div className="mt-4">
            <Field
              label={t("ffmpeg.customPath.label")}
              hint={t("ffmpeg.customPath.hint")}
            >
              <div className="flex flex-col gap-2 sm:flex-row">
                <input
                  value={customPath}
                  onChange={(e) => setCustomPath(e.target.value)}
                  placeholder="C:\ffmpeg\bin\ffmpeg.exe"
                  className="input-base flex-1 font-mono text-[11.5px]"
                  spellCheck={false}
                />
                <Button size="md" variant="ghost" onClick={pickFfmpeg} icon={<FolderOpen size={14} />}>
                  {t("common:actions.browse")}
                </Button>
                <Button size="md" variant="secondary" onClick={applyCustomPath} loading={applyingCustom}>
                  {t("common:actions.apply")}
                </Button>
              </div>
            </Field>
          </div>

          {ffmpegStatus.managedVersions.length > 0 && (
            <div className="mt-4">
              <div className="mb-2 text-[11.5px] font-medium text-paper/75">{t("ffmpeg.managedTitle")}</div>
              <div className="space-y-1.5">
                {ffmpegStatus.managedVersions.map((m) => (
                  <div
                    key={m.version}
                    className="flex flex-wrap items-center gap-3 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-[12px] text-paper/85">{m.version}</span>
                        {m.active && <Badge tone="ok">{t("ffmpeg.inUse")}</Badge>}
                      </div>
                      <div className="truncate font-mono text-[10px] text-muted/65">{m.ffmpegVersion}</div>
                    </div>
                    {!m.active && m.version !== ffmpegStatus.activeManaged && (
                      <Button size="sm" variant="secondary" onClick={() => useManaged(m.version)}>
                        {t("ffmpeg.useVersion")}
                      </Button>
                    )}
                    {m.active && <span className="text-[10.5px] text-ok-400">{t("ffmpeg.currentEngine")}</span>}
                  </div>
                ))}
              </div>
            </div>
          )}
        </SettingsCard>

        <SettingsCard title={t("about.title")} icon={<Info size={16} />} description={t("about.description")}>
          <div className="space-y-2.5 text-[12px]">
            <AboutRow label={t("about.appVersion")} value={`v${bootstrap.appVersion}`} />
            <AboutRow label={t("about.dataDir")} value={bootstrap.dataDir} mono />
            <AboutRow label={t("about.pluginApi")} value="v1 · QuickJS sandbox" />
            <AboutRow label={t("about.storeTopic")} value="live-recorder-plugin" mono />
            <AboutRow label={t("about.ffmpeg")} value={ffmpegStatus.version ?? t("about.notInstalled")} mono />
            <AboutRow label={t("about.mediaServer")} value={bootstrap.mediaBase} mono />
            <p className="pt-2 text-[11px] leading-relaxed text-muted">
              {t("about.disclaimer")}
            </p>
          </div>
        </SettingsCard>
      </div>
      ) : (
        <div className="space-y-5">
          <PluginsPanel bootstrap={bootstrap} onRefresh={onRefresh} notify={notify} />
        </div>
      )}

      {dirty && tab === "general" && (
        <div className="fixed bottom-0 left-[232px] right-0 z-30 border-t border-white/[0.08] bg-ink-900/95 px-6 py-3 backdrop-blur-md">
          <div className="mx-auto flex max-w-[1100px] items-center justify-between gap-3">
            <span className="text-[12px] text-muted">{t("page.unsavedChanges")}</span>
            <Button variant="primary" size="sm" onClick={save} loading={saving} icon={!saving ? <Save size={13} /> : undefined}>
              {t("common:actions.saveChanges")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

function SettingsTabButton({
  active,
  onClick,
  icon,
  children,
}: {
  active: boolean;
  onClick: () => void;
  icon: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={
        "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12.5px] font-medium transition-colors " +
        (active ? "bg-white/[0.09] text-paper shadow-sm" : "text-muted hover:bg-white/[0.04] hover:text-paper/80")
      }
    >
      {icon}
      {children}
    </button>
  );
}

function SettingsCard({
  title,
  icon,
  description,
  children,
}: {
  title: string;
  icon: React.ReactNode;
  description?: string;
  children: React.ReactNode;
}) {
  return (
    <section className="panel overflow-hidden">
      <div className="flex items-start gap-3 border-b border-white/[0.06] px-5 py-4">
        <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.035] text-paper/60">
          {icon}
        </div>
        <div>
          <h2 className="font-display text-[14px] font-semibold text-paper">{title}</h2>
          {description && <p className="mt-0.5 text-[11.5px] text-muted">{description}</p>}
        </div>
      </div>
      <div className="p-5">{children}</div>
    </section>
  );
}

function SettingRow({
  title,
  description,
  checked,
  onChange,
}: {
  title: string;
  description: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-6 py-3.5 first:pt-0 last:pb-0">
      <div className="min-w-0">
        <div className="text-[12.5px] font-medium text-paper/90">{title}</div>
        <div className="mt-0.5 text-[11.5px] leading-relaxed text-muted">{description}</div>
      </div>
      <Toggle checked={checked} onChange={onChange} label={title} />
    </div>
  );
}

function AboutRow({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex items-start justify-between gap-4">
      <span className="w-[92px] shrink-0 text-muted">{label}</span>
      <span className={"min-w-0 flex-1 break-all text-right text-paper/70 " + (mono ? "font-mono text-[11px]" : "")}>
        {value}
      </span>
    </div>
  );
}
