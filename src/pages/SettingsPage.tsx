import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowLeft,
  Cpu,
  DownloadCloud,
  Globe,
  Puzzle,
  SlidersHorizontal,
  Terminal,
  type LucideIcon,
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
import { cx } from "../lib/format";
import { ErrorPanel, PageHeader } from "../components/ui";
import { PluginsPanel } from "./PluginsPanel";
import { GeneralSection } from "./settings/GeneralSection";
import { ProxySection } from "./settings/ProxySection";
import { RecordingSection } from "./settings/RecordingSection";
import { EngineSection } from "./settings/EngineSection";
import { UpdatesSection } from "./settings/UpdatesSection";

interface SettingsPageProps {
  bootstrap: Bootstrap;
  tab: SettingsTab;
  onTabChange: (tab: SettingsTab) => void;
  onBack: () => void;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

type SectionLabelKey =
  | "sections.general.label"
  | "sections.network.label"
  | "sections.recording.label"
  | "sections.engine.label"
  | "sections.updates.label"
  | "sections.plugins.label";

type SectionDescriptionKey =
  | "sections.general.description"
  | "sections.network.description"
  | "sections.recording.description"
  | "sections.engine.description"
  | "sections.updates.description"
  | "sections.plugins.description";

const SECTIONS: Array<{
  key: SettingsTab;
  icon: LucideIcon;
  labelKey: SectionLabelKey;
  descriptionKey: SectionDescriptionKey;
}> = [
  {
    key: "general",
    icon: SlidersHorizontal,
    labelKey: "sections.general.label",
    descriptionKey: "sections.general.description",
  },
  {
    key: "network",
    icon: Globe,
    labelKey: "sections.network.label",
    descriptionKey: "sections.network.description",
  },
  {
    key: "plugins",
    icon: Puzzle,
    labelKey: "sections.plugins.label",
    descriptionKey: "sections.plugins.description",
  },
  {
    key: "recording",
    icon: Terminal,
    labelKey: "sections.recording.label",
    descriptionKey: "sections.recording.description",
  },
  {
    key: "engine",
    icon: Cpu,
    labelKey: "sections.engine.label",
    descriptionKey: "sections.engine.description",
  },
  {
    key: "updates",
    icon: DownloadCloud,
    labelKey: "sections.updates.label",
    descriptionKey: "sections.updates.description",
  },
];

/** Fields whose text input is saved after a short pause instead of on every keystroke. */
const DEBOUNCED_FIELDS = new Set<keyof Settings>([
  "outputDir",
  "filenameTemplate",
  "ffmpegCustomPath",
  "proxy",
]);
const SAVE_DEBOUNCE_MS = 500;
const PROXY_SCOPES = ["default", "recording", "store", "updates"] as const;

export function SettingsPage({
  bootstrap,
  tab,
  onTabChange,
  onBack,
  onRefresh,
  notify,
}: SettingsPageProps) {
  const { t, i18n } = useTranslation(["settings", "common"]);
  const [draft, setDraft] = useState<Settings>({ ...bootstrap.settings });
  const draftRef = useRef<Settings>(draft);
  const lastSavedRef = useRef<Settings>(bootstrap.settings);
  const pendingSaveRef = useRef<Settings | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const saveInFlightRef = useRef(false);
  const unmountedRef = useRef(false);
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
  const [redetecting, setRedetecting] = useState(false);
  const [changingLanguage, setChangingLanguage] = useState(false);
  const scrollRef = useRef<HTMLElement | null>(null);
  const activeSessionCount = bootstrap.sessions.filter((session) =>
    ["starting", "recording", "reconnecting", "waiting", "finalizing"].includes(session.status),
  ).length;
  const effectiveLanguage =
    bootstrap.resolvedLanguage === "zh-CN" ? t("language.options.zhCN") : t("language.options.en");
  const activeSection = SECTIONS.find((section) => section.key === tab) ?? SECTIONS[0];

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

  // Passwords are write-only and never echoed back by the server; keep the typed
  // transient value so a save response cannot clear the input mid-edit.
  const mergeSaved = (prev: Settings, saved: Settings): Settings => {
    const proxy = { ...saved.proxy };
    for (const scope of PROXY_SCOPES) {
      const transient = prev.proxy[scope]?.password;
      if (transient !== undefined && transient !== null) {
        proxy[scope] = { ...proxy[scope], password: transient };
      }
    }
    return { ...saved, proxy };
  };

  const applyDraft = (next: Settings) => {
    draftRef.current = next;
    setDraft(next);
  };

  const flushSave = async () => {
    if (saveInFlightRef.current) return;
    const snapshot = pendingSaveRef.current;
    if (!snapshot) return;
    pendingSaveRef.current = null;
    saveInFlightRef.current = true;
    setSaving(true);
    try {
      const saved = await api.saveSettings(snapshot);
      if (unmountedRef.current) return;
      const previous = lastSavedRef.current;
      lastSavedRef.current = saved;
      // Only adopt server-normalized values when no newer edit is waiting.
      if (!pendingSaveRef.current) {
        applyDraft(mergeSaved(draftRef.current, saved));
      }
      setSaveError(null);
      const ffmpegChanged =
        saved.ffmpegCustomPath !== previous.ffmpegCustomPath ||
        saved.activeManagedFfmpeg !== previous.activeManagedFfmpeg;
      if (ffmpegChanged) onRefresh();
    } catch (error) {
      if (unmountedRef.current) return;
      setSaveError(normalizeError(error));
    } finally {
      saveInFlightRef.current = false;
      if (!unmountedRef.current) {
        setSaving(false);
        if (pendingSaveRef.current) void flushSave();
      }
    }
  };

  const queueSave = (next: Settings, immediate: boolean) => {
    pendingSaveRef.current = next;
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    if (immediate) {
      void flushSave();
      return;
    }
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void flushSave();
    }, SAVE_DEBOUNCE_MS);
  };

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => {
    const next = { ...draftRef.current, [key]: value };
    applyDraft(next);
    setSaveError(null);
    queueSave(next, !DEBOUNCED_FIELDS.has(key));
  };

  // For values already persisted by their own backend command (language switch,
  // ffmpeg download): update the draft without triggering another save.
  const commitPersisted = <K extends keyof Settings>(key: K, value: Settings[K]) => {
    const next = { ...draftRef.current, [key]: value };
    applyDraft(next);
    lastSavedRef.current = { ...lastSavedRef.current, [key]: value };
    setSaveError(null);
  };

  // Flush pending debounced edits when leaving the settings page.
  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const pending = pendingSaveRef.current;
      if (pending) {
        pendingSaveRef.current = null;
        void api.saveSettings(pending).catch(() => undefined);
      }
    };
  }, []);

  const changeSection = (next: SettingsTab) => {
    if (next === tab) return;
    onTabChange(next);
    scrollRef.current?.scrollTo({ top: 0 });
  };

  const applyLanguage = async (value: LanguagePreference) => {
    setChangingLanguage(true);
    try {
      const result = await api.setLanguage(value);
      await i18n.changeLanguage(result.resolved);
      // Language is persisted by its own command; keep the draft in sync.
      commitPersisted("language", result.preference);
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
      if (path) set("ffmpegCustomPath", path);
    } catch (e) {
      notify("error", normalizeError(e).message);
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
        commitPersisted("activeManagedFfmpeg", status.activeManaged);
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

  const useManaged = (version: string) => {
    set("activeManagedFfmpeg", version);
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
    <>
      <aside className="relative z-20 flex h-full w-[232px] shrink-0 flex-col border-r border-white/[0.065] bg-ink-900/70">
        <div className="flex items-center gap-3 px-5 pb-5 pt-5">
          <button
            type="button"
            onClick={onBack}
            aria-label={t("page.back")}
            title={t("page.back")}
            className="grid h-9 w-9 shrink-0 place-items-center rounded-xl border border-white/[0.07] bg-white/[0.035] text-paper/60 transition-colors hover:border-white/[0.12] hover:bg-white/[0.07] hover:text-paper"
          >
            <ArrowLeft size={16} />
          </button>
          <div className="min-w-0">
            <div className="font-display text-[13px] font-bold uppercase leading-none tracking-[0.14em] text-paper">
              {t("page.title")}
            </div>
            <div className="mt-1 font-mono text-[8.5px] uppercase tracking-[0.2em] text-muted/70">
              {t("page.eyebrow")}
            </div>
          </div>
        </div>

        <nav aria-label={t("sections.navLabel")} className="space-y-1 px-2.5">
          {SECTIONS.map((item) => {
            const Icon = item.icon;
            const active = tab === item.key;
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => changeSection(item.key)}
                aria-current={active ? "page" : undefined}
                className={cx(
                  "group relative flex w-full items-center gap-3 rounded-xl px-3 py-2.5 text-left transition-colors",
                  active
                    ? "bg-white/[0.075] text-paper"
                    : "text-paper/55 hover:bg-white/[0.04] hover:text-paper/85",
                )}
              >
                {active && (
                  <span className="absolute left-0 top-1/2 h-4 w-[2px] -translate-y-1/2 rounded-full bg-rec-500" />
                )}
                <Icon size={16} className={active ? "text-rec-400" : "text-paper/40 group-hover:text-paper/65"} />
                <span className="flex-1 text-[13px] font-medium">{t(item.labelKey)}</span>
                {item.key === "plugins" && (
                  <span className="font-mono text-[10px] text-muted/60">{bootstrap.plugins.length}</span>
                )}
              </button>
            );
          })}
        </nav>

        <div className="mt-auto px-4 pb-4 font-mono text-[9px] uppercase tracking-[0.14em] text-muted/50">
          <div className="flex items-center justify-between">
            <span>v{bootstrap.appVersion}</span>
            <span>Windows · x64</span>
          </div>
        </div>
      </aside>

      <main ref={scrollRef} className="app-backdrop thin-scroll relative flex-1 overflow-y-auto">
        <div className="min-h-full px-6 py-6 lg:px-9 lg:py-7">
          <div className="mx-auto max-w-[1100px] pb-10">
            <PageHeader
              title={t(activeSection.labelKey)}
              description={t(activeSection.descriptionKey)}
              actions={
                <span className="text-[12px] text-muted">
                  {saving ? t("page.saving") : t("common:actions.saved")}
                </span>
              }
            />

            {saveError && (
              <div className="mb-4">
                <ErrorPanel title={t("errors.saveFailed")} message={saveError.message} details={saveError.details} code={saveError.code} />
              </div>
            )}

            {tab === "general" && (
              <div className="space-y-5">
                <GeneralSection
                  draft={draft}
                  set={set}
                  effectiveLanguage={effectiveLanguage}
                  changingLanguage={changingLanguage}
                  onLanguageChange={(value) => void applyLanguage(value)}
                />
              </div>
            )}

            {tab === "network" && (
              <div className="space-y-5">
                <ProxySection draft={draft} set={set} />
              </div>
            )}

            {tab === "recording" && (
              <div className="space-y-5">
                <RecordingSection draft={draft} set={set} onPickOutput={pickOutput} />
              </div>
            )}

            {tab === "engine" && (
              <div className="space-y-5">
                <EngineSection
                  status={ffmpegStatus}
                  sourceLabel={sourceLabel}
                  customPath={draft.ffmpegCustomPath ?? ""}
                  onCustomPathChange={(value) =>
                    set("ffmpegCustomPath", value === "" ? null : value)
                  }
                  selectedManaged={draft.activeManagedFfmpeg}
                  updateInfo={updateInfo}
                  checkingUpdate={checkingUpdate}
                  updateError={updateError}
                  downloading={downloading}
                  progress={progress}
                  redetecting={redetecting}
                  onRedetect={() => void redetect()}
                  onPickFfmpeg={() => void pickFfmpeg()}
                  onCheckUpdate={() => void checkUpdate()}
                  onDownloadUpdate={() => void downloadUpdate()}
                  onUseManaged={useManaged}
                />
              </div>
            )}

            {tab === "updates" && (
              <div className="space-y-5">
                <UpdatesSection
                  draft={draft}
                  set={set}
                  appVersion={bootstrap.appVersion}
                  dataDir={bootstrap.dataDir}
                  mediaBase={bootstrap.mediaBase}
                  ffmpegStatus={ffmpegStatus}
                  appUpdate={appUpdate}
                  appUpdateChecked={appUpdateChecked}
                  checkingAppUpdate={checkingAppUpdate}
                  appUpdateError={appUpdateError}
                  appUpdateProgress={appUpdateProgress}
                  installingAppUpdate={installingAppUpdate}
                  activeSessionCount={activeSessionCount}
                  onCheckAppUpdate={() => void checkAppUpdate()}
                  onInstallAppUpdate={() => void installAppUpdate()}
                  onOpenAppUpdateLink={(href) => void openAppUpdateLink(href)}
                />
              </div>
            )}

            {tab === "plugins" && (
              <div className="space-y-5">
                <PluginsPanel bootstrap={bootstrap} onRefresh={onRefresh} notify={notify} />
              </div>
            )}
          </div>
        </div>
      </main>
    </>
  );
}
