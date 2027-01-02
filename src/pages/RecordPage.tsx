import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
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
  StreamQuality,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import {
  formatBytes,
  formatDuration,
  formatLongDuration,
  formatRelative,
  isRecordingStatus,
} from "../lib/format";
import { Badge, Button, ConfirmDialog, EmptyState, ErrorPanel, Notice, PageHeader } from "../components/ui";
import { SessionStatusBadge } from "../components/SessionStatusBadge";
import { FinalizeProgressPanel } from "../components/FinalizeProgress";

interface RecordPageProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onNavigate: (page: PageKey, sessionId?: string, settingsTab?: SettingsTab) => void;
}

export function RecordPage({ bootstrap, onRefresh, notify, onNavigate }: RecordPageProps) {
  const { t } = useTranslation(["record", "common"]);
  const [url, setUrl] = useState("");
  const [resolving, setResolving] = useState(false);
  const [resolved, setResolved] = useState<ResolvedStream | null>(null);
  const [qualityId, setQualityId] = useState<string | null>(null);
  const [resolveError, setResolveError] = useState<AppErrorShape | null>(null);
  const [startingWatch, setStartingWatch] = useState<"plain" | "watch" | null>(null);
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [recoveryBusy, setRecoveryBusy] = useState<string | null>(null);
  const [discardTarget, setDiscardTarget] = useState<RecoveryItem | null>(null);
  const [followBusy, setFollowBusy] = useState(false);

  const sessions = bootstrap.sessions;
  const activeSessions = useMemo(
    () =>
      sessions.filter(
        (s) =>
          s.status === "starting" ||
          s.status === "recording" ||
          s.status === "reconnecting" ||
          s.status === "waiting" ||
          s.status === "finalizing",
      ),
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
      setResolveError({ code: "INVALID_INPUT", message: t("url.empty") });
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
        notify("info", t("url.clipboardEmpty"));
      }
    } catch {
      notify("error", t("url.clipboardError"));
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
          result.created
            ? t("follow.created", { title: result.follow.title })
            : t("follow.updated", { title: result.follow.title }),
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
      notify("success", watch ? t("toasts.startWatch") : t("toasts.startBackground"));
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
      notify("info", t("toasts.stopping"));
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setStoppingId(null);
    }
  };

  const stopAll = async () => {
    try {
      await api.stopAllRecordings();
      notify("info", t("toasts.stoppingAll"));
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const doRecovery = async (item: RecoveryItem, action: "continue" | "finalize" | "discard") => {
    setRecoveryBusy(item.id);
    try {
      await api.recoveryAction(item.id, action);
      if (action === "discard") {
        notify("success", t("toasts.discarded"));
      } else if (action === "continue") {
        notify("success", t("toasts.resumed"));
      }
      // "finalize" now runs asynchronously as a finalizing session; the completion or failure
      // toast arrives through `sessions://finished` when it finishes.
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
  const liveQualities = useMemo(
    () => resolved?.qualities.filter((q) => !q.finite) ?? [],
    [resolved],
  );
  const replayGroups = useMemo(() => {
    const groups: Array<{ date: string | null; items: StreamQuality[] }> = [];
    for (const quality of resolved?.qualities ?? []) {
      if (!quality.finite) continue;
      const match = /^(\d{2}-\d{2})\s/.exec(quality.label);
      const date = match ? match[1] : null;
      let group = groups.find((g) => g.date === date);
      if (!group) {
        group = { date, items: [] };
        groups.push(group);
      }
      group.items.push(quality);
    }
    return groups;
  }, [resolved]);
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
        title={t("header.title")}
        description={t("header.description")}
        actions={
          activeSessions.length > 0 ? (
            <Button variant="ghost" size="sm" icon={<Square size={13} />} onClick={stopAll}>
              {t("header.stopAll")}
            </Button>
          ) : undefined
        }
      />

      {!ffmpegReady && (
        <Notice tone="warn" className="mb-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <span>{t("ffmpeg.missing")}</span>
            <Button size="sm" variant="secondary" onClick={() => onNavigate("settings", undefined, "engine")} icon={<DownloadCloud size={13} />}>
              {t("ffmpeg.download")}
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
                {t("url.paste")}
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
              {resolving ? t("url.resolving") : t("url.resolve")}
            </Button>
          </div>
          <div className="mt-2.5 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px] text-muted">
            <span>{t("url.pluginNote")}</span>
            <button
              type="button"
              onClick={() => onNavigate("settings", undefined, "plugins")}
              className="inline-flex items-center gap-1 text-paper/55 underline decoration-white/15 underline-offset-2 transition-colors hover:text-paper"
            >
              {t("url.managePlugins")}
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
            title={t("resolveError.title")}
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
                    {errorFollowed ? t("follow.followed") : t("follow.followAnyway")}
                  </Button>
                )}
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() => onNavigate("settings", undefined, "plugins")}
                >
                  {t("resolveError.pluginSettings")}
                </Button>
                <Button size="sm" variant="ghost" onClick={doResolve}>
                  {t("common:actions.retry")}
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
                {selectedQuality?.finite ? (
                  <Badge tone="info">{t("resolved.badgeReplay")}</Badge>
                ) : (
                  <Badge tone="rec" dot>
                    LIVE
                  </Badge>
                )}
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
                    <span className="font-mono text-[10.5px] text-muted/70">
                      {t("resolved.resolvedAt", { time: formatRelative(resolved.resolvedAt) })}
                    </span>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Badge tone="ok">{t("resolved.badge")}</Badge>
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
                    {resolvedFollowed ? t("follow.followed") : t("follow.follow")}
                  </Button>
                </div>
              </div>
              <div className="mt-4 flex flex-wrap items-end justify-between gap-3">
                <div className="flex items-end gap-3">
                  <label className="block">
                    <span className="mb-1.5 block text-[11px] text-muted">{t("resolved.quality")}</span>
                    <select
                      value={qualityId ?? ""}
                      onChange={(e) => setQualityId(e.target.value)}
                      className="input-base h-9 w-[240px] max-w-full py-0 pr-8 text-[12.5px]"
                    >
                      {liveQualities.length > 0 && (
                        <optgroup label={t("resolved.groupLive")}>
                          {liveQualities.map((q) => (
                            <option key={q.id} value={q.id}>
                              {q.label} {q.protocol !== "auto" ? `· ${q.protocol.toUpperCase()}` : ""}
                            </option>
                          ))}
                        </optgroup>
                      )}
                      {replayGroups.map((group, index) => (
                        <optgroup
                          key={group.date ?? `replay-${index}`}
                          label={
                            group.date
                              ? t("resolved.groupReplay", { date: group.date })
                              : t("resolved.badgeReplay")
                          }
                        >
                          {group.items.map((q) => (
                            <option key={q.id} value={q.id}>
                              {q.label}
                            </option>
                          ))}
                        </optgroup>
                      ))}
                    </select>
                  </label>
                  <div className="pb-1.5 text-[11.5px] text-muted">
                    {t("common:counts.qualities", { count: resolved.qualities.length })}
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="secondary"
                    onClick={() => start(true)}
                    loading={startingWatch === "watch"}
                    disabled={!ffmpegReady || startingWatch !== null || selectedQuality?.finite === true}
                    icon={<CirclePlay size={16} />}
                  >
                    {t("actions.watchAndRecord")}
                  </Button>
                  <Button
                    variant="primary"
                    onClick={() => start(false)}
                    loading={startingWatch === "plain"}
                    disabled={!ffmpegReady || startingWatch !== null}
                    icon={<span className="h-2 w-2 rounded-full bg-white" />}
                  >
                    {t("resolved.start")}
                  </Button>
                </div>
              </div>
            </div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.05] bg-black/15 px-5 py-2.5 text-[11px] text-muted">
            <span className="inline-flex items-center gap-1.5">
              <CheckCircle2 size={12} className="text-ok-400" />
              {selectedQuality?.finite ? t("resolved.downloadNote") : t("resolved.hlsNote")}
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
              <h2 className="font-display text-[15px] font-semibold text-paper">{t("recoveries.title")}</h2>
              <Badge tone="warn">{recoveries.length}</Badge>
            </div>
            <span className="text-[11.5px] text-muted">{t("recoveries.note")}</span>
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
                    <Badge tone="warn">
                      {item.error ? t("recoveries.statusInterrupted") : t("recoveries.statusUnfinished")}
                    </Badge>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-[11px] text-muted">
                    <span>{formatLongDuration(item.durationMs)}</span>
                    <span>{formatBytes(item.sizeBytes)}</span>
                    <span>
                      {t("common:counts.segments", { count: item.segmentCount })} ·{" "}
                      {t("recoveries.runs", { count: item.runs })}
                    </span>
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
                    {t("actions.resumeRecording")}
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => doRecovery(item, "finalize")}
                    disabled={recoveryBusy !== null}
                    icon={<CheckCircle2 size={12} />}
                  >
                    {t("actions.saveRecordedPart")}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setDiscardTarget(item)}
                    disabled={recoveryBusy !== null}
                    icon={<Trash2 size={12} />}
                  >
                    {t("actions.discard")}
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
            <h2 className="font-display text-[15px] font-semibold text-paper">{t("sections.active")}</h2>
            {activeSessions.length > 0 && <Badge tone="rec">{activeSessions.length}</Badge>}
          </div>
          {activeSessions.length === 0 && sessions.length > 0 && (
            <span className="text-[11.5px] text-muted">{t("sections.recentTasks")}</span>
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
              title={t("empty.title")}
              description={t("empty.description")}
              action={
                <Button
                  variant="secondary"
                  onClick={() => onNavigate("settings", undefined, "plugins")}
                  icon={<DownloadCloud size={15} />}
                >
                  {t("empty.installPlugin")}
                </Button>
              }
            />
          </div>
        )}
      </section>

      {recentSessions.length > 0 && (
        <section className="mt-8">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="font-display text-[15px] font-semibold text-paper">{t("sections.sessionTasks")}</h2>
            <button
              type="button"
              onClick={() => onNavigate("library")}
              className="inline-flex items-center gap-1 text-[11.5px] text-muted transition-colors hover:text-paper"
            >
              {t("actions.openLibrary")}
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
            <h2 className="font-display text-[15px] font-semibold text-paper">{t("sections.recentRecordings")}</h2>
            <button
              type="button"
              onClick={() => onNavigate("library")}
              className="inline-flex items-center gap-1 text-[11.5px] text-muted transition-colors hover:text-paper"
            >
              {t("sections.viewAll", { count: bootstrap.library.length })}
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
        title={t("discard.title")}
        message={t("discard.message", {
          title: discardTarget?.title ?? "",
          segments: t("common:counts.segments", { count: discardTarget?.segmentCount ?? 0 }),
        })}
        confirmLabel={t("discard.confirm")}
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
  const { t } = useTranslation(["record", "common"]);
  const [showDetails, setShowDetails] = useState(false);
  const active = isRecordingStatus(session.status);
  const finalizing = session.status === "finalizing";
  const finalize = session.finalizeProgress ?? null;
  const stopRequested = finalize?.phase === "stopping";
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
              {t("actions.watch")}
            </Button>
          )}
          {completed && session.recordingId && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => api.libraryRevealFile(session.recordingId!).catch((e) => notify("error", normalizeError(e).message))}
              icon={<FolderOpen size={12} />}
            >
              {t("actions.file")}
            </Button>
          )}
          {!active && !finalizing && (
            <Button size="sm" variant="ghost" onClick={onDismiss} aria-label={t("actions.removeFromList")}>
              <X size={13} />
            </Button>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="panel relative overflow-hidden p-5">
      {(session.status === "recording" ||
        session.status === "reconnecting" ||
        session.status === "waiting") && (
        <div className="absolute inset-x-0 top-0 h-px bg-gradient-to-r from-transparent via-rec-500/70 to-transparent" />
      )}
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <SessionStatusBadge status={session.status} />
            {session.reconnectAttempt > 0 && session.status === "reconnecting" && (
              <span className="font-mono text-[10.5px] text-warn-400/80">{session.reconnectAttempt}</span>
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
            {finalizing
              ? t("session.metricFinalizing")
              : active
                ? t("session.metricRecorded")
                : t("session.metricDuration")}
          </div>
        </div>
      </div>

      <div className="mt-4 grid grid-cols-3 gap-2">
        <MiniStat label={t("session.fileSize")} value={formatBytes(session.sizeBytes)} icon={<DownloadCloud size={12} />} />
        <MiniStat
          label={t("session.encodingSpeed")}
          value={
            session.speed ??
            (finalizing
              ? finalize?.speed ?? t("session.metricFinalizing")
              : session.status === "starting"
                ? t("session.starting")
                : "—")
          }
          icon={<Activity size={12} />}
        />
        <MiniStat
          label={t("session.runs")}
          value={t("session.runsValue", { count: session.runs })}
          icon={<RotateCcw size={12} />}
        />
      </div>

      {active && (
        <div className="mt-3 flex items-center gap-2 rounded-lg border border-white/[0.055] bg-black/20 px-3 py-2">
          {stopRequested ? (
            <Loader2 size={13} className="shrink-0 animate-spin text-info-400" />
          ) : (
            <span className="live-dot shrink-0" />
          )}
          <span className="min-w-0 flex-1 truncate text-[11.5px] text-paper/65">
            {stopRequested
              ? t("session.stopping")
              : session.status === "starting"
                ? t("session.pulling")
                : session.status === "reconnecting"
                  ? session.error ?? t("session.reconnecting")
                  : session.status === "waiting"
                    ? session.error ?? t("session.waiting")
                    : session.previewUrl
                      ? t("session.preview")
                      : t("session.recording")}
          </span>
          {!stopRequested && session.previewUrl && (
            <button
              type="button"
              onClick={onWatch}
              className="shrink-0 text-[11.5px] font-medium text-rec-400 transition-colors hover:text-rec-500"
            >
              {t("actions.watch")}
            </button>
          )}
        </div>
      )}

      {finalizing && <FinalizeProgressPanel progress={finalize} />}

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
                      {t("actions.resumeRecording")}
                    </Button>
                    <Button size="sm" variant="secondary" onClick={() => onRecovery("finalize")} disabled={recoveryBusy}>
                      {t("actions.saveRecordedPart")}
                    </Button>
                  </>
                )}
                {session.errorDetails && (
                  <button
                    type="button"
                    className="text-[11px] text-paper/55 underline decoration-white/20 underline-offset-2 hover:text-paper"
                    onClick={() => setShowDetails((v) => !v)}
                  >
                    {showDetails ? t("common:actions.hideDetails") : t("common:actions.viewDetails")}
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
                {t("actions.watchAndRecord")}
              </Button>
              <Button
                size="sm"
                variant="outline-danger"
                onClick={onStop}
                loading={stopping || stopRequested}
                disabled={stopRequested}
                icon={!stopping && !stopRequested ? <Square size={11} fill="currentColor" /> : undefined}
              >
                {stopRequested ? t("actions.stopping") : t("actions.stopAndSave")}
              </Button>
            </>
          )}
          {finalizing && (
            <div className="inline-flex items-center gap-2 text-[11.5px] text-muted">
              <Loader2 size={13} className="animate-spin" />
              {t("session.autoLibrary")}
            </div>
          )}
          {completed && (
            <>
              <Button size="sm" variant="secondary" onClick={onWatch} icon={<Play size={12} />}>
                {t("actions.watchRecording")}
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
                  {t("actions.showInFolder")}
                </Button>
              )}
              <Button size="sm" variant="ghost" onClick={() => onNavigate("library")} icon={<Video size={12} />}>
                {t("actions.library")}
              </Button>
            </>
          )}
          {interrupted && <span className="text-[11.5px] text-muted">{t("session.recoverable")}</span>}
        </div>
        <div className="flex items-center gap-1.5">
          {interrupted && (
            <Button size="sm" variant="ghost" onClick={onDismiss} title={t("session.dismissTitle")}>
              {t("actions.removeFromList")}
            </Button>
          )}
          {completed && (
            <Button size="sm" variant="ghost" onClick={onDismiss} title={t("session.dismissTitle")}>
              <X size={13} />
            </Button>
          )}
        </div>
      </div>
      {(session.skippedSegments ?? 0) > 0 && (
        <div className="mt-2 inline-flex items-center gap-1.5 text-[11px] text-warn-400/85">
          <AlertTriangle size={12} className="shrink-0" />
          {t("session.sourceGap", { count: session.skippedSegments })}
        </div>
      )}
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
