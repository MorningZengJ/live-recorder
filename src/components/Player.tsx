import { useCallback, useEffect, useRef, useState } from "react";
import Hls from "hls.js";
import {
  AlertTriangle,
  Loader2,
  Pause,
  Play,
  Radio,
  RotateCw,
  SkipBack,
  ExternalLink,
} from "lucide-react";
import { cx } from "../lib/format";

interface VideoPlayerProps {
  sourceUrl: string;
  kind: "live" | "vod";
  poster?: string | null;
  autoPlay?: boolean;
  onOpenSystem?: () => void;
  className?: string;
}

interface PlayerError {
  title: string;
  message: string;
}

export function VideoPlayer({ sourceUrl, kind, poster, autoPlay = false, onOpenSystem, className }: VideoPlayerProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const hlsRef = useRef<Hls | null>(null);
  const retryTimerRef = useRef<number | null>(null);
  const [error, setError] = useState<PlayerError | null>(null);
  const [waiting, setWaiting] = useState(kind === "live");
  const [needsGesture, setNeedsGesture] = useState(false);
  const [paused, setPaused] = useState(true);
  const [atLiveEdge, setAtLiveEdge] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);

  const tryPlay = useCallback(() => {
    const video = videoRef.current;
    if (!video) return;
    const promise = video.play();
    if (promise) {
      promise
        .then(() => setNeedsGesture(false))
        .catch(() => setNeedsGesture(true));
    }
  }, []);

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !sourceUrl) return;
    setError(null);
    setWaiting(kind === "live");
    setNeedsGesture(false);
    setPaused(true);
    setAtLiveEdge(false);

    let disposed = false;
    let networkRetries = 0;

    const clearRetry = () => {
      if (retryTimerRef.current !== null) {
        window.clearTimeout(retryTimerRef.current);
        retryTimerRef.current = null;
      }
    };

    if (kind === "vod") {
      video.src = sourceUrl;
      video.load();
      if (autoPlay) tryPlay();
    } else if (Hls.isSupported()) {
      const hls = new Hls({
        startPosition: 0,
        enableWorker: true,
        lowLatencyMode: false,
        backBufferLength: 600,
        liveSyncDurationCount: 2,
        manifestLoadingTimeOut: 12_000,
        manifestLoadingMaxRetry: 8,
        manifestLoadingRetryDelay: 1000,
        levelLoadingMaxRetry: 8,
        levelLoadingRetryDelay: 1000,
        fragLoadingMaxRetry: 8,
      });
      hlsRef.current = hls;
      hls.attachMedia(video);
      hls.on(Hls.Events.MEDIA_ATTACHED, () => {
        if (!disposed) hls.loadSource(sourceUrl);
      });
      hls.on(Hls.Events.MANIFEST_PARSED, () => {
        if (disposed) return;
        networkRetries = 0;
        setWaiting(false);
        tryPlay();
      });
      hls.on(Hls.Events.LEVEL_LOADED, () => {
        if (disposed) return;
        networkRetries = 0;
        setWaiting(false);
      });
      hls.on(Hls.Events.FRAG_LOADED, () => {
        if (!disposed) setWaiting(false);
      });
      hls.on(Hls.Events.ERROR, (_event, data) => {
        if (disposed || !data.fatal) return;
        if (data.type === Hls.ErrorTypes.MEDIA_ERROR) {
          // A single media error can often be recovered by hls.js; only give up after recovery fails.
          hls.recoverMediaError();
          window.setTimeout(() => {
            if (disposed) return;
            setError({
              title: "无法在应用内预览",
              message:
                "当前直播流的编码不受内建播放器支持（例如部分 HEVC / AV1 流）。录制仍在后台继续，停止后可下载或使用系统播放器打开成片。",
            });
          }, 1200);
          return;
        }
        if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
          networkRetries += 1;
          setWaiting(true);
          if (networkRetries <= 12) {
            clearRetry();
            retryTimerRef.current = window.setTimeout(() => {
              if (disposed) return;
              if (hlsRef.current === hls) hls.startLoad();
            }, Math.min(1500, 500 + networkRetries * 100));
          } else {
            setWaiting(false);
            setError({
              title: "直播预览连接中断",
              message:
                "播放器暂时无法获取预览分片。录制不受影响，仍在后台继续；可以点击重试重新连接预览。",
            });
          }
          return;
        }
        setWaiting(false);
        setError({
          title: "直播预览启动失败",
          message: data.details ? `播放器错误：${String(data.details)}` : "播放器无法加载直播预览。录制不受影响。",
        });
      });
    } else if (video.canPlayType("application/vnd.apple.mpegurl")) {
      video.src = sourceUrl;
      video.load();
      tryPlay();
    } else {
      setError({
        title: "无法在应用内预览",
        message: "当前系统 WebView 不支持 HLS 直播预览，录制仍会正常进行。",
      });
    }

    return () => {
      disposed = true;
      clearRetry();
      if (hlsRef.current) {
        hlsRef.current.destroy();
        hlsRef.current = null;
      }
      video.removeAttribute("src");
      video.load();
    };
  }, [sourceUrl, kind, reloadKey, tryPlay, autoPlay]);

  // Native <video> events (also cover VOD playback errors).
  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    const onPlay = () => {
      setPaused(false);
      setNeedsGesture(false);
    };
    const onPause = () => setPaused(true);
    const onPlaying = () => {
      setWaiting(false);
      setPaused(false);
    };
    const onWaiting = () => {
      if (kind === "live") setWaiting(true);
    };
    const onCanPlay = () => {
      if (kind === "live") setWaiting(false);
    };
    const onError = () => {
      if (kind === "vod") {
        setError({
          title: "无法在应用内播放该文件",
          message:
            "这个文件可能使用了 WebView 不支持的容器或编码（例如 MKV 或 HEVC）。可以使用系统播放器打开。",
        });
      }
    };
    const updateLiveEdge = () => {
      if (kind !== "live") return;
      const seekable = video.seekable;
      if (seekable.length === 0) {
        setAtLiveEdge(false);
        return;
      }
      const end = seekable.end(seekable.length - 1);
      setAtLiveEdge(end - video.currentTime < 5);
    };
    video.addEventListener("play", onPlay);
    video.addEventListener("pause", onPause);
    video.addEventListener("playing", onPlaying);
    video.addEventListener("waiting", onWaiting);
    video.addEventListener("canplay", onCanPlay);
    video.addEventListener("error", onError);
    video.addEventListener("timeupdate", updateLiveEdge);
    video.addEventListener("durationchange", updateLiveEdge);
    return () => {
      video.removeEventListener("play", onPlay);
      video.removeEventListener("pause", onPause);
      video.removeEventListener("playing", onPlaying);
      video.removeEventListener("waiting", onWaiting);
      video.removeEventListener("canplay", onCanPlay);
      video.removeEventListener("error", onError);
      video.removeEventListener("timeupdate", updateLiveEdge);
      video.removeEventListener("durationchange", updateLiveEdge);
    };
  }, [kind, reloadKey, sourceUrl]);

  const seekToStart = () => {
    const video = videoRef.current;
    if (!video) return;
    try {
      video.currentTime = 0;
    } catch {
      // seekable range may not be ready yet
    }
    tryPlay();
  };

  const seekToLive = () => {
    const video = videoRef.current;
    if (!video) return;
    const hls = hlsRef.current;
    let target: number | null = null;
    if (hls && typeof hls.liveSyncPosition === "number" && Number.isFinite(hls.liveSyncPosition)) {
      target = hls.liveSyncPosition;
    } else if (video.seekable.length > 0) {
      const end = video.seekable.end(video.seekable.length - 1);
      target = Math.max(0, end - 1.5);
    }
    if (target !== null) {
      try {
        video.currentTime = target;
      } catch {
        // ignore
      }
    }
    tryPlay();
  };

  return (
    <div className={cx("group relative aspect-video w-full overflow-hidden rounded-2xl bg-black", className)}>
      <video
        ref={videoRef}
        poster={poster ?? undefined}
        controls
        playsInline
        preload="metadata"
        className="h-full w-full object-contain"
      />

      {kind === "live" && !error && (
        <div className="pointer-events-none absolute inset-x-0 top-0 flex items-center justify-between gap-2 bg-gradient-to-b from-black/70 to-transparent p-3">
          <div className="flex items-center gap-2">
            <span className="inline-flex items-center gap-2 rounded-full border border-rec-500/35 bg-rec-500/15 px-2.5 py-1 text-[11px] font-semibold tracking-wide text-rec-400 backdrop-blur">
              <span className="live-dot" />
              LIVE
            </span>
            {atLiveEdge && !waiting && (
              <span className="hidden rounded-full bg-black/45 px-2.5 py-1 text-[11px] text-paper/70 backdrop-blur sm:inline">
                正在直播边缘
              </span>
            )}
          </div>
          <div className="pointer-events-auto flex items-center gap-1.5">
            <button
              type="button"
              onClick={seekToStart}
              className="inline-flex items-center gap-1.5 rounded-full border border-white/10 bg-black/50 px-3 py-1.5 text-[11.5px] font-medium text-paper/90 backdrop-blur transition-colors hover:bg-black/70 hover:text-white"
            >
              <SkipBack size={13} />
              从头观看
            </button>
            <button
              type="button"
              onClick={seekToLive}
              className="inline-flex items-center gap-1.5 rounded-full border border-white/10 bg-black/50 px-3 py-1.5 text-[11.5px] font-medium text-paper/90 backdrop-blur transition-colors hover:bg-black/70 hover:text-white"
            >
              <Radio size={13} />
              回到直播
            </button>
          </div>
        </div>
      )}

      {waiting && !error && !needsGesture && (
        <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-3 bg-black/45">
          <Loader2 size={30} className="animate-spin text-rec-400" />
          <div className="text-center">
            <div className="text-[13px] font-medium text-paper">等待直播分片…</div>
            <div className="mt-0.5 text-[11.5px] text-paper/60">通常几秒内开始播放，录制已在同步进行</div>
          </div>
        </div>
      )}

      {!error && (needsGesture || (paused && !waiting)) && (
        <button
          type="button"
          onClick={tryPlay}
          aria-label="播放"
          className="absolute inset-0 grid place-items-center bg-black/35 transition-colors hover:bg-black/25"
        >
          <span className="grid h-16 w-16 place-items-center rounded-full border border-white/20 bg-black/60 text-white shadow-2xl backdrop-blur transition-transform hover:scale-105">
            {paused ? <Play size={26} className="ml-1" fill="currentColor" /> : <Pause size={24} />}
          </span>
        </button>
      )}

      {error && (
        <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-ink-950/92 px-6 text-center">
          <div className="grid h-12 w-12 place-items-center rounded-2xl border border-warn-400/25 bg-warn-400/10 text-warn-400">
            {kind === "live" ? <AlertTriangle size={22} /> : <AlertTriangle size={22} />}
          </div>
          <div>
            <div className="font-display text-[15px] font-semibold text-paper">{error.title}</div>
            <p className="mx-auto mt-1 max-w-md text-[12.5px] leading-relaxed text-paper/65">{error.message}</p>
          </div>
          <div className="mt-1 flex flex-wrap items-center justify-center gap-2">
            <button
              type="button"
              onClick={() => setReloadKey((k) => k + 1)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-paper transition-colors hover:bg-white/[0.1]"
            >
              <RotateCw size={13} />
              重试
            </button>
            {onOpenSystem && (
              <button
                type="button"
                onClick={onOpenSystem}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-paper transition-colors hover:bg-white/[0.1]"
              >
                <ExternalLink size={13} />
                用系统播放器打开
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
