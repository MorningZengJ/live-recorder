import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { EditProject } from "../../lib/types";
import { activeClipsAt, projectDurationMs } from "../../lib/editor";

const DRIFT_TOLERANCE_S = 0.18;
const UI_UPDATE_INTERVAL_MS = 30;

export function useTimelinePlayer(project: EditProject, suspended: boolean) {
  const durationMs = projectDurationMs(project);
  const [timeMs, setTimeMs] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [mediaErrors, setMediaErrors] = useState<Record<string, string>>({});

  const timeRef = useRef(0);
  const playingRef = useRef(false);
  const durationRef = useRef(durationMs);
  const projectRef = useRef(project);
  const suspendedRef = useRef(suspended);
  const mediaRef = useRef(new Map<string, HTMLMediaElement>());
  const pendingPlayRef = useRef(new WeakSet<HTMLMediaElement>());
  const rafRef = useRef<number | null>(null);
  const lastTickRef = useRef(0);
  const lastUiRef = useRef(0);

  durationRef.current = durationMs;
  projectRef.current = project;
  suspendedRef.current = suspended;

  const syncAll = useCallback((atMs: number, forceSeek: boolean) => {
    const active = activeClipsAt(projectRef.current, atMs);
    const activeIds = new Set(active.map((a) => a.clip.id));
    for (const [id, el] of mediaRef.current) {
      if (!activeIds.has(id) && !el.paused) {
        try {
          el.pause();
        } catch {
          // ignore
        }
      }
    }
    if (suspendedRef.current) {
      for (const el of mediaRef.current.values()) {
        if (!el.paused) {
          try {
            el.pause();
          } catch {
            // ignore
          }
        }
      }
      return;
    }
    for (const item of active) {
      const el = mediaRef.current.get(item.clip.id);
      if (!el) continue;
      const target = Math.max(
        0,
        (item.clip.sourceStartMs + (atMs - item.clip.timelineStartMs)) / 1000,
      );
      const gain = item.clip.volume * item.track.volume;
      const volume = Math.min(1, Math.max(0, gain));
      const muted = item.clip.muted || item.track.muted;
      try {
        if (Math.abs(el.volume - volume) > 0.001) el.volume = volume;
        if (el.muted !== muted) el.muted = muted;
      } catch {
        // volume/muted updates are best effort
      }
      if (el.readyState >= 1) {
        const drift = Math.abs(el.currentTime - target);
        if ((forceSeek || drift > DRIFT_TOLERANCE_S) && !el.seeking) {
          try {
            el.currentTime = target;
          } catch {
            // seeking may fail before the media is seekable
          }
        }
        if (playingRef.current) {
          if (el.paused && !pendingPlayRef.current.has(el)) {
            pendingPlayRef.current.add(el);
            try {
              const promise = el.play();
              if (promise) {
                promise
                  .catch(() => {})
                  .finally(() => {
                    pendingPlayRef.current.delete(el);
                  });
              } else {
                pendingPlayRef.current.delete(el);
              }
            } catch {
              pendingPlayRef.current.delete(el);
            }
          }
        } else if (!el.paused) {
          try {
            el.pause();
          } catch {
            // ignore
          }
        }
      }
    }
  }, []);

  const tick = useCallback(() => {
    if (!playingRef.current) return;
    const now = performance.now();
    const dt = now - lastTickRef.current;
    lastTickRef.current = now;
    const next = timeRef.current + dt;
    const dur = durationRef.current;
    if (next >= dur) {
      timeRef.current = dur;
      setTimeMs(dur);
      playingRef.current = false;
      setPlaying(false);
      rafRef.current = null;
      syncAll(dur, true);
      return;
    }
    timeRef.current = next;
    if (now - lastUiRef.current >= UI_UPDATE_INTERVAL_MS) {
      lastUiRef.current = now;
      setTimeMs(next);
    }
    syncAll(next, false);
    rafRef.current = requestAnimationFrame(tick);
  }, [syncAll]);

  const pause = useCallback(() => {
    playingRef.current = false;
    setPlaying(false);
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    for (const el of mediaRef.current.values()) {
      if (!el.paused) {
        try {
          el.pause();
        } catch {
          // ignore
        }
      }
    }
  }, []);

  const play = useCallback(() => {
    if (durationRef.current <= 0 || suspendedRef.current) return;
    if (timeRef.current >= durationRef.current - 5) {
      timeRef.current = 0;
      setTimeMs(0);
    }
    playingRef.current = true;
    setPlaying(true);
    lastTickRef.current = performance.now();
    lastUiRef.current = 0;
    syncAll(timeRef.current, true);
    if (rafRef.current === null) {
      rafRef.current = requestAnimationFrame(tick);
    }
  }, [syncAll, tick]);

  const toggle = useCallback(() => {
    if (playingRef.current) pause();
    else play();
  }, [pause, play]);

  const seek = useCallback(
    (ms: number) => {
      const clamped = Math.min(Math.max(0, Math.round(ms)), Math.max(0, durationRef.current));
      timeRef.current = clamped;
      setTimeMs(clamped);
      if (playingRef.current) {
        lastTickRef.current = performance.now();
      }
      syncAll(clamped, true);
    },
    [syncAll],
  );

  const registerMedia = useCallback((clipId: string, el: HTMLMediaElement) => {
    mediaRef.current.set(clipId, el);
  }, []);

  const unregisterMedia = useCallback((clipId: string, el?: HTMLMediaElement) => {
    const current = mediaRef.current.get(clipId);
    if (!el || current === el) {
      mediaRef.current.delete(clipId);
    }
  }, []);

  const onMediaReady = useCallback(
    (clipId: string) => {
      const el = mediaRef.current.get(clipId);
      if (!el) return;
      if (suspendedRef.current) return;
      syncAll(timeRef.current, true);
      if (playingRef.current && el.paused && !pendingPlayRef.current.has(el)) {
        pendingPlayRef.current.add(el);
        try {
          const promise = el.play();
          if (promise) {
            promise
              .catch(() => {})
              .finally(() => pendingPlayRef.current.delete(el));
          } else {
            pendingPlayRef.current.delete(el);
          }
        } catch {
          pendingPlayRef.current.delete(el);
        }
      }
    },
    [syncAll],
  );

  const onMediaError = useCallback((clipId: string, message: string) => {
    setMediaErrors((prev) => (prev[clipId] === message ? prev : { ...prev, [clipId]: message }));
  }, []);

  // Keep the playhead inside the project when clips are removed or the project shrinks.
  useEffect(() => {
    if (timeRef.current > durationMs) {
      const next = Math.max(0, durationMs);
      timeRef.current = next;
      setTimeMs(next);
      syncAll(next, true);
    }
    if (durationMs <= 0 && playingRef.current) {
      pause();
    }
  }, [durationMs, pause, syncAll]);

  useEffect(() => {
    if (suspended) {
      pause();
    } else {
      syncAll(timeRef.current, true);
    }
  }, [suspended, pause, syncAll]);

  const active = useMemo(() => activeClipsAt(project, timeMs), [project, timeMs]);
  const activeKey = active
    .map((a) => a.clip.id)
    .sort()
    .join("|");
  useEffect(() => {
    syncAll(timeRef.current, true);
  }, [activeKey, syncAll]);

  useEffect(
    () => () => {
      playingRef.current = false;
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      for (const el of mediaRef.current.values()) {
        try {
          el.pause();
        } catch {
          // ignore
        }
      }
      mediaRef.current.clear();
    },
    [],
  );

  return {
    timeMs,
    playing,
    durationMs,
    active,
    mediaErrors,
    play,
    pause,
    toggle,
    seek,
    registerMedia,
    unregisterMedia,
    onMediaReady,
    onMediaError,
  };
}
