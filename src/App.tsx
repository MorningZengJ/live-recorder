import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Trans, useTranslation } from "react-i18next";
import { AlertTriangle, Loader2, Radio, RotateCw } from "lucide-react";
import type { AppUpdateInfo, Bootstrap, EditJobView, PageKey, SessionView, SettingsTab } from "./lib/types";
import { api, normalizeError } from "./lib/ipc";
import { Sidebar } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";
import { RecordPage } from "./pages/RecordPage";
import { FollowsPage } from "./pages/FollowsPage";
import { WatchPage } from "./pages/WatchPage";
import { LibraryPage } from "./pages/LibraryPage";
import { EditorPage } from "./pages/EditorPage";
import { SettingsPage } from "./pages/SettingsPage";
import { Button, ConfirmDialog, ToastStack, type ToastItem } from "./components/ui";
import appIcon from "../src-tauri/icons/128x128@2x.png";

export default function App() {
  const { t, i18n } = useTranslation(["app", "common"]);
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const [loadError, setLoadError] = useState<{ message: string; details?: string | null; code?: string } | null>(null);
  const [page, setPage] = useState<PageKey>("record");
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("general");
  const [watchId, setWatchId] = useState<string | null>(null);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [confirmQuitOpen, setConfirmQuitOpen] = useState(false);
  const [quitting, setQuitting] = useState(false);
  const [editJobs, setEditJobs] = useState<EditJobView[]>([]);
  const [editorSeed, setEditorSeed] = useState<string[] | null>(null);
  const [pendingNav, setPendingNav] = useState<PageKey | null>(null);
  const [libraryPlayId, setLibraryPlayId] = useState<string | null>(null);
  const mainRef = useRef<HTMLElement | null>(null);
  const toastId = useRef(1);
  const refreshTimer = useRef<number | null>(null);
  const refreshing = useRef(false);
  const queuedRefresh = useRef(false);
  const pageRef = useRef<PageKey>("record");
  pageRef.current = page;
  const settingsReturnRef = useRef<PageKey>("record");
  const editorDirtyRef = useRef(false);

  const notify = useCallback((kind: ToastItem["kind"], message: string) => {
    const id = toastId.current++;
    setToasts((prev) => [...prev.slice(-3), { id, kind, message }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 5200);
  }, []);

  const dismissToast = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const refresh = useCallback(async () => {
    if (refreshing.current) {
      queuedRefresh.current = true;
      return;
    }
    refreshing.current = true;
    try {
      const data = await api.getBootstrap();
      setBootstrap(data);
      setLoadError(null);
    } catch (e) {
      const err = normalizeError(e);
      setLoadError(err);
    } finally {
      refreshing.current = false;
      if (queuedRefresh.current) {
        queuedRefresh.current = false;
        window.setTimeout(() => {
          void refresh();
        }, 60);
      }
    }
  }, []);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current);
    refreshTimer.current = window.setTimeout(() => {
      refreshTimer.current = null;
      void refresh();
    }, 160);
  }, [refresh]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const resolvedLanguage = bootstrap?.resolvedLanguage;
  useEffect(() => {
    if (resolvedLanguage && i18n.resolvedLanguage !== resolvedLanguage) {
      void i18n.changeLanguage(resolvedLanguage);
    }
  }, [resolvedLanguage, i18n]);

  useEffect(() => {
    let disposed = false;
    api
      .editorListJobs()
      .then((list) => {
        if (disposed || !Array.isArray(list)) return;
        // Events may have arrived before the initial list resolved; keep the fresher state.
        setEditJobs((prev) => (prev.length ? prev : list));
      })
      .catch(() => {
        // job list is best-effort; individual jobs still arrive through editor://job
      });
    return () => {
      disposed = true;
    };
  }, []);

  useEffect(() => {
    const onContextMenu = (event: MouseEvent) => {
      const target = event.target;
      if (
        target instanceof Element &&
        target.closest('input, textarea, select, [contenteditable="true"], .selectable')
      ) {
        return;
      }
      event.preventDefault();
    };
    window.addEventListener("contextmenu", onContextMenu);
    return () => window.removeEventListener("contextmenu", onContextMenu);
  }, []);

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const add = async <T,>(event: string, handler: (payload: T) => void) => {
      const unlisten = await listen<T>(event, (e) => handler(e.payload));
      if (disposed) unlisten();
      else unlisteners.push(unlisten);
    };

    const setups = [
      add<SessionView>("sessions://tick", (view) => {
        setBootstrap((prev) => {
          if (!prev) return prev;
          const exists = prev.sessions.some((s) => s.id === view.id);
          return {
            ...prev,
            sessions: exists ? prev.sessions.map((s) => (s.id === view.id ? view : s)) : [view, ...prev.sessions],
          };
        });
      }),
      add<void>("sessions://changed", () => scheduleRefresh()),
      add<SessionView>("sessions://finished", (view) => {
        setBootstrap((prev) => {
          if (!prev) return prev;
          return { ...prev, sessions: prev.sessions.map((s) => (s.id === view.id ? view : s)) };
        });
        if (view.status === "completed") {
          notify("success", t("app:toasts.sessionCompleted", { title: view.title }));
        } else if (view.status === "interrupted") {
          notify(
            "error",
            t("app:toasts.sessionInterrupted", {
              title: view.title,
              error: view.error ?? t("app:toasts.sessionInterruptedFallback"),
            }),
          );
        } else {
          notify(
            "error",
            t("app:toasts.sessionFailed", {
              title: view.title,
              error: view.error ?? t("app:toasts.unknownError"),
            }),
          );
        }
        scheduleRefresh();
      }),
      add<void>("plugins://changed", () => scheduleRefresh()),
      add<void>("library://changed", () => scheduleRefresh()),
      add<void>("follows://changed", () => scheduleRefresh()),
      add<EditJobView>("editor://job", (job) => {
        setEditJobs((prev) => {
          const exists = prev.some((item) => item.id === job.id);
          return exists
            ? prev.map((item) => (item.id === job.id ? job : item))
            : [job, ...prev].slice(0, 24);
        });
        if (job.status !== "succeeded" && job.status !== "failed" && job.status !== "cancelled") return;
        scheduleRefresh();
        const current = pageRef.current;
        if (current === "editor" || current === "library") return;
        if (job.status === "succeeded") {
          notify(
            "success",
            t(job.replaced ? "app:toasts.jobReplaced" : "app:toasts.jobSucceeded", { title: job.title }),
          );
        } else if (job.status === "failed") {
          notify(
            "error",
            t("app:toasts.jobFailed", { title: job.title, error: job.error ?? t("app:toasts.unknownError") }),
          );
        }
      }),
      add<void>("app://confirm-quit", () => setConfirmQuitOpen(true)),
      add<AppUpdateInfo>("app://update-available", (info) => {
        notify("info", t("app:toasts.updateAvailable", { version: info.version }));
      }),
    ];

    void Promise.all(setups);

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current);
    };
  }, [notify, scheduleRefresh, t]);

  const goToPage = useCallback((next: PageKey, sessionId?: string, nextSettingsTab?: SettingsTab) => {
    if (next === "watch" && sessionId) setWatchId(sessionId);
    if (next === "settings") {
      // Remember where the user came from so the settings page can offer a way back.
      if (pageRef.current !== "settings" && pageRef.current !== "editor") {
        settingsReturnRef.current = pageRef.current;
      }
      setSettingsTab(nextSettingsTab ?? "general");
    }
    setPage(next);
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, []);

  const navigate = useCallback(
    (next: PageKey, sessionId?: string, nextSettingsTab?: SettingsTab) => {
      setLibraryPlayId(null);
      if (pageRef.current === "editor" && editorDirtyRef.current && next !== "editor") {
        setPendingNav(next);
        return;
      }
      if (next !== "editor") setEditorSeed(null);
      goToPage(next, sessionId, nextSettingsTab);
    },
    [goToPage],
  );

  const openEditor = useCallback(
    (sourceIds: string[]) => {
      setEditorSeed(sourceIds);
      editorDirtyRef.current = false;
      setLibraryPlayId(null);
      setPendingNav(null);
      goToPage("editor");
    },
    [goToPage],
  );

  const playRecordingFromEditor = useCallback(
    (recordingId: string) => {
      editorDirtyRef.current = false;
      setEditorSeed(null);
      setLibraryPlayId(recordingId);
      setPendingNav(null);
      goToPage("library");
    },
    [goToPage],
  );

  const handleEditorDirtyChange = useCallback((dirty: boolean) => {
    editorDirtyRef.current = dirty;
  }, []);

  const cancelEditorJob = useCallback(
    (id: string) => {
      void api.editorCancelJob(id).catch((error) => notify("error", normalizeError(error).message));
    },
    [notify],
  );

  const confirmQuit = async () => {
    setQuitting(true);
    try {
      await api.quitApp();
    } catch (e) {
      setQuitting(false);
      setConfirmQuitOpen(false);
      notify("error", normalizeError(e).message);
    }
  };

  if (!bootstrap) {
    return (
      <div className="flex h-screen flex-col overflow-hidden bg-ink-950">
        <TitleBar />
        <div className="app-backdrop flex min-h-0 flex-1 flex-col items-center justify-center gap-5 px-6">
          {loadError ? (
            <div className="relative grid h-14 w-14 place-items-center rounded-2xl border border-rec-500/25 bg-rec-500/[0.08]">
              <AlertTriangle size={23} className="text-rec-400" />
            </div>
          ) : (
            <img src={appIcon} alt="" draggable={false} className="h-14 w-14 select-none" />
          )}
          {loadError ? (
            <div className="max-w-md text-center">
              <div className="font-display text-lg font-semibold text-paper">{t("app:initFailed")}</div>
              <p className="mt-1.5 text-[13px] leading-relaxed text-paper/65">{loadError.message}</p>
              {loadError.details && (
                <pre className="selectable mt-3 max-h-40 overflow-auto whitespace-pre-wrap rounded-xl border border-white/[0.07] bg-black/30 p-3 text-left font-mono text-[11px] text-paper/50">
                  {loadError.details}
                </pre>
              )}
              <div className="mt-4 flex justify-center gap-2">
                <Button variant="primary" onClick={() => void refresh()} icon={<RotateCw size={14} />}>
                  {t("common:actions.retry")}
                </Button>
              </div>
            </div>
          ) : (
            <div className="text-center">
              <div className="font-display text-[15px] font-semibold text-paper/90">Live Recorder</div>
              <div className="mt-1 flex items-center gap-2 text-[12px] text-muted">
                <Loader2 size={13} className="animate-spin" />
                {t("app:loading")}
              </div>
            </div>
          )}
        </div>
      </div>
    );
  }

  const activeCount = bootstrap.sessions.filter((s) =>
    ["starting", "recording", "reconnecting", "waiting", "finalizing"].includes(s.status),
  ).length;

  let content: React.ReactNode;
  switch (page) {
    case "follows":
      content = (
        <FollowsPage
          bootstrap={bootstrap}
          onRefresh={scheduleRefresh}
          notify={notify}
        />
      );
      break;
    case "library":
      content = (
        <LibraryPage
          bootstrap={bootstrap}
          jobs={editJobs}
          onCancelJob={cancelEditorJob}
          onRefresh={scheduleRefresh}
          onOpenEditor={openEditor}
          initialRecordingId={libraryPlayId}
          notify={notify}
        />
      );
      break;
    case "editor":
      content = (
        <EditorPage
          bootstrap={bootstrap}
          jobs={editJobs}
          onCancelJob={cancelEditorJob}
          seedSourceIds={editorSeed}
          onSeedConsumed={() => setEditorSeed(null)}
          onDirtyChange={handleEditorDirtyChange}
          onNavigate={navigate}
          onPlayRecording={playRecordingFromEditor}
          notify={notify}
        />
      );
      break;
    case "watch":
      content = watchId ? (
        <WatchPage
          bootstrap={bootstrap}
          sessionId={watchId}
          onBack={() => navigate("record")}
          onNavigate={navigate}
          onRefresh={scheduleRefresh}
          notify={notify}
        />
      ) : (
        <RecordPage
          bootstrap={bootstrap}
          onRefresh={scheduleRefresh}
          notify={notify}
          onNavigate={navigate}
        />
      );
      break;
    case "record":
    default:
      content = (
        <RecordPage
          bootstrap={bootstrap}
          onRefresh={scheduleRefresh}
          notify={notify}
          onNavigate={navigate}
        />
      );
  }

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-ink-950">
      <TitleBar />
      <div className="flex min-h-0 flex-1 overflow-hidden">
        {page === "settings" ? (
          <SettingsPage
            bootstrap={bootstrap}
            tab={settingsTab}
            onTabChange={setSettingsTab}
            onBack={() => navigate(settingsReturnRef.current)}
            onRefresh={scheduleRefresh}
            notify={notify}
          />
        ) : (
          <>
            {page !== "editor" && <Sidebar bootstrap={bootstrap} page={page} onNavigate={navigate} />}
            <main ref={mainRef} className="app-backdrop thin-scroll relative flex-1 overflow-y-auto">
              <div key={page === "watch" ? `watch:${watchId}` : page} className="min-h-full px-6 py-6 lg:px-9 lg:py-7">
                {content}
              </div>
            </main>
          </>
        )}
      </div>
      <ToastStack toasts={toasts} onDismiss={dismissToast} />

      <ConfirmDialog
        open={confirmQuitOpen}
        title={t("app:quit.title")}
        message={
          <Trans
            t={t}
            i18nKey="app:quit.message"
            values={{ count: activeCount }}
            components={{ strong: <strong className="text-paper" /> }}
          />
        }
        confirmLabel={quitting ? t("app:quit.stopping") : t("app:quit.confirm")}
        cancelLabel={t("app:quit.cancel")}
        danger
        busy={quitting}
        onCancel={() => setConfirmQuitOpen(false)}
        onConfirm={confirmQuit}
      />

      <ConfirmDialog
        open={pendingNav !== null}
        title={t("app:unsavedEditor.title")}
        message={t("app:unsavedEditor.message")}
        confirmLabel={t("app:unsavedEditor.confirm")}
        cancelLabel={t("app:unsavedEditor.cancel")}
        danger
        onCancel={() => setPendingNav(null)}
        onConfirm={() => {
          const next = pendingNav;
          setPendingNav(null);
          if (!next) return;
          editorDirtyRef.current = false;
          setEditorSeed(null);
          goToPage(next);
        }}
      />
    </div>
  );
}
