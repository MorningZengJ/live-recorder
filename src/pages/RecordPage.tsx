import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  CirclePlay,
  Clipboard,
  Clock,
  DownloadCloud,
  FolderOpen,
  Heart,
  History,
  Loader2,
  Play,
  Radio,
  RefreshCw,
  RotateCcw,
  Square,
  Trash2,
  Video,
  WifiOff,
  X,
} from "lucide-react";
import type {
  AppErrorShape,
  Bootstrap,
  PageKey,
  RecoveryItem,
  ResolvedStream,
  SessionView,
  SettingsTab,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import {
  formatBytes,
  formatDuration,
  formatLongDuration,
  formatRelative,
  isRecordingStatus,
} from "../lib/format";
import { Badge, Button, ConfirmDialog, EmptyState, ErrorPanel, Notice, PageHeader, Spinner } from "../components/ui";
import { SessionStatusBadge } from "../components/SessionStatusBadge";

interface RecordPageProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onNavigate: (page: PageKey, sessionId?: string, settingsTab?: SettingsTab) => void;
  initialUrl?: string | null;
}

export function RecordPage({ bootstrap, onRefresh, notify, onNavigate, initialUrl }: RecordPageProps) {
  const [url, setUrl] = useState(initialUrl ?? "");
  const [resolving, setResolving] = useState(false);
  const [resolved, setResolved] = useState<ResolvedStream | null>(null);
  const [qualityId, setQualityId] = useState<string | null>(null);
  const [resolveError, setResolveError] = useState<AppErrorShape | null>(null);
  const [startingWatch, setStartingWatch] = useState<"plain" | "watch" | null>(null);
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [recoveryBusy, setRecoveryBusy] = useState<string | null>(null);
  const [discardTarget, setDiscardTarget] = useState<RecoveryItem | null>(null);
  const [followBusy, setFollowBusy] = useState(false);

  useEffect(() => {
    if (initialUrl) {
      setUrl(initialUrl);
      setResolveError(null);
    }
  }, [initialUrl]);

  const sessions = bootstrap.sessions;
  const activeSessions = useMemo(
    () => sessions.filter((s) => s.status === "starting" || s.status === "recording" || s.status === "reconnecting" || s.status === "finalizing"),
    [sessions],
  );
  const recentSessions = useMemo(
    () => sessions.filter((s) => !activeSessions.some((a) => a.id === s.id)).slice(0, 6),
    [sessions, activeSessions],
  );
  const recoveries = bootstrap.recoveries;
  const ffmpegReady = bootstrap.ffmpeg.available;

  const doResolve = async () => {
    const value = url.trim();
    if (!value) {
      setResolveError({ code: "INVALID_INPUT", message: "请先粘贴直播网址" });
      return;
    }
    setResolving(true);
    setResolveError(null);
    setResolved(null);
    try {
      const result = await api.resolveUrl(value);
      setResolved(result);
      setQualityId(result.defaultQualityId ?? result.qualities[0]?.id ?? null);
    } catch (e) {
      setResolveError(normalizeError(e));
    } finally {
      setResolving(false);
    }
  };

  const pasteFromClipboard = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        setUrl(text.trim());
        setResolveError(null);
      } else {
        notify("info", "剪贴板中没有文本");
      }
    } catch {
      notify("error", "无法读取剪贴板，请手动粘贴网址");
    }
  };

  const followUrl = async (target: string) => {
    const value = target.trim();
    if (!value || followBusy) return;
    setFollowBusy(true);
    try {
      const result = await api.followAdd(value);
      if (result.warning) {
        notify("info", result.warning);
      } else {
        notify(
          "success",
          result.created ? `已关注「${result.follow.title}」` : `已更新「${result.follow.title}」`,
        );
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setFollowBusy(false);
    }
  };

  const start = async (watch: boolean) => {
    if (!resolved) return;
    setStartingWatch(watch ? "watch" : "plain");
    try {
      const session = await api.startRecording(resolved.sourceUrl, resolved.pluginId, qualityId);
      notify("success", watch ? "已开始录制，正在打开直播预览" : "已开始录制，可在后台继续");
      onRefresh();
      if (watch) {
        onNavigate("watch", session.id);
      }
    } catch (e) {
      const err = normalizeError(e);
      notify("error", err.message);
    } finally {
      setStartingWatch(null);
    }
  };

  const stopSession = async (session: SessionView) => {
    setStoppingId(session.id);
    try {
      await api.stopRecording(session.id);
      notify("info", "正在停止录制并合成视频…");
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setStoppingId(null);
    }
  };

  const stopAll = async () => {
    try {
      await api.stopAllRecordings();
      notify("info", "正在停止全部录制任务并逐个合成视频…");
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const doRecovery = async (item: RecoveryItem, action: "continue" | "finalize" | "discard") => {
    setRecoveryBusy(item.id);
    try {
      await api.recoveryAction(item.id, action);
      if (action === "discard") {
        notify("success", "已删除未完成的录制分片");
      } else if (action === "finalize") {
        notify("success", "已保存已录部分并加入资料库");
      } else {
        notify("success", "已继续录制");
      }
      setDiscardTarget(null);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRecoveryBusy(null);
    }
  };

  const dismiss = async (id: string) => {
    try {
      await api.dismissSession(id);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const selectedQuality = resolved?.qualities.find((q) => q.id === qualityId) ?? null;
  const resolvedFollowed = resolved
    ? bootstrap.follows.some((f) => f.url === resolved.sourceUrl)
    : false;
  const errorFollowUrl = resolveError?.code === "NOT_LIVE" ? url.trim() : "";
  const errorFollowed =
    errorFollowUrl !== "" && bootstrap.follows.some((f) => f.url === errorFollowUrl);

  return (
    <div className="mx-auto max-w-[1180px]">
      <PageHeader
        eyebrow="Capture desk"
        title="录制直播"
        description="粘贴任意直播网址，由已安装的插件解析流地址。录制在 Rust 后台运行，关闭窗口也不会中断。"
        actions={
          activeSessions.length > 0 ? (
            <Button variant="ghost" size="sm" icon={<Square size={13} />} onClick={stopAll}>
              停止全部
            </Button>
          ) : undefined
        }
      />

      {!ffmpegReady && (
        <Notice tone="warn" className="mb-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <span>未检测到可用的 ffmpeg，暂时无法开始录制。插件解析与资料库仍可正常使用。</span>
            <Button size="sm" variant="secondary" onClick={() => onNavigate("settings")} icon={<DownloadCloud size={13} />}>
              前往设置下载
            </Button>
          </div>
        </Notice>
      )}

      {/* Capture bar */}
      <div className="panel relative overflow-hidden p-5 sm:p-6">
        <div className="pointer-events-none absolute -right-24 -top-24 h-64 w-64 rounded-full bg-rec-500/[0.06] blur-3xl" />
        <div className="relative">
          <div className="mb-3 flex items-center gap-2 text-[11px] font-medium uppercase tracking-[0.16em] text-muted">
            <Radio size={13} className="text-rec-400" />
            Stream URL
          </div>
          <div className="flex flex-col gap-2.5 sm:flex-row">
            <div className="relative flex-1">
              <Radio size={17} className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted/80" />
              <input
                value={url}
                onChange={(e) => {
                  setUrl(e.target.value);
                  if (resolveError) setResolveError(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !resolving) doResolve();
                }}
                placeholder="https://www.example.com/live/..."
                disabled={resolving}
                spellCheck={false}
                className="input-base h-[46px] pl-10 pr-[92px] font-mono text-[13px]"
              />
              <button
                type="button"
                onClick={pasteFromClipboard}
                className="absolute right-2 top-1/2 inline-flex -translate-y-1/2 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[11.5px] text-muted transition-colors hover:bg-white/[0.06] hover:text-paper"
              >
                <Clipboard size={13} />
                粘贴
              </button>
            </div>
            <Button
              variant="primary"
              size="lg"
              onClick={doResolve}
              loading={resolving}
              disabled={!url.trim()}
              icon={!resolving ? <ArrowRight size={16} /> : undefined}
              className="h-[46px] min-w-[126px]"
            >
              {resolving ? "正在解析…" : "解析网址"}
            </Button>
          </div>
          <div className="mt-2.5 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px] text-muted">
            <span>由已安装插件按优先级解析，应用本身不包含任何站点规则。</span>
            <button
              type="button"
              onClick={() => onNavigate("settings", undefined, "plugins")}
              className="inline-flex items-center gap-1 text-paper/55 underline decoration-white/15 underline-offset-2 transition-colors hover:text-paper"
            >
              管理插件
              <ArrowRight size={11} />
            </button>
          </div>
        </div>
      </div>

      {resolving && (
        <div className="panel mt-4 flex items-center gap-4 p-5">
          <div className="h-[72px] w-[72px] shrink-0 rounded-xl skeleton" />
          <div className="flex-1 space-y-2.5">
            <div className="h-4 w-1/3 rounded skeleton" />
            <div className="h-3 w-1/4 rounded skeleton" />
            <div className="h-3 w-1/2 rounded skeleton" />
          </div>
        </div>
      )}

      {resolveError && !resolving && (
        <div className="mt-4">
          <ErrorPanel
            title="解析失败"
            message={resolveError.message}
            details={resolveError.details}
            code={resolveError.code}
            action={
              <>
                {resolveError.code === "NOT_LIVE" && errorFollowUrl !== "" && (
                  <Button
                    size="sm"
                    variant={errorFollowed ? "ghost" : "secondary"}
                    onClick={() => followUrl(errorFollowUrl)}
                    loading={followBusy}
                    disabled={errorFollowed || followBusy}
                    icon={
                      !followBusy ? (
                        <Heart size={13} fill={errorFollowed ? "currentColor" : "none"} />
                      ) : undefined
                    }
                  >
                    {errorFollowed ? "已关注" : "仍然关注"}
                  </Button>
                )}
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() => onNavigate("settings", undefined, "plugins")}
                >
                  插件设置
                </Button>
                <Button size="sm" variant="ghost" onClick={doResolve}>
                  重试
                </Button>
              </>
            }
          />
        </div>
      )}

      {resolved && !resolving && (
        <div className="panel mt-4 overflow-hidden animate-fade-up">
          <div className="flex flex-col gap-4 p-5 sm:flex-row">
            <div className="relative h-[96px] w-full shrink-0 overflow-hidden rounded-xl border border-white/[0.07] bg-gradient-to-br from-ink-700 to-ink-850 sm:h-[96px] sm:w-[148px]">
              {resolved.avatarUrl ? (
                <img
                  src={resolved.avatarUrl}
                  alt=""
                  className="h-full w-full object-cover"
                  onError={(e) => {
                    (e.currentTarget as HTMLImageElement).style.display = "none";
                  }}
                />
              ) : (
                <div className="grid h-full w-full place-items-center text-paper/25">
                  <Video size={30} />
                </div>
              )}
              <div className="absolute left-2 top-2">
                <Badge tone="rec" dot>
                  LIVE
                </Badge>
              </div>
            </div>
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0">
                  <h2 className="selectable truncate font-display text-[19px] font-semibold tracking-tight text-paper">
                    {resolved.title}
                  </h2>
                  <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted">
                    {resolved.author && <span className="text-paper/70">{resolved.author}</span>}
                    <span className="inline-flex items-center gap-1.5">
                      <span className="h-1 w-1 rounded-full bg-muted/60" />
                      {resolved.pluginName} · v{resolved.pluginVersion}
                    </span>
                    <span className="font-mono text-[10.5px] text-muted/70">解析于 {formatRelative(resolved.resolvedAt)}</span>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Badge tone="ok">已解析</Badge>
                  <Button
                    size="sm"
                    variant={resolvedFollowed ? "ghost" : "secondary"}
                    onClick={() => followUrl(resolved.sourceUrl)}
                    loading={followBusy}
                    disabled={resolvedFollowed || followBusy}
                    icon={
                      !followBusy ? (
                        <Heart size={13} fill={resolvedFollowed ? "currentColor" : "none"} />
                      ) : undefined
                    }
                  >
                    {resolvedFollowed ? "已关注" : "关注"}
                  </Button>
                </div>
              </div>
              <div className="mt-4 flex flex-wrap items-end justify-between gap-3">
                <div className="flex items-end gap-3">
                  <label className="block">
                    <span className="mb-1.5 block text-[11px] text-muted">画质</span>
                    <select
                      value={qualityId ?? ""}
                      onChange={(e) => setQualityId(e.target.value)}
                      className="input-base h-9 w-[150px] py-0 pr-8 text-[12.5px]"
                    >
                      {resolved.qualities.map((q) => (
                        <option key={q.id} value={q.id}>
                          {q.label} {q.protocol !== "auto" ? `· ${q.protocol.toUpperCase()}` : ""}
                        </option>
                      ))}
                    </select>
                  </label>
                  <div className="pb-1.5 text-[11.5px] text-muted">
                    {resolved.qualities.length} 个可用画质
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="secondary"
                    onClick={() => start(true)}
                    loading={startingWatch === "watch"}
                    disabled={!ffmpegReady || startingWatch !== null}
                    icon={<CirclePlay size={16} />}
                  >
                    边看边录
                  </Button>
                  <Button
                    variant="primary"
                    onClick={() => start(false)}
                    loading={startingWatch === "plain"}
                    disabled={!ffmpegReady || startingWatch !== null}
                    icon={<span className="h-2 w-2 rounded-full bg-white" />}
                  >
                    开始录制
                  </Button>
                </div>
              </div>
            </div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.05] bg-black/15 px-5 py-2.5 text-[11px] text-muted">
            <span className="inline-flex items-center gap-1.5">
              <CheckCircle2 size={12} className="text-ok-400" />
              录制将原样封装为 HLS 分片，停止后优先无损合成；若音轨参数异常，仅重编码音频或保留视频流
            </span>
            {selectedQuality && <span className="font-mono">quality={selectedQuality.id}</span>}
          </div>
        </div>
      )}

      {recoveries.length > 0 && (
        <section className="mt-8">
          <div className="mb-3 flex items-center justify-between">
            <div className="flex items-center gap-2">
              <History size={15} className="text-warn-400" />
              <h2 className="font-display text-[15px] font-semibold text-paper">待恢复的录制</h2>
              <Badge tone="warn">{recoveries.length}</Badge>
            </div>
            <span className="text-[11.5px] text-muted">分片仍保留在本地，不会自动删除</span>
          </div>
          <div className="space-y-2.5">
            {recoveries.map((item) => (
              <div key={item.id} className="panel flex flex-col gap-3 p-4 sm:flex-row sm:items-center">
                <div className="grid h-10 w-10 shrink-0 place-items-center rounded-xl border border-warn-400/20 bg-warn-400/[0.07] text-warn-400">
                  <WifiOff size={17} />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="truncate text-[13.5px] font-medium text-paper">{item.title}</div>
                    <Badge tone="warn">{item.error ? "录制中断" : "未完成"}</Badge>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-[11px] text-muted">
                    <span>{formatLongDuration(item.durationMs)}</span>
                    <span>{formatBytes(item.sizeBytes)}</span>
                    <span>{item.segmentCount} 个分片 · {item.runs} 段</span>
                    <span>{item.pluginName}</span>
                  </div>
                  {item.error && <div className="mt-1 line-clamp-1 text-[11.5px] text-warn-400/80">{item.error}</div>}
                </div>
                <div className="flex shrink-0 flex-wrap items-center gap-2">
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => doRecovery(item, "continue")}
                    loading={recoveryBusy === item.id}
                    disabled={recoveryBusy !== null}
                    icon={<Play size={12} />}
                  >
                    继续录制
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => doRecovery(item, "finalize")}
                    disabled={recoveryBusy !== null}
                    icon={<CheckCircle2 size={12} />}
                  >
                    保存已录部分
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setDiscardTarget(item)}
                    disabled={recoveryBusy !== null}
                    icon={<Trash2 size={12} />}
                  >
                    丢弃
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      <section className="mt-8">
        <div className="mb-3 flex items-end justify-between">
          <div className="flex items-center gap-2">
            <h2 className="font-display text-[15px] font-semibold text-paper">进行中</h2>
            {activeSessions.length > 0 && <Badge tone="rec">{activeSessions.length}</Badge>}
          </div>
          {activeSessions.length === 0 && sessions.length > 0 && (
            <span className="text-[11.5px] text-muted">最近任务</span>
          )}
        </div>

        {activeSessions.length > 0 ? (
          <div className="grid gap-3 xl:grid-cols-2">
            {activeSessions.map((session) => (
              <SessionCard
                key={session.id}
                session={session}
                stopping={stoppingId === session.id}
                recovery={recoveries.find((r) => r.id === session.id) ?? null}
                onWatch={() => onNavigate("watch", session.id)}
                onStop={() => stopSession(session)}
                onDismiss={() => dismiss(session.id)}
                recoveryBusy={recoveryBusy === session.id}
                onRecovery={(action) => {
                  const rec = recoveries.find((r) => r.id === session.id);
                  if (rec) doRecovery(rec, action);
                }}
                notify={notify}
                onRefresh={onRefresh}
                onNavigate={onNavigate}
              />
            ))}
          </div>
        ) : (
          <div className="panel">
            <EmptyState
              icon={<Radio size={26} />}
              title="还没有正在录制的直播"
              description="从上方解析一个直播网址即可开始。插件可以随时安装、更新或热重载，不会打断正在进行的录制。"
              action={
                <Button
                  variant="secondary"
                  onClick={() => onNavigate("settings", undefined, "plugins")}
                  icon={<DownloadCloud size={15} />}
                >
                  安装解析插件
                </Button>
              }
            />
          </div>
        )}
      </section>

      {recentSessions.length > 0 && (
        <section className="mt-8">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="font-display text-[15px] font-semibold text-paper">本次任务记录</h2>
            <button
              type="button"
              onClick={() => onNavigate("library")}
              className="inline-flex items-center gap-1 text-[11.5px] text-muted transition-colors hover:text-paper"
            >
              打开资料库
              <ArrowRight size={12} />
            </button>
          </div>
          <div className="space-y-2">
            {recentSessions.map((session) => (
              <SessionCard
                key={session.id}
                session={session}
                compact
                stopping={false}
                recovery={recoveries.find((r) => r.id === session.id) ?? null}
                onWatch={() => onNavigate("watch", session.id)}
                onStop={() => undefined}
                onDismiss={() => dismiss(session.id)}
                recoveryBusy={recoveryBusy === session.id}
                onRecovery={(action) => {
                  const rec = recoveries.find((r) => r.id === session.id);
                  if (rec) doRecovery(rec, action);
                }}
                notify={notify}
                onRefresh={onRefresh}
                onNavigate={onNavigate}
              />
            ))}
          </div>
        </section>
      )}

      {bootstrap.library.length > 0 && activeSessions.length === 0 && recentSessions.length === 0 && (
        <section className="mt-8">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="font-display text-[15px] font-semibold text-paper">最近录制</h2>
            <button
              type="button"
              onClick={() => onNavigate("library")}
              className="inline-flex items-center gap-1 text-[11.5px] text-muted transition-colors hover:text-paper"
            >
              全部 {bootstrap.library.length} 个
              <ArrowRight size={12} />
            </button>
          </div>
          <div className="grid gap-2.5 sm:grid-cols-2 xl:grid-cols-4">
            {bootstrap.library.slice(0, 4).map((rec) => (
              <button
                key={rec.id}
                type="button"
                onClick={() => onNavigate("library")}
                className="panel-flat group overflow-hidden text-left transition-colors hover:border-white/[0.14] hover:bg-white/[0.045]"
              >
                <div className="flex items-center gap-3 p-3">
                  <div className="grid h-10 w-10 shrink-0 place-items-center rounded-lg bg-white/[0.05] text-paper/45 group-hover:text-rec-400">
                    <Video size={17} />
                  </div>
                  <div className="min-w-0">
                    <div className="truncate text-[12.5px] font-medium text-paper/85">{rec.title}</div>
                    <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                      {formatDuration(rec.durationMs)} · {formatBytes(rec.sizeBytes)}
                    </div>
                  </div>
                </div>
              </button>
            ))}
          </div>
        </section>
      )}

      <ConfirmDialog
        open={discardTarget !== null}
        title="丢弃未完成的录制？"
        message={
          <span>
            将永久删除「{discardTarget?.title}」的 {discardTarget?.segmentCount ?? 0} 个分片，此操作无法撤销。
            如果只想保留已录内容，请选择“保存已录部分”。
          </span>
        }
        confirmLabel="丢弃分片"
        danger
        busy={recoveryBusy === discardTarget?.id}
        onCancel={() => setDiscardTarget(null)}
        onConfirm={() => {
          if (discardTarget) doRecovery(discardTarget, "discard");
        }}
      />
    </div>
  );
}

interface SessionCardProps {
  session: SessionView;
  compact?: boolean;
  stopping: boolean;
  recovery: RecoveryItem | null;
  recoveryBusy: boolean;
  onWatch: () => void;
  onStop: () => void;
  onDismiss: () => void;
  onRecovery: (action: "continue" | "finalize" | "discard") => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onRefresh: () => void;
  onNavigate: (page: PageKey, sessionId?: string) => void;
}

function SessionCard({
  session,
  compact = false,
  stopping,
  recovery,
  recoveryBusy,
  onWatch,
  onStop,
  onDismiss,
  onRecovery,
  notify,
  onRefresh,
  onNavigate,
}: SessionCardProps) {
  const [showDetails, setShowDetails] = useState(false);
  const active = isRecordingStatus(session.status);
  const finalizing = session.status === "finalizing";
  const completed = session.status === "completed";
  const interrupted = session.status === "interrupted" || session.status === "failed";

  if (compact) {
    return (
      <div className="panel-flat flex flex-wrap items-center gap-3 px-4 py-3">
        <SessionStatusBadge status={session.status} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-[12.5px] font-medium text-paper/90">{session.title}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-x-3 font-mono text-[10.5px] text-muted">
            <span>{formatDuration(session.elapsedMs)}</span>
            <span>{formatBytes(session.sizeBytes)}</span>
            <span>{session.qualityLabel}</span>
            <span>{session.pluginName}</span>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {(session.previewUrl || session.playbackUrl) && (
            <Button size="sm" variant="ghost" onClick={onWatch} icon={<Play size={12} />}>
              观看
            </Button>
          )}
          {completed && session.recordingId && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => api.libraryRevealFile(session.recordingId!).catch((e) => notify("error", normalizeError(e).message))}
              icon={<FolderOpen size={12} />}
            >
              文件
            </Button>
          )}
          {!active && !finalizing && (
            <Button size="sm" variant="ghost" onClick={onDismiss} aria-label="清除记录">
              <X size={13} />
            </Button>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="panel relative overflow-hidden p-5">
      {(session.status === "recording" || session.status === "reconnecting") && (
        <div className="absolute inset-x-0 top-0 h-px bg-gradient-to-r from-transparent via-rec-500/70 to-transparent" />
      )}
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <SessionStatusBadge status={session.status} />
            {session.reconnectAttempt > 0 && session.status === "reconnecting" && (
              <span className="font-mono text-[10.5px] text-warn-400/80">{session.reconnectAttempt}/3</span>
            )}
          </div>
          <h3 className="mt-2 truncate font-display text-[16px] font-semibold tracking-tight text-paper">
            {session.title}
          </h3>
          <div className="mt-0.5 truncate text-[11.5px] text-muted">
            {session.author ? `${session.author} · ` : ""}
            {session.pluginName} · {session.qualityLabel}
          </div>
        </div>
        <div className="shrink-0 text-right">
          <div className="font-mono text-[20px] font-medium tabular-nums leading-none tracking-tight text-paper">
            {formatDuration(session.elapsedMs)}
          </div>
          <div className="mt-1 text-[10.5px] uppercase tracking-wider text-muted">
            {finalizing ? "合成中" : active ? "已录制" : "时长"}
          </div>
        </div>
      </div>

      <div className="mt-4 grid grid-cols-3 gap-2">
        <MiniStat label="文件大小" value={formatBytes(session.sizeBytes)} icon={<DownloadCloud size={12} />} />
        <MiniStat
          label="编码速度"
          value={session.speed ?? (finalizing ? "合成中" : session.status === "starting" ? "启动中" : "—")}
          icon={<Activity size={12} />}
        />
        <MiniStat label="录制段" value={`${session.runs} 段`} icon={<RotateCcw size={12} />} />
      </div>

      {active && (
        <div className="mt-3 flex items-center gap-2 rounded-lg border border-white/[0.055] bg-black/20 px-3 py-2">
          <span className="live-dot shrink-0" />
          <span className="min-w-0 flex-1 truncate text-[11.5px] text-paper/65">
            {session.status === "starting"
              ? "正在拉取直播流，等待首个分片…"
              : session.status === "reconnecting"
                ? session.error ?? "连接中断，正在尝试重新解析并重连…"
                : session.previewUrl
                  ? "直播分片持续写入，可随时打开预览观看"
                  : "录制进行中"}
          </span>
          {session.previewUrl && (
            <button
              type="button"
              onClick={onWatch}
              className="shrink-0 text-[11.5px] font-medium text-rec-400 transition-colors hover:text-rec-500"
            >
              观看
            </button>
          )}
        </div>
      )}

      {finalizing && (
        <div className="mt-3 flex items-center gap-2 rounded-lg border border-info-400/15 bg-info-400/[0.05] px-3 py-2 text-[11.5px] text-info-400">
          <Spinner size={13} />
          正在无损合成视频，请稍候。此时分片仍在本地保留。
        </div>
      )}

      {session.error && !active && (session.status === "interrupted" || session.status === "failed") && (
        <div className="mt-3">
          <ErrorPanel
            message={session.error}
            details={showDetails ? session.errorDetails : null}
            compact
            action={
              <>
                {recovery && (
                  <>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => onRecovery("continue")}
                      loading={recoveryBusy}
                      icon={<Play size={12} />}
                    >
                      继续录制
                    </Button>
                    <Button size="sm" variant="secondary" onClick={() => onRecovery("finalize")} disabled={recoveryBusy}>
                      保存已录部分
                    </Button>
                  </>
                )}
                {session.errorDetails && (
                  <button
                    type="button"
                    className="text-[11px] text-paper/55 underline decoration-white/20 underline-offset-2 hover:text-paper"
                    onClick={() => setShowDetails((v) => !v)}
                  >
                    {showDetails ? "收起详情" : "查看详情"}
                  </button>
                )}
              </>
            }
          />
        </div>
      )}

      <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          {active && (
            <>
              <Button size="sm" variant="secondary" onClick={onWatch} icon={<Play size={12} />}>
                边看边录
              </Button>
              <Button
                size="sm"
                variant="outline-danger"
                onClick={onStop}
                loading={stopping}
                icon={!stopping ? <Square size={11} fill="currentColor" /> : undefined}
              >
                停止并保存
              </Button>
            </>
          )}
          {finalizing && (
            <div className="inline-flex items-center gap-2 text-[11.5px] text-muted">
              <Loader2 size={13} className="animate-spin" />
              完成后自动加入资料库
            </div>
          )}
          {completed && (
            <>
              <Button size="sm" variant="secondary" onClick={onWatch} icon={<Play size={12} />}>
                观看成片
              </Button>
              {session.recordingId && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() =>
                    api
                      .libraryRevealFile(session.recordingId!)
                      .catch((e) => notify("error", normalizeError(e).message))
                  }
                  icon={<FolderOpen size={12} />}
                >
                  所在文件夹
                </Button>
              )}
              <Button size="sm" variant="ghost" onClick={() => onNavigate("library")} icon={<Video size={12} />}>
                资料库
              </Button>
            </>
          )}
          {interrupted && <span className="text-[11.5px] text-muted">可恢复的分片保留在本地</span>}
        </div>
        <div className="flex items-center gap-1.5">
          {interrupted && (
            <Button size="sm" variant="ghost" onClick={onDismiss} title="从本次任务列表移除">
              清除记录
            </Button>
          )}
          {completed && (
            <Button size="sm" variant="ghost" onClick={onDismiss} title="从本次任务列表移除">
              <X size={13} />
            </Button>
          )}
        </div>
      </div>
      {session.error && active && (
        <div className="mt-2 text-[11px] text-warn-400/80">{session.error}</div>
      )}
    </div>
  );
}

function MiniStat({ label, value, icon }: { label: string; value: string; icon: React.ReactNode }) {
  return (
    <div className="rounded-lg border border-white/[0.055] bg-white/[0.022] px-2.5 py-2">
      <div className="flex items-center gap-1 text-[10px] uppercase tracking-wider text-muted">
        {icon}
        {label}
      </div>
      <div className="mt-0.5 truncate font-mono text-[12px] tabular-nums text-paper/85">{value}</div>
    </div>
  );
}
