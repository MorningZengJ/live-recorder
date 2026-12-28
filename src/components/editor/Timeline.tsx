import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import {
  AudioLines,
  ClipboardPaste,
  Copy,
  CopyPlus,
  Film,
  Maximize2,
  Scissors,
  Trash2,
  Volume2,
  VolumeX,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type { EditClip, EditProject, EditTrack, MediaInfo, Recording } from "../../lib/types";
import {
  MAX_PX_PER_MS,
  MAX_VOLUME,
  MIN_CLIP_MS,
  MIN_PX_PER_MS,
  countTracks,
  clipDurationMs,
  clipTimelineEndMs,
  findClip,
  formatEditorTime,
  projectClipCount,
  projectDurationMs,
  snapCandidates,
  snapToCandidates,
  trackLabel,
} from "../../lib/editor";
import type { MenuAnchor } from "../ContextMenu";
import { cx } from "../../lib/format";

const HEADER_W = 132;
const RULER_H = 30;
const VIDEO_ROW_H = 64;
const AUDIO_ROW_H = 54;
const SNAP_PX = 6;
const TAIL_MS = 4000;
const MIN_CONTENT_W = 640;
const EDGE_PX = 10;
const TICK_STEPS = [1000, 5000, 10000, 30000, 60000, 300000, 600000, 1800000];

export interface TimelineProps {
  project: EditProject;
  infoById: Record<string, MediaInfo>;
  recordingsById: Record<string, Recording>;
  selectedClipId: string | null;
  selectedTrackId: string | null;
  timeMs: number;
  playing: boolean;
  pxPerMs: number;
  onZoom: (factor: number) => void;
  onFit: () => void;
  onSelectTrack: (trackId: string) => void;
  onSelectClip: (clipId: string | null) => void;
  onSeek: (ms: number) => void;
  onMoveClip: (clipId: string, targetTrackId: string, startMs: number) => void;
  onTrimClip: (clipId: string, edge: "start" | "end", valueMs: number) => void;
  onClipMenu: (clipId: string, anchor: MenuAnchor) => void;
  onEmptyMenu: (anchor: MenuAnchor, trackId: string | null) => void;
  onToggleTrackMute: (trackId: string) => void;
  onTrackVolume: (trackId: string, volume: number) => void;
  onRemoveTrack: (trackId: string) => void;
  onToggleClipMute: (clipId: string) => void;
  onSplit: (clipId: string) => void;
  onCopy: (clipId: string) => void;
  onPaste: () => void;
  onDuplicateToNewTrack: (clipId: string) => void;
  onDelete: (clipId: string) => void;
}

interface MoveDrag {
  kind: "move";
  pointerId: number;
  clipId: string;
  originTrackId: string;
  grabOffsetMs: number;
  startClientX: number;
  startClientY: number;
  moved: boolean;
  previewStartMs: number;
  previewTrackId: string;
}

interface TrimDrag {
  kind: "trim";
  pointerId: number;
  clipId: string;
  edge: "start" | "end";
  startClientX: number;
  moved: boolean;
  previewMs: number;
}

interface ScrubDrag {
  kind: "scrub";
  pointerId: number;
  valueMs: number;
}

type DragState = MoveDrag | TrimDrag | ScrubDrag;

interface RowClip {
  clip: EditClip;
  startMs: number;
  dragging: boolean;
}

export function Timeline({
  project,
  infoById,
  recordingsById,
  selectedClipId,
  selectedTrackId,
  timeMs,
  playing,
  pxPerMs,
  onZoom,
  onFit,
  onSelectTrack,
  onSelectClip,
  onSeek,
  onMoveClip,
  onTrimClip,
  onClipMenu,
  onEmptyMenu,
  onToggleTrackMute,
  onTrackVolume,
  onRemoveTrack,
  onToggleClipMute,
  onSplit,
  onCopy,
  onPaste,
  onDuplicateToNewTrack,
  onDelete,
}: TimelineProps) {
  const { t } = useTranslation("editor");
  const rulerRef = useRef<HTMLDivElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const rowRefs = useRef(new Map<string, HTMLDivElement>());
  const [drag, setDrag] = useState<DragState | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const zoomAnchorRef = useRef<{ timeMs: number; pxPerMs: number; scrollLeft: number } | null>(null);
  const onZoomRef = useRef(onZoom);
  onZoomRef.current = onZoom;

  const pxRef = useRef(pxPerMs);
  pxRef.current = pxPerMs;
  const projectRef = useRef(project);
  projectRef.current = project;
  const timeRef = useRef(timeMs);
  timeRef.current = timeMs;
  const infoByIdRef = useRef(infoById);
  infoByIdRef.current = infoById;
  const cbRef = useRef({ onMoveClip, onTrimClip, onSeek });
  cbRef.current = { onMoveClip, onTrimClip, onSeek };

  const applyDrag = useCallback((next: DragState | null) => {
    dragRef.current = next;
    setDrag(next);
  }, []);

  const durationMs = projectDurationMs(project);
  const contentMs = Math.max(durationMs + TAIL_MS, 15_000);
  const contentW = Math.max(MIN_CONTENT_W, Math.round(contentMs * pxPerMs));
  const playheadX = Math.round(timeMs * pxPerMs);

  const ordered = useMemo(() => {
    const videos = project.tracks.filter((track) => track.kind === "video").slice().reverse();
    const audios = project.tracks.filter((track) => track.kind === "audio");
    return [...videos, ...audios];
  }, [project.tracks]);

  const tickStep = TICK_STEPS.find((step) => step * pxPerMs >= 60) ?? TICK_STEPS[TICK_STEPS.length - 1];
  const ticks = useMemo(() => {
    const out: number[] = [];
    for (let tick = 0; tick <= contentMs; tick += tickStep) out.push(tick);
    return out;
  }, [contentMs, tickStep]);

  const msFromClientX = useCallback((clientX: number): number => {
    const el = rulerRef.current;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    return Math.max(0, (clientX - rect.left) / pxRef.current);
  }, []);

  useEffect(() => {
    const finish = (next: DragState | null) => {
      dragRef.current = null;
      setDrag(next);
    };

    const handleMove = (event: PointerEvent) => {
      const current = dragRef.current;
      if (!current || current.pointerId !== event.pointerId) return;

      if (current.kind === "scrub") {
        const next = Math.max(0, Math.round(msFromClientX(event.clientX)));
        dragRef.current = { ...current, valueMs: next };
        setDrag(dragRef.current);
        cbRef.current.onSeek(next);
        return;
      }

      const proj = projectRef.current;
      const found = findClip(proj, current.clipId);
      if (!found) return;
      const threshold = SNAP_PX / pxRef.current;

      if (current.kind === "move") {
        const dx = Math.abs(event.clientX - current.startClientX);
        const dy = Math.abs(event.clientY - current.startClientY);
        const moved = current.moved || dx > 3 || dy > 3;
        const duration = clipDurationMs(found.clip);
        const desired = msFromClientX(event.clientX) - current.grabOffsetMs;
        const candidates = snapCandidates(proj, {
          excludeClipId: current.clipId,
          includePlayheadMs: timeRef.current,
        });
        const startSnap = snapToCandidates(desired, candidates, threshold);
        const endSnap = snapToCandidates(desired + duration, candidates, threshold) - duration;
        const snapped =
          Math.abs(startSnap - desired) <= Math.abs(endSnap - desired) ? startSnap : endSnap;

        let previewTrackId = current.previewTrackId;
        const info = infoByIdRef.current[found.clip.sourceId];
        for (const [trackId, el] of rowRefs.current) {
          const rect = el.getBoundingClientRect();
          if (event.clientY < rect.top || event.clientY > rect.bottom) continue;
          const track = proj.tracks.find((item) => item.id === trackId);
          if (!track) break;
          if (track.id === found.track.id) {
            previewTrackId = track.id;
          } else if (track.kind === found.track.kind) {
            const compatible = !info || (track.kind === "video" ? info.hasVideo : info.hasAudio);
            if (compatible) previewTrackId = track.id;
          }
          break;
        }

        dragRef.current = {
          ...current,
          moved,
          previewStartMs: Math.max(0, Math.round(snapped)),
          previewTrackId,
        };
        setDrag(dragRef.current);
        return;
      }

      const info = infoByIdRef.current[found.clip.sourceId];
      const candidates = snapCandidates(proj, {
        excludeClipId: current.clipId,
        includePlayheadMs: timeRef.current,
      });
      const desired = msFromClientX(event.clientX);
      const snapped = snapToCandidates(desired, candidates, threshold);
      const moved = current.moved || Math.abs(event.clientX - current.startClientX) > 3;

      if (current.edge === "start") {
        const prevEnd = found.track.clips
          .filter((clip) => clip.id !== current.clipId && clipTimelineEndMs(clip) <= found.clip.timelineStartMs)
          .reduce((max, clip) => Math.max(max, clipTimelineEndMs(clip)), 0);
        const minStart = Math.max(prevEnd, found.clip.timelineStartMs - found.clip.sourceStartMs, 0);
        const maxStart = clipTimelineEndMs(found.clip) - MIN_CLIP_MS;
        const previewMs = Math.round(Math.min(Math.max(snapped, minStart), maxStart));
        dragRef.current = { ...current, moved, previewMs };
        setDrag(dragRef.current);
      } else {
        const sourceMax =
          info?.durationMs && info.durationMs > 0 ? info.durationMs : found.clip.sourceEndMs;
        const maxSourceEnd = Math.max(found.clip.sourceEndMs, sourceMax);
        const nextStart = found.track.clips
          .filter((clip) => clip.id !== current.clipId && clip.timelineStartMs >= clipTimelineEndMs(found.clip))
          .reduce((min, clip) => Math.min(min, clip.timelineStartMs), Number.POSITIVE_INFINITY);
        const minEnd = found.clip.timelineStartMs + MIN_CLIP_MS;
        const maxEnd = Math.min(
          Number.isFinite(nextStart) ? nextStart : Number.POSITIVE_INFINITY,
          found.clip.timelineStartMs + (maxSourceEnd - found.clip.sourceStartMs),
        );
        const previewMs = Math.round(Math.min(Math.max(snapped, minEnd), maxEnd));
        dragRef.current = { ...current, moved, previewMs };
        setDrag(dragRef.current);
      }
    };

    const handleUp = (event: PointerEvent) => {
      const current = dragRef.current;
      if (!current || current.pointerId !== event.pointerId) return;
      if (current.kind === "scrub") {
        finish(null);
        return;
      }
      if (current.kind === "move") {
        finish(null);
        if (!current.moved) return;
        cbRef.current.onMoveClip(current.clipId, current.previewTrackId, current.previewStartMs);
        return;
      }
      finish(null);
      if (!current.moved) return;
      cbRef.current.onTrimClip(current.clipId, current.edge, current.previewMs);
    };

    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", handleUp);
    window.addEventListener("pointercancel", handleUp);
    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", handleUp);
      window.removeEventListener("pointercancel", handleUp);
    };
  }, [msFromClientX]);

  // Wheel gestures over the timeline: Alt+wheel zooms, Shift+wheel scrolls horizontally,
  // plain wheel keeps the native vertical track scrolling.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (event: WheelEvent) => {
      if (event.altKey) {
        event.preventDefault();
        const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? el.clientHeight : 1;
        const raw = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
        const delta = raw * unit;
        if (!delta) return;
        const factor = Math.exp(-delta * 0.0015);
        const currentPx = pxRef.current;
        const nextPx = Math.min(
          MAX_PX_PER_MS,
          Math.max(MIN_PX_PER_MS, Number((currentPx * factor).toFixed(5))),
        );
        if (nextPx === currentPx) return;
        const rulerLeft =
          rulerRef.current?.getBoundingClientRect().left ?? el.getBoundingClientRect().left + HEADER_W;
        const timeMs = Math.max(0, (event.clientX - rulerLeft) / currentPx);
        zoomAnchorRef.current = { timeMs, pxPerMs: currentPx, scrollLeft: el.scrollLeft };
        onZoomRef.current(factor);
        return;
      }
      if (event.shiftKey) {
        event.preventDefault();
        const delta = event.deltaX !== 0 ? event.deltaX : event.deltaY;
        el.scrollLeft += delta;
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  // Keep the time under the cursor stable after an Alt+wheel zoom.
  useLayoutEffect(() => {
    const anchor = zoomAnchorRef.current;
    if (!anchor) return;
    zoomAnchorRef.current = null;
    const el = scrollRef.current;
    if (!el) return;
    el.scrollLeft = Math.max(0, anchor.scrollLeft + anchor.timeMs * (pxPerMs - anchor.pxPerMs));
  }, [pxPerMs]);

  const rows = useMemo(() => {
    const map = new Map<string, RowClip[]>();
    for (const track of ordered) map.set(track.id, []);
    for (const track of ordered) {
      const list = map.get(track.id)!;
      for (const clip of track.clips) {
        if (drag && drag.kind === "move" && drag.clipId === clip.id && drag.moved) continue;
        list.push({ clip, startMs: clip.timelineStartMs, dragging: false });
      }
    }
    if (drag && drag.kind === "move" && drag.moved) {
      const found = findClip(project, drag.clipId);
      const list = map.get(drag.previewTrackId);
      if (found && list) list.push({ clip: found.clip, startMs: drag.previewStartMs, dragging: true });
    }
    return map;
  }, [ordered, project, drag]);

  const selectedClip = selectedClipId ? findClip(project, selectedClipId) : null;

  const scrubFromClientX = (clientX: number, pointerId: number) => {
    const ms = Math.max(0, Math.round(msFromClientX(clientX)));
    applyDrag({ kind: "scrub", pointerId, valueMs: ms });
    cbRef.current.onSeek(ms);
  };

  const handleRulerPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    scrubFromClientX(event.clientX, event.pointerId);
  };

  const handleRowPointerDown =
    (track: EditTrack) => (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      onSelectTrack(track.id);
      onSelectClip(null);
      scrubFromClientX(event.clientX, event.pointerId);
    };

  const handleEmptyMenu = (event: React.MouseEvent, trackId: string | null) => {
    event.preventDefault();
    event.stopPropagation();
    onEmptyMenu({ x: event.clientX, y: event.clientY }, trackId);
  };

  const beginTrimDrag = (
    clip: EditClip,
    track: EditTrack,
    edge: "start" | "end",
    event: ReactPointerEvent<HTMLElement>,
  ) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    onSelectTrack(track.id);
    onSelectClip(clip.id);
    applyDrag({
      kind: "trim",
      pointerId: event.pointerId,
      clipId: clip.id,
      edge,
      startClientX: event.clientX,
      moved: false,
      previewMs: edge === "start" ? clip.timelineStartMs : clipTimelineEndMs(clip),
    });
  };

  const handleClipPointerDown =
    (clip: EditClip, track: EditTrack) => (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      const rect = event.currentTarget.getBoundingClientRect();
      if (event.clientX - rect.left <= EDGE_PX) {
        beginTrimDrag(clip, track, "start", event);
        return;
      }
      if (rect.right - event.clientX <= EDGE_PX) {
        beginTrimDrag(clip, track, "end", event);
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      onSelectTrack(track.id);
      onSelectClip(clip.id);
      const grabOffsetMs = msFromClientX(event.clientX) - clip.timelineStartMs;
      applyDrag({
        kind: "move",
        pointerId: event.pointerId,
        clipId: clip.id,
        originTrackId: track.id,
        grabOffsetMs,
        startClientX: event.clientX,
        startClientY: event.clientY,
        moved: false,
        previewStartMs: clip.timelineStartMs,
        previewTrackId: track.id,
      });
    };

  const handleClipMenu =
    (clip: EditClip, track: EditTrack) => (event: React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      onSelectTrack(track.id);
      onSelectClip(clip.id);
      onClipMenu(clip.id, { x: event.clientX, y: event.clientY });
    };

  const renderClip = (item: RowClip, track: EditTrack) => {
    const clip = item.clip;
    let startMs = item.startMs;
    let widthMs = clipDurationMs(clip);
    if (drag && drag.kind === "trim" && drag.clipId === clip.id && drag.moved) {
      if (drag.edge === "start") {
        const end = clipTimelineEndMs(clip);
        startMs = drag.previewMs;
        widthMs = end - drag.previewMs;
      } else {
        widthMs = drag.previewMs - clip.timelineStartMs;
      }
    }
    const left = Math.round(Math.max(0, startMs) * pxPerMs);
    const width = Math.max(4, Math.round(widthMs * pxPerMs));
    const recording = recordingsById[clip.sourceId];
    const info = infoById[clip.sourceId];
    const title = recording?.title ?? (info ? t("media.fallbackTitle") : t("media.unknown"));
    const selected = selectedClipId === clip.id;
    const isVideo = track.kind === "video";
    const muted = clip.muted || track.muted;

    return (
      <div
        key={clip.id}
        data-clip-id={clip.id}
        data-track-kind={track.kind}
        title={`${title} · ${formatEditorTime(widthMs)}`}
        onPointerDown={handleClipPointerDown(clip, track)}
        onContextMenu={handleClipMenu(clip, track)}
        style={{ left, width }}
        className={cx(
          "group/clip absolute inset-y-1 cursor-grab overflow-hidden rounded-md border text-left transition-shadow",
          isVideo
            ? "border-rec-500/35 bg-rec-500/[0.18]"
            : "border-ok-500/35 bg-ok-500/[0.16]",
          selected
            ? "border-rec-400 ring-1 ring-rec-400/70 shadow-[0_0_0_1px_rgba(255,122,110,0.35)]"
            : "hover:border-white/30",
          item.dragging ? "cursor-grabbing opacity-90 shadow-lg" : "",
        )}
      >
        <div className="pointer-events-none flex items-center gap-1 px-1.5 pt-1">
          {isVideo ? (
            <Film size={9} className="shrink-0 text-rec-400/80" />
          ) : (
            <AudioLines size={9} className="shrink-0 text-ok-400/80" />
          )}
          <span className="min-w-0 flex-1 truncate text-[10.5px] font-medium text-paper/90">{title}</span>
          {muted && <VolumeX size={9} className="shrink-0 text-warn-400/90" />}
          {isVideo && clip.opacity < 0.999 && (
            <span className="shrink-0 rounded bg-black/40 px-1 font-mono text-[8.5px] text-paper/70">
              {Math.round(clip.opacity * 100)}%
            </span>
          )}
          {clip.volume <= 0 && <span className="shrink-0 font-mono text-[8.5px] text-warn-400/90">0%</span>}
        </div>
        <div className="pointer-events-none mt-0.5 truncate px-1.5 font-mono text-[9px] text-paper/50">
          {formatEditorTime(widthMs)}
        </div>
        <span
          data-trim-handle="start"
          onPointerDown={(event) => beginTrimDrag(clip, track, "start", event)}
          title={t("clip.trimStart")}
          className="group/handle absolute inset-y-0 left-0 flex w-[10px] cursor-ew-resize items-center justify-start pl-[3px]"
        >
          <span className="pointer-events-none h-6 w-[3px] rounded-full bg-white/0 transition-colors group-hover/clip:bg-white/45 group-hover/handle:bg-white/80" />
        </span>
        <span
          data-trim-handle="end"
          onPointerDown={(event) => beginTrimDrag(clip, track, "end", event)}
          title={t("clip.trimEnd")}
          className="group/handle absolute inset-y-0 right-0 flex w-[10px] cursor-ew-resize items-center justify-end pr-[3px]"
        >
          <span className="pointer-events-none h-6 w-[3px] rounded-full bg-white/0 transition-colors group-hover/clip:bg-white/45 group-hover/handle:bg-white/80" />
        </span>
      </div>
    );
  };

  return (
    <div className="panel flex h-full min-h-0 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center gap-1 border-b border-white/[0.06] px-2 py-1.5">
        <span className="mr-1.5 text-[11.5px] font-semibold text-paper/85">{t("timeline.title")}</span>
        <span className="mr-1 font-mono text-[10.5px] text-muted">
          {t("timeline.summary", { count: projectClipCount(project), duration: formatEditorTime(durationMs) })}
        </span>
        <ToolbarButton label={t("timeline.zoomOut")} onClick={() => onZoom(1 / 1.3)} icon={<ZoomOut size={13} />} />
        <ToolbarButton label={t("timeline.zoomIn")} onClick={() => onZoom(1.3)} icon={<ZoomIn size={13} />} />
        <ToolbarButton label={t("timeline.fitToWindow")} onClick={onFit} icon={<Maximize2 size={13} />} />
        <span className="mx-0.5 h-4 w-px bg-white/[0.08]" />
        <ToolbarButton
          label={t("timeline.splitAtPlayhead")}
          disabled={!selectedClip}
          onClick={() => selectedClip && onSplit(selectedClip.clip.id)}
          icon={<Scissors size={13} />}
        />
        <ToolbarButton
          label={t("timeline.copyClip")}
          disabled={!selectedClip}
          onClick={() => selectedClip && onCopy(selectedClip.clip.id)}
          icon={<Copy size={13} />}
        />
        <ToolbarButton label={t("timeline.pasteAtPlayhead")} onClick={onPaste} icon={<ClipboardPaste size={13} />} />
        <ToolbarButton
          label={t("timeline.duplicateToNewTrack")}
          disabled={!selectedClip}
          onClick={() => selectedClip && onDuplicateToNewTrack(selectedClip.clip.id)}
          icon={<CopyPlus size={13} />}
        />
        <ToolbarButton
          label={t("timeline.muteClip")}
          disabled={!selectedClip}
          onClick={() => selectedClip && onToggleClipMute(selectedClip.clip.id)}
          icon={<VolumeX size={13} />}
        />
        <ToolbarButton
          label={t("timeline.deleteClip")}
          danger
          disabled={!selectedClip}
          onClick={() => selectedClip && onDelete(selectedClip.clip.id)}
          icon={<Trash2 size={13} />}
        />
        <div className="ml-auto flex items-center gap-2 pl-1">
          {playing && (
            <span className="inline-flex items-center gap-1 rounded-full bg-rec-500/12 px-2 py-0.5 text-[10px] text-rec-400">
              <span className="h-1.5 w-1.5 rounded-full bg-rec-500" />
              {t("timeline.playing")}
            </span>
          )}
          <span className="font-mono text-[10.5px] text-muted">{Math.round(pxPerMs * 1000)} px/s</span>
        </div>
      </div>

      <div ref={scrollRef} data-timeline-scroll className="timeline-scroll min-h-0 flex-1 overflow-auto">
        <div className="relative" style={{ width: HEADER_W + contentW }}>
          <div className="sticky top-0 z-20 flex border-b border-white/[0.08] bg-ink-900/95 backdrop-blur">
            <div
              className="sticky left-0 z-30 flex shrink-0 items-end justify-between border-r border-white/[0.07] bg-ink-900/95 px-2 pb-1"
              style={{ width: HEADER_W, height: RULER_H }}
            >
              <span className="font-mono text-[9.5px] uppercase tracking-wider text-muted/80">
                {formatEditorTime(timeMs)}
              </span>
            </div>
            <div
              ref={rulerRef}
              data-timeline-ruler
              onPointerDown={handleRulerPointerDown}
              onContextMenu={(event) => handleEmptyMenu(event, null)}
              className="relative shrink-0 cursor-ew-resize select-none"
              style={{ width: contentW, height: RULER_H }}
            >
              {ticks.map((tick, index) => (
                <div
                  key={tick}
                  className="absolute bottom-0 top-2 border-l border-white/[0.12]"
                  style={{ left: Math.round(tick * pxPerMs) }}
                >
                  <span
                    className={cx(
                      "absolute -top-0.5 whitespace-nowrap pl-1 font-mono text-[9.5px]",
                      index === 0 ? "text-paper/70" : "text-muted/70",
                    )}
                  >
                    {formatEditorTime(tick, false)}
                  </span>
                </div>
              ))}
            </div>
          </div>

          {ordered.map((track) => {
            const rowH = track.kind === "video" ? VIDEO_ROW_H : AUDIO_ROW_H;
            const items = rows.get(track.id) ?? [];
            const canRemove = countTracks(project, track.kind) > 1;
            return (
              <div key={track.id} className="flex border-b border-white/[0.05]">
                <TrackHeader
                  track={track}
                  label={trackLabel(project, track.id)}
                  height={rowH}
                  selected={selectedTrackId === track.id}
                  canRemove={canRemove}
                  onToggleMute={onToggleTrackMute}
                  onVolume={onTrackVolume}
                  onRemove={onRemoveTrack}
                />
                <div
                  ref={(el) => {
                    if (el) rowRefs.current.set(track.id, el);
                    else rowRefs.current.delete(track.id);
                  }}
                  data-track-id={track.id}
                  data-track-kind={track.kind}
                  onPointerDown={handleRowPointerDown(track)}
                  onContextMenu={(event) => handleEmptyMenu(event, track.id)}
                  style={{ width: contentW, height: rowH }}
                  className={cx(
                    "relative shrink-0 overflow-hidden",
                    selectedTrackId === track.id ? "bg-white/[0.035]" : "bg-white/[0.012]",
                  )}
                >
                  {!items.length && (
                    <span className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-[10.5px] text-muted/50">
                      {track.kind === "video" ? t("track.videoEmptyHint") : t("track.audioEmptyHint")}
                    </span>
                  )}
                  {items.map((item) => renderClip(item, track))}
                </div>
              </div>
            );
          })}

          <div className="flex">
            <div
              className="sticky left-0 z-20 flex shrink-0 items-center border-r border-white/[0.07] bg-ink-900/95 px-2"
              style={{ width: HEADER_W, height: 30 }}
            >
              <span className="truncate text-[10px] text-muted/70">{t("timeline.rightClickAddTrack")}</span>
            </div>
            <div
              style={{ width: contentW, height: 30 }}
              onContextMenu={(event) => handleEmptyMenu(event, null)}
              className="shrink-0"
            />
          </div>

          <div
            className="pointer-events-none absolute inset-y-0 z-10"
            style={{ left: HEADER_W + playheadX }}
          >
            <div
              className={cx(
                "absolute inset-y-0 w-px -translate-x-1/2",
                playing ? "bg-rec-500" : "bg-rec-500/75",
              )}
            />
            <div className="absolute top-0 h-2.5 w-2.5 -translate-x-1/2 rotate-45 rounded-[2px] bg-rec-500 shadow-[0_0_8px_rgba(255,75,62,0.6)]" />
          </div>
        </div>
      </div>
    </div>
  );
}

function ToolbarButton({
  label,
  icon,
  onClick,
  disabled = false,
  danger = false,
}: {
  label: string;
  icon: React.ReactNode;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      disabled={disabled}
      onClick={onClick}
      className={cx(
        "grid h-7 w-7 place-items-center rounded-md border border-transparent text-paper/65 transition-colors disabled:cursor-not-allowed disabled:opacity-35",
        danger
          ? "hover:border-rec-500/35 hover:bg-rec-500/12 hover:text-rec-400"
          : "hover:border-white/[0.09] hover:bg-white/[0.06] hover:text-paper",
      )}
    >
      {icon}
    </button>
  );
}

function TrackHeader({
  track,
  label,
  height,
  selected,
  canRemove,
  onToggleMute,
  onVolume,
  onRemove,
}: {
  track: EditTrack;
  label: string;
  height: number;
  selected: boolean;
  canRemove: boolean;
  onToggleMute: (trackId: string) => void;
  onVolume: (trackId: string, volume: number) => void;
  onRemove: (trackId: string) => void;
}) {
  const { t } = useTranslation("editor");
  const [draft, setDraft] = useState(track.volume);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const dirtyRef = useRef(false);

  useEffect(() => {
    if (!dirtyRef.current) setDraft(track.volume);
  }, [track.volume]);

  const commit = () => {
    if (!dirtyRef.current) return;
    dirtyRef.current = false;
    const next = Math.min(MAX_VOLUME, Math.max(0, draftRef.current));
    if (Math.abs(next - track.volume) > 0.005) onVolume(track.id, next);
  };

  return (
    <div
      data-track-header={track.id}
      style={{ width: HEADER_W, height }}
      className={cx(
        "sticky left-0 z-20 flex shrink-0 flex-col justify-center gap-1.5 border-r border-white/[0.07] px-2",
        selected ? "bg-ink-800" : "bg-ink-900/95",
      )}
    >
      <div className="flex items-center gap-1">
        <span
          className={cx(
            "rounded px-1 py-0.5 font-mono text-[10px] font-semibold",
            track.kind === "video" ? "bg-rec-500/15 text-rec-400" : "bg-ok-500/15 text-ok-400",
          )}
        >
          {label}
        </span>
        <span className="text-[10px] text-muted">
          {track.kind === "video" ? t("track.video") : t("track.audio")}
        </span>
        <button
          type="button"
          onClick={() => onToggleMute(track.id)}
          aria-label={t(track.muted ? "track.unmuteLabel" : "track.muteLabel", { track: label })}
          title={t(track.muted ? "track.unmute" : "track.mute")}
          className={cx(
            "ml-auto grid h-5 w-5 place-items-center rounded transition-colors",
            track.muted
              ? "bg-warn-400/15 text-warn-400"
              : "text-paper/50 hover:bg-white/[0.07] hover:text-paper/85",
          )}
        >
          {track.muted ? <VolumeX size={11} /> : <Volume2 size={11} />}
        </button>
        <button
          type="button"
          onClick={() => onRemove(track.id)}
          disabled={!canRemove}
          aria-label={t("track.removeLabel", { track: label })}
          title={t(canRemove ? "track.remove" : "track.removeBlocked")}
          className="grid h-5 w-5 place-items-center rounded text-paper/40 transition-colors hover:bg-rec-500/15 hover:text-rec-400 disabled:cursor-not-allowed disabled:opacity-30"
        >
          <Trash2 size={11} />
        </button>
      </div>
      <div className="flex items-center gap-1">
        <input
          type="range"
          min={0}
          max={200}
          step={1}
          value={Math.round(draft * 100)}
          aria-label={t("track.volumeLabel", { track: label })}
          onChange={(event) => {
            dirtyRef.current = true;
            setDraft(Number(event.target.value) / 100);
          }}
          onPointerUp={commit}
          onKeyUp={commit}
          onBlur={commit}
          className="h-1 w-full cursor-pointer accent-[var(--color-rec-500)]"
        />
        <span className="w-7 shrink-0 text-right font-mono text-[9px] text-muted">
          {Math.round(draft * 100)}
        </span>
      </div>
    </div>
  );
}
