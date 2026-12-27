import {
  ArrowLeft,
  CircleAlert,
  Clock,
  DownloadCloud,
  ExternalLink,
  FolderOpen,
  Loader2,
  Play,
  Radio,
  Square,
  Video,
  WifiOff,
} from "lucide-react";
import type { Bootstrap, PageKey, SessionView } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatBytes, formatDateTime, formatDuration, isActiveStatus } from "../lib/format";
import { Badge, Button, ErrorPanel, PageHeader } from "../components/ui";
import { SessionStatusBadge } from "../components/SessionStatusBadge";
import { VideoPlayer } from "../components/Player";
import { useState } from "react";

interface WatchPageProps {
  bootstrap: Bootstrap;
  sessionId: string;
  onBack: () => void;
  onNavigate: (page: PageKey, sessionId?: string) => void;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function WatchPage({ bootstrap, sessionId, onBack, onNavigate, onRefresh, notify }: WatchPageProps) {
  const [stopping, setStopping] = useState(false);
  const session = bootstrap.sessions.find((s) => s.id === sessionId) ?? null;
  const recording = session?.recordingId
    ? bootstrap.library.find((r) => r.id === session.recordingId) ?? null
    : null;

  if (!session) {
    return (
      <div className="mx-auto max-w-[1180px]">
        <PageHeader eyebrow="Monitor" title="观看直播" />
        <div className="panel">
          <ErrorPanel
            title="任务不存在"
            message="这个录制任务可能已被清除，或应用刚刚重启。已完成的录制请到资料库查看。"
            action={
              <>
                <Button variant="secondary" onClick={() => onNavigate("library")}>
                  打开资料库
                </Button>
                <Button variant="ghost" onClick={onBack}>
                  返回录制页
                </Button>
              </>
            }
          />
        </div>
      </div>
    );
  }

  const active = isActiveStatus(session.status);
  const canPreview = Boolean(session.previewUrl) && !session.playbackUrl;
  const sourceUrl = session.playbackUrl ?? session.previewUrl ?? "";
  const isLive = canPreview;
  const finalizing = session.status === "finalizing";

  const stop = async () => {
    setStopping(true);
    try {
      await api.stopRecording(session.id);
      notify("info", "正在停止录制并合成视频，完成后会自动切换到成片");
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setStopping(false);
    }
  };

  const openSystem = () => {
    if (session.recordingId) {
      api.libraryOpenFile(session.recordingId).catch((e) => notify("error", normalizeError(e).message));
    }
  };

  return (
    <div className="mx-auto max-w-[1400px]">
      <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
        <button
          type="button"
          onClick={onBack}
          className="inline-flex items-center gap-1.5 rounded-lg px-2 py-1 -ml-2 text-[12.5px] text-muted transition-colors hover:bg-white/[0.05] hover:text-paper"
        >
          <ArrowLeft size={15} />
          返回录制台
        </button>
        <div className="flex items-center gap-2">
          <SessionStatusBadge status={session.status} />
          {active && session.previewUrl && (
            <Badge tone="rec" dot>
              边录边看
            </Badge>
          )}
        </div>
      </div>

      <div className="grid gap-5 xl:grid-cols-[minmax(0,1fr)_340px]">
        <div className="min-w-0">
          {sourceUrl ? (
            <VideoPlayer
              key={`${session.id}:${session.playbackUrl ? "vod" : "live"}`}
              sourceUrl={sourceUrl}
              kind={isLive ? "live" : "vod"}
              poster={recording?.thumbnailUrl}
              onOpenSystem={session.recordingId ? openSystem : undefined}
            />
          ) : (
            <div className="grid aspect-video w-full place-items-center rounded-2xl border border-white/[0.07] bg-ink-900">
              <div className="flex flex-col items-center gap-3 px-6 text-center">
                {session.status === "interrupted" || session.status === "failed" ? (
                  <>
                    <div className="grid h-12 w-12 place-items-center rounded-2xl border border-warn-400/20 bg-warn-400/[0.08] text-warn-400">
                      <WifiOff size={21} />
                    </div>
                    <div className="font-display text-[15px] font-semibold text-paper">直播预览已结束</div>
                    <p className="max-w-sm text-[12.5px] text-muted">{session.error ?? "录制已中断，已录分片仍保留。"}</p>
                  </>
                ) : finalizing ? (
                  <>
                    <Loader2 size={26} className="animate-spin text-info-400" />
                    <div className="font-display text-[15px] font-semibold text-paper">正在合成视频</div>
                    <p className="max-w-sm text-[12.5px] text-muted">已完成录制，正在把分片无损合成为视频文件。</p>
                  </>
                ) : (
                  <>
                    <Loader2 size={26} className="animate-spin text-rec-400" />
                    <div className="font-display text-[15px] font-semibold text-paper">正在连接直播流</div>
                    <p className="max-w-sm text-[12.5px] text-muted">等待 ffmpeg 拉流并写入首个分片，通常需要几秒钟。</p>
                  </>
                )}
              </div>
            </div>
          )}

          <div className="mt-4 flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              {isLive && (
                <span className="inline-flex items-center gap-2 rounded-lg border border-white/[0.07] bg-white/[0.025] px-3 py-1.5 text-[11.5px] text-paper/65">
                  <span className="live-dot" />
                  预览直接来自正在写入的录制分片，关闭此页不影响录制
                </span>
              )}
              {finalizing && (
                <span className="inline-flex items-center gap-2 rounded-lg border border-info-400/20 bg-info-400/[0.05] px-3 py-1.5 text-[11.5px] text-info-400">
                  <Loader2 size={13} className="animate-spin" />
                  正在合成，完成后自动切换为成片
                </span>
              )}
            </div>
            <div className="flex items-center gap-2">
              {active && session.status !== "finalizing" && (
                <Button
                  variant="outline-danger"
                  size="sm"
                  onClick={stop}
                  loading={stopping}
                  icon={!stopping ? <Square size={11} fill="currentColor" /> : undefined}
                >
                  停止并保存
                </Button>
              )}
              {session.playbackUrl && (
                <>
                  <Button
                    variant="secondary"
                    size="sm"
                    icon={<FolderOpen size={13} />}
                    onClick={() =>
                      session.recordingId &&
                      api.libraryRevealFile(session.recordingId).catch((e) => notify("error", normalizeError(e).message))
                    }
                  >
                    所在文件夹
                  </Button>
                  <Button
                    variant="secondary"
                    size="sm"
                    icon={<Video size={13} />}
                    onClick={() => onNavigate("library")}
                  >
                    资料库
                  </Button>
                </>
              )}
            </div>
          </div>
        </div>

        <aside className="space-y-3">
          <div className="panel p-5">
            <h2 className="selectable font-display text-[17px] font-semibold leading-snug tracking-tight text-paper">
              {session.title}
            </h2>
            {session.author && <div className="mt-1 text-[12.5px] text-muted">{session.author}</div>}
            <div className="mt-4 grid grid-cols-2 gap-2">
              <InfoTile label="已录制" value={formatDuration(session.elapsedMs)} mono />
              <InfoTile label="文件大小" value={formatBytes(session.sizeBytes)} mono />
              <InfoTile label="画质" value={session.qualityLabel} />
              <InfoTile label="录制段" value={`${session.runs} 段`} mono />
            </div>
            {active && (
              <div className="mt-3 flex items-center justify-between rounded-xl border border-rec-500/15 bg-rec-500/[0.05] px-3.5 py-3">
                <div className="inline-flex items-center gap-2 text-[12px] text-paper/75">
                  <span className="live-dot" />
                  {session.speed ? `编码速度 ${session.speed}` : "正在接收直播数据"}
                </div>
                {session.bitrateKbps ? (
                  <span className="font-mono text-[11px] text-muted">{Math.round(session.bitrateKbps)} kbps</span>
                ) : null}
              </div>
            )}
            <div className="mt-4 space-y-2 border-t border-white/[0.06] pt-3 text-[11.5px] text-muted">
              <InfoRow label="插件" value={`${session.pluginName} · v${session.pluginVersion}`} />
              <InfoRow label="开始时间" value={formatDateTime(session.startedAt)} />
              {session.reconnectAttempt > 0 && (
                <InfoRow label="重连次数" value={`${session.reconnectAttempt} / 3`} accent="warn" />
              )}
              <InfoRow label="来源网址" value={session.url} mono truncate />
            </div>
            {session.error && (
              <div className="mt-3">
                <ErrorPanel
                  message={session.error}
                  details={session.errorDetails}
                  compact
                  action={
                    (session.status === "interrupted" || session.status === "failed") && (
                      <Button size="sm" variant="secondary" onClick={onBack} icon={<Play size={12} />}>
                        返回恢复录制
                      </Button>
                    )
                  }
                />
              </div>
            )}
          </div>

          {recording && (
            <div className="panel p-5">
              <div className="mb-2 text-[11px] font-medium uppercase tracking-[0.16em] text-muted">Recording saved</div>
              <div className="text-[13px] leading-relaxed text-paper/80">
                已合成 {recording.container.toUpperCase()} 文件，时长 {formatDuration(recording.durationMs)}，大小{" "}
                {formatBytes(recording.sizeBytes)}。
              </div>
              <div className="mt-3 flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="secondary"
                  icon={<ExternalLink size={12} />}
                  onClick={() =>
                    api.libraryOpenFile(recording.id).catch((e) => notify("error", normalizeError(e).message))
                  }
                >
                  用系统播放器打开
                </Button>
              </div>
            </div>
          )}

          <div className="panel-flat p-4">
            <div className="flex items-center gap-2 text-[11.5px] text-muted">
              <Clock size={13} />
              录制运行在后端进程中
            </div>
            <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted">
              关闭窗口会隐藏到系统托盘，录制、预览服务与合成都不会中断。若应用异常退出，已写入的分片仍可在录制页恢复。
            </p>
          </div>
        </aside>
      </div>
    </div>
  );
}

function InfoTile({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="rounded-xl border border-white/[0.06] bg-white/[0.025] px-3 py-2.5">
      <div className="text-[10px] uppercase tracking-wider text-muted">{label}</div>
      <div className={`mt-0.5 truncate text-[13px] text-paper/90 ${mono ? "font-mono tabular-nums" : ""}`}>{value}</div>
    </div>
  );
}

function InfoRow({
  label,
  value,
  mono,
  truncate,
  accent,
}: {
  label: string;
  value: string;
  mono?: boolean;
  truncate?: boolean;
  accent?: "warn";
}) {
  return (
    <div className="flex items-start gap-3">
      <span className="w-[64px] shrink-0 text-muted/80">{label}</span>
      <span
        className={`min-w-0 flex-1 ${truncate ? "truncate" : "break-words"} ${
          mono ? "font-mono text-[10.5px]" : ""
        } ${accent === "warn" ? "text-warn-400" : "text-paper/70"}`}
        title={value}
      >
        {value}
      </span>
    </div>
  );
}
