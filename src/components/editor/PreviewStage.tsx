import { useEffect, useRef } from "react";
import { Trans, useTranslation } from "react-i18next";
import { Film, Loader2, Pause, Play, RotateCcw, Volume2 } from "lucide-react";
import type { EditClip, EditProject, EditTrack } from "../../lib/types";
import { formatEditorTime } from "../../lib/editor";
import { cx } from "../../lib/format";

export interface ActiveClipInfo {
  track: EditTrack;
  clip: EditClip;
  trackIndex: number;
  isVideo: boolean;
}

interface PreviewStageProps {
  project: EditProject;
  mediaBase: string;
  active: ActiveClipInfo[];
  timeMs: number;
  playing: boolean;
  durationMs: number;
  mediaErrors: Record<string, string>;
  suspended: boolean;
  registerMedia: (clipId: string, el: HTMLMediaElement) => void;
  unregisterMedia: (clipId: string, el?: HTMLMediaElement) => void;
  onMediaReady: (clipId: string) => void;
  onMediaError: (clipId: string, message: string) => void;
  onToggle: () => void;
  onSeek: (ms: number) => void;
}

function ClipMedia({
  item,
  mediaBase,
  registerMedia,
  unregisterMedia,
  onMediaReady,
  onMediaError,
}: {
  item: ActiveClipInfo;
  mediaBase: string;
  registerMedia: (clipId: string, el: HTMLMediaElement) => void;
  unregisterMedia: (clipId: string, el?: HTMLMediaElement) => void;
  onMediaReady: (clipId: string) => void;
  onMediaError: (clipId: string, message: string) => void;
}) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const { t } = useTranslation("editor");
  const clipId = item.clip.id;
  const src = `${mediaBase}/media/${item.clip.sourceId}`;
  const gain = item.clip.volume * item.track.volume;
  const volume = Math.min(1, Math.max(0, gain));
  const muted = item.clip.muted || item.track.muted;

  useEffect(() => {
    const el = item.isVideo ? videoRef.current : audioRef.current;
    if (!el) return;
    registerMedia(clipId, el);
    onMediaReady(clipId);
    return () => {
      try {
        el.pause();
      } catch {
        // ignore
      }
      unregisterMedia(clipId, el);
    };
    // The element identity only changes when the clip enters/leaves the active set.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clipId, item.isVideo, registerMedia, unregisterMedia, onMediaReady]);

  useEffect(() => {
    const el = item.isVideo ? videoRef.current : audioRef.current;
    if (!el) return;
    try {
      el.volume = volume;
      el.muted = muted;
    } catch {
      // ignore
    }
  }, [item.isVideo, volume, muted]);

  const handleError = () => onMediaError(clipId, t("preview.cannotPreview"));
  const handleReady = () => onMediaReady(clipId);

  if (item.isVideo) {
    return (
      <video
        ref={videoRef}
        src={src}
        preload="auto"
        playsInline
        className="pointer-events-none absolute inset-0 h-full w-full object-contain"
        style={{ zIndex: item.trackIndex + 1, opacity: item.clip.opacity }}
        onLoadedMetadata={handleReady}
        onCanPlay={handleReady}
        onError={handleError}
      />
    );
  }
  return (
    <audio
      ref={audioRef}
      src={src}
      preload="auto"
      className="hidden"
      onLoadedMetadata={handleReady}
      onCanPlay={handleReady}
      onError={handleError}
    />
  );
}

export function PreviewStage({
  project,
  mediaBase,
  active,
  timeMs,
  playing,
  durationMs,
  mediaErrors,
  suspended,
  registerMedia,
  unregisterMedia,
  onMediaReady,
  onMediaError,
  onToggle,
  onSeek,
}: PreviewStageProps) {
  const { t } = useTranslation("editor");
  const videoItems = active
    .filter((item) => item.isVideo)
    .sort((a, b) => a.trackIndex - b.trackIndex);
  const audioItems = active.filter((item) => !item.isVideo);
  const errorCount = Object.keys(mediaErrors).length;
  const empty = videoItems.length === 0;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2.5">
      <div className="flex min-h-0 min-w-0 flex-1 items-center justify-center [container-type:size]">
        <div
          data-preview-stage
          style={{ width: "min(100cqw, calc(100cqh * 16 / 9))" }}
          className="relative aspect-video max-h-full w-full max-w-full shrink-0 overflow-hidden rounded-2xl border border-white/[0.08] bg-black shadow-[0_18px_50px_-28px_rgba(0,0,0,0.9)]"
        >
        {!suspended &&
          videoItems.map((item) => (
            <ClipMedia
              key={item.clip.id}
              item={item}
              mediaBase={mediaBase}
              registerMedia={registerMedia}
              unregisterMedia={unregisterMedia}
              onMediaReady={onMediaReady}
              onMediaError={onMediaError}
            />
          ))}
        {!suspended &&
          audioItems.map((item) => (
            <ClipMedia
              key={item.clip.id}
              item={item}
              mediaBase={mediaBase}
              registerMedia={registerMedia}
              unregisterMedia={unregisterMedia}
              onMediaReady={onMediaReady}
              onMediaError={onMediaError}
            />
          ))}

        {!suspended && empty && (
          <div className="pointer-events-none absolute inset-0 z-0 flex flex-col items-center justify-center gap-2 text-paper/30">
            <Film size={26} />
            <span className="text-[12px]">
              {durationMs > 0 ? t("preview.emptyAtTime") : t("preview.empty")}
            </span>
          </div>
        )}

        {suspended && (
          <div className="absolute inset-0 z-30 flex flex-col items-center justify-center gap-2.5 bg-black/80 text-center backdrop-blur-sm">
            <Loader2 size={24} className="animate-spin text-info-400" />
            <div className="text-[12.5px] font-medium text-paper">{t("preview.exportingTitle")}</div>
            <div className="text-[11px] text-muted">{t("preview.exportingHint")}</div>
          </div>
        )}

        {!suspended && (
          <div className="pointer-events-none absolute left-2.5 top-2.5 z-20 flex flex-wrap items-center gap-1.5">
            <span className="rounded-md bg-black/60 px-2 py-1 font-mono text-[10px] text-paper/80 backdrop-blur">
              {t("preview.live", { width: project.width, height: project.height, fps: project.fps })}
            </span>
            {videoItems.length > 1 && (
              <span className="rounded-md bg-black/60 px-2 py-1 font-mono text-[10px] text-info-400 backdrop-blur">
                {t("preview.layers", { count: videoItems.length })}
              </span>
            )}
            {audioItems.length > 0 && (
              <span className="inline-flex items-center gap-1 rounded-md bg-black/60 px-2 py-1 font-mono text-[10px] text-ok-400 backdrop-blur">
                <Volume2 size={10} />
                {t("preview.audioTracks", { count: audioItems.length })}
              </span>
            )}
          </div>
        )}

        {!suspended && errorCount > 0 && (
          <div className="absolute inset-x-2.5 bottom-2.5 z-20 rounded-lg border border-warn-400/25 bg-black/75 px-3 py-2 text-[11px] leading-relaxed text-warn-400 backdrop-blur">
            {t("preview.mediaErrorNotice")}
          </div>
        )}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2.5">
        <button
          type="button"
          onClick={onToggle}
          disabled={durationMs <= 0 || suspended}
          aria-label={playing ? t("preview.pause") : t("preview.play")}
          className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-rec-500 text-white shadow-[0_10px_26px_-12px_rgba(255,75,62,0.85)] transition-colors hover:bg-rec-400 disabled:cursor-not-allowed disabled:opacity-40"
        >
          {playing ? <Pause size={16} fill="currentColor" /> : <Play size={16} className="ml-0.5" fill="currentColor" />}
        </button>
        <button
          type="button"
          onClick={() => onSeek(0)}
          disabled={durationMs <= 0 || suspended}
          aria-label={t("preview.restart")}
          title={t("preview.restart")}
          className="grid h-9 w-9 shrink-0 place-items-center rounded-xl border border-white/[0.08] bg-white/[0.04] text-paper/70 transition-colors hover:bg-white/[0.08] hover:text-paper disabled:opacity-40"
        >
          <RotateCcw size={14} />
        </button>
        <div className="font-mono text-[12px] tabular-nums text-paper/85">
          {formatEditorTime(timeMs)}
          <span className="mx-1.5 text-muted/50">/</span>
          <span className="text-muted">{formatEditorTime(durationMs)}</span>
        </div>
        <div className="ml-auto hidden text-right text-[10.5px] leading-tight text-muted sm:block">
          <Trans t={t} i18nKey="preview.footer" ns="editor" components={{ br: <br /> }} />
        </div>
      </div>
    </div>
  );
}
