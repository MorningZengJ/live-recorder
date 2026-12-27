import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Loader2, Radio, RotateCw } from "lucide-react";
import type { Bootstrap, EditJobView, PageKey, SessionView, SettingsTab } from "./lib/types";
import { api, normalizeError } from "./lib/ipc";
import { Sidebar } from "./components/Sidebar";
import { RecordPage } from "./pages/RecordPage";
import { FollowsPage } from "./pages/FollowsPage";
import { WatchPage } from "./pages/WatchPage";
import { LibraryPage } from "./pages/LibraryPage";
import { EditorPage } from "./pages/EditorPage";
import { SettingsPage } from "./pages/SettingsPage";
import { Button, ConfirmDialog, ToastStack, type ToastItem } from "./components/ui";

export default function App() {
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const [loadError, setLoadError] = useState<{ message: string; details?: string | null; code?: string } | null>(null);
  const [page, setPage] = useState<PageKey>("record");
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("general");
  const [watchId, setWatchId] = useState<string | null>(null);
  const [pendingRecordUrl, setPendingRecordUrl] = useState<string | null>(null);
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
          notify("success", `「${view.title}」已录制完成并加入资料库`);
        } else if (view.status === "interrupted") {
          notify("error", `「${view.title}」录制中断：${view.error ?? "已保留未合成分片"}`);
        } else {
          notify("error", `「${view.title}」录制失败：${view.error ?? "未知错误"}`);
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
          notify("success", `「${job.title}」${job.replaced ? "已替换原录制" : "已导出并加入资料库"}`);
        } else if (job.status === "failed") {
          notify("error", `「${job.title}」导出失败：${job.error ?? "未知错误"}`);
        }
      }),
      add<void>("app://confirm-quit", () => setConfirmQuitOpen(true)),
    ];

    void Promise.all(setups);

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current);
    };
  }, [notify, scheduleRefresh]);

  const goToPage = useCallback((next: PageKey, sessionId?: string, nextSettingsTab?: SettingsTab) => {
    if (next === "watch" && sessionId) setWatchId(sessionId);
    setPendingRecordUrl(null);
    if (next === "settings") setSettingsTab(nextSettingsTab ?? "general");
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

  const openRecordWithUrl = useCallback((url: string) => {
    setPendingRecordUrl(url);
    setPage("record");
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, []);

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
      <div className="app-backdrop flex h-screen flex-col items-center justify-center gap-5 px-6">
        <div className="relative grid h-14 w-14 place-items-center rounded-2xl border border-rec-500/25 bg-rec-500/[0.08]">
          {loadError ? (
            <AlertTriangle size={23} className="text-rec-400" />
          ) : (
            <>
              <span className="absolute h-9 w-9 rounded-full border border-rec-500/30" />
              <span className="h-3.5 w-3.5 animate-pulse rounded-full bg-rec-500" />
            </>
          )}
        </div>
        {loadError ? (
          <div className="max-w-md text-center">
            <div className="font-display text-lg font-semibold text-paper">应用初始化失败</div>
            <p className="mt-1.5 text-[13px] leading-relaxed text-paper/65">{loadError.message}</p>
            {loadError.details && (
              <pre className="selectable mt-3 max-h-40 overflow-auto whitespace-pre-wrap rounded-xl border border-white/[0.07] bg-black/30 p-3 text-left font-mono text-[11px] text-paper/50">
                {loadError.details}
              </pre>
            )}
            <div className="mt-4 flex justify-center gap-2">
              <Button variant="primary" onClick={() => void refresh()} icon={<RotateCw size={14} />}>
                重试
              </Button>
            </div>
          </div>
        ) : (
          <div className="text-center">
            <div className="font-display text-[15px] font-semibold text-paper/90">Live Recorder</div>
            <div className="mt-1 flex items-center gap-2 text-[12px] text-muted">
              <Loader2 size={13} className="animate-spin" />
              正在加载插件与录制状态…
            </div>
          </div>
        )}
      </div>
    );
  }

  const activeCount = bootstrap.sessions.filter((s) =>
    ["starting", "recording", "reconnecting", "finalizing"].includes(s.status),
  ).length;

  let content: React.ReactNode;
  switch (page) {
    case "follows":
      content = (
        <FollowsPage
          bootstrap={bootstrap}
          onRefresh={scheduleRefresh}
          notify={notify}
          onRecordUrl={openRecordWithUrl}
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
    case "settings":
      content = (
        <SettingsPage
          bootstrap={bootstrap}
          tab={settingsTab}
          onTabChange={setSettingsTab}
          onRefresh={scheduleRefresh}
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
          initialUrl={pendingRecordUrl}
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
          initialUrl={pendingRecordUrl}
        />
      );
  }

  return (
    <div className="flex h-screen overflow-hidden bg-ink-950">
      {page !== "editor" && <Sidebar bootstrap={bootstrap} page={page} onNavigate={navigate} />}
      <main ref={mainRef} className="app-backdrop thin-scroll relative flex-1 overflow-y-auto">
        <div key={page === "watch" ? `watch:${watchId}` : page} className="min-h-full px-6 py-6 lg:px-9 lg:py-7">
          {content}
        </div>
      </main>
      <ToastStack toasts={toasts} onDismiss={dismissToast} />

      <ConfirmDialog
        open={confirmQuitOpen}
        title="停止录制并退出？"
        message={
          <span>
            当前有 <strong className="text-paper">{activeCount}</strong> 个录制任务。退出前会先停止录制、写完全部分片并尝试合成视频，可能需要等待一段时间。
            <br />
            <br />
            请勿在合成过程中强制结束进程，否则未完成的录制需要在下次启动时恢复。
          </span>
        }
        confirmLabel={quitting ? "正在停止…" : "停止并退出"}
        cancelLabel="继续录制"
        danger
        busy={quitting}
        onCancel={() => setConfirmQuitOpen(false)}
        onConfirm={confirmQuit}
      />

      <ConfirmDialog
        open={pendingNav !== null}
        title="放弃未保存的剪辑？"
        message="离开剪辑台后，尚未导出的时间线改动会丢失。已导出的成片不受影响。"
        confirmLabel="放弃并离开"
        cancelLabel="继续编辑"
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
